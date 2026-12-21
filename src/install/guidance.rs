use anyhow::{ensure, Context, Result};
use serde_json::Value;
use std::{fs, path::Path};

const SKILL: &str = include_str!("../../hooks/aw-workspace/SKILL.md");
const UI: &str = include_str!("../../hooks/aw-workspace/agents/openai.yaml");
const DIR: &str = ".agents/skills/aw-workspace";

pub(super) fn skill() -> Result<()> {
    let dir = dirs::home_dir().context("missing home")?.join(DIR);
    let files = [
        (dir.join("SKILL.md"), SKILL),
        (dir.join("agents/openai.yaml"), UI),
    ];
    for (path, body) in &files {
        ensure!(
            !path.is_symlink()
                && !dir.is_symlink()
                && !path.parent().unwrap().is_symlink()
                && (!path.exists() || fs::read_to_string(path)? == *body),
            "custom skill at {}, leaving it intact",
            path.display()
        );
    }
    for (path, body) in files {
        if !path.exists() {
            super::write_config(&path, body)?;
        }
    }
    println!("AW fallback skill installed in {}", dir.display());
    Ok(())
}

fn configured(home: &Path, agent: &str, file: &str, events: &[&str]) -> Result<()> {
    let value: Value = serde_json::from_str(&fs::read_to_string(home.join(file))?)?;
    let agy = agent == "antigravity";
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
            Err(e) => println!("{agent:14} {e} — aw install hooks --agent {agent}"),
        }
    }
    for (name, path, expected, fix) in [
        (
            "pi",
            home.join(".pi/agent/extensions/aw-dash/index.ts"),
            include_str!("../../hooks/pi/index.ts"),
            "aw install hooks --agent pi",
        ),
        (
            "fallback",
            home.join(DIR).join("SKILL.md"),
            SKILL,
            "aw install skill",
        ),
    ] {
        if fs::read_to_string(path)
            .as_deref()
            .is_ok_and(|s| s == expected)
        {
            println!("{name:14} installed");
        } else {
            println!("{name:14} missing or different — {fix}");
        }
    }
    println!("These checks inspect local files. Agent trust and runtime hook execution require a live session.");
    Ok(())
}
