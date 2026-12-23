use anyhow::{ensure, Context, Result};
use serde_json::Value;
use std::{fs, path::Path};

const SKILL: &str = include_str!("../../hooks/aw-workspace/SKILL.md");
const UI: &str = include_str!("../../hooks/aw-workspace/agents/openai.yaml");
const DIR: &str = ".agents/skills/aw-workspace";

pub(super) fn skill() -> Result<()> {
    let dir = dirs::home_dir().context("missing home")?.join(DIR);
    ensure!(
        !dir.is_symlink() && !dir.join("agents").is_symlink(),
        "leaving linked skill {} intact",
        dir.display()
    );
    super::bundle(&[
        (
            dir.join("SKILL.md"),
            SKILL,
            &["3b21b32dff539901f6244e590006a590acee2deacd5adbbd69288a9265efaae3"],
        ),
        (
            dir.join("agents/openai.yaml"),
            UI,
            &["b2d4ae810b5ee36af37c70ef1efc34e7bb516827f3fe4134b72653bfa6e20ad1"],
        ),
    ])
}

fn configured(home: &Path, agent: &str, file: &str, events: &[&str]) -> Result<()> {
    let value: Value = serde_json::from_str(&fs::read_to_string(home.join(file))?)?;
    let agy = agent == "antigravity";
    ensure!(value["disableAllHooks"] != true, "hooks disabled");
    ensure!(
        !agy || value["aw-outputs"]["enabled"] != false,
        "aw-outputs disabled"
    );
    let table = &value[if agy { "aw-outputs" } else { "hooks" }];
    for event in events {
        let matches = |c: &Value| {
            let cmd = c["command"].as_str().unwrap_or_default();
            let suffix = format!(" hook --agent {agent} --event {event}");
            c["type"] == "command"
                && cmd.strip_suffix(&suffix).is_some_and(|exe| {
                    if exe == "aw" {
                        crate::paths::which("aw").is_some()
                    } else {
                        Path::new(&exe.trim_matches('\'').replace("'\\''", "'")).is_file()
                    }
                })
        };
        ensure!(
            table[event]
                .as_array()
                .is_some_and(|items| items.iter().any(|item| {
                    if agy {
                        matches(item)
                    } else {
                        item["hooks"]
                            .as_array()
                            .is_some_and(|list| list.iter().any(matches))
                    }
                })),
            "missing or invalid {event}"
        );
    }
    if agent == "codex" {
        let config = fs::read_to_string(home.join(".codex/config.toml"))?
            .parse::<toml_edit::DocumentMut>()?;
        ensure!(
            config
                .get("features")
                .and_then(|t| t.get("hooks").or_else(|| t.get("codex_hooks")))
                .and_then(|h| h.as_bool())
                != Some(false),
            "features.hooks is disabled"
        );
    }
    Ok(())
}

pub fn doctor() -> Result<()> {
    let home = dirs::home_dir().context("missing home")?;
    println!(
        "AW {}   instructions {}",
        env!("CARGO_PKG_VERSION"),
        if crate::instructions::enabled() {
            "on"
        } else {
            "off"
        }
    );
    match super::maintenance::status(&home) {
        Ok(message) => println!("{:14} {message}", "auto-install"),
        Err(e) => println!("{:14} {e} — aw install all", "auto-install"),
    }
    for bin in [
        "aw", "rex", "cheers", "claude", "codex", "agy", "pi", "opencode", "kimi",
    ] {
        println!(
            "{bin:14} {}",
            crate::paths::which(bin)
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "missing from PATH".into())
        );
    }
    let mut incomplete = false;
    let events = ["SessionStart", "UserPromptSubmit", "PreToolUse", "Stop"];
    for (agent, path, required) in [
        ("claude", ".claude/settings.json", &events[..]),
        ("codex", ".codex/hooks.json", &events[..]),
        (
            "antigravity",
            ".gemini/config/hooks.json",
            &["SessionStart", "PreInvocation", "Stop"][..],
        ),
    ] {
        match configured(&home, agent, path, required) {
            Ok(()) => println!("{agent:14} hooks configured"),
            Err(_) if agent == "antigravity" && crate::paths::which("agy").is_none() => {
                println!("{agent:14} waiting for agy on PATH");
            }
            Err(e) => {
                incomplete = true;
                println!("{agent:14} {e}");
            }
        }
    }
    for (name, path, expected) in [
        (
            "pi",
            home.join(".pi/agent/extensions/aw-dash/index.ts"),
            include_str!("../../hooks/pi/index.ts"),
        ),
        ("fallback", home.join(DIR).join("SKILL.md"), SKILL),
    ] {
        if fs::read_to_string(path)
            .as_deref()
            .is_ok_and(|s| s == expected)
        {
            println!("{name:14} installed");
        } else {
            incomplete = true;
            println!("{name:14} missing or different");
        }
    }
    if incomplete {
        println!("Run `aw install all` to refresh managed integrations now. Custom entries are preserved.");
    }
    println!("These checks inspect local files. Agent trust and runtime hook execution require a live session.");
    Ok(())
}
