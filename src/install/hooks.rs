//! Claude and Codex use the same nested hook arrays. Merge missing AW
//! handlers, never replace an event, a disabled handler, or a user wrapper.
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use std::path::Path;

pub(super) fn install(agent: &str) -> Result<()> {
    let home = dirs::home_dir().context("no home directory")?;
    let path = home.join(match agent {
        "claude" => ".claude/settings.json",
        "codex" => ".codex/hooks.json",
        _ => unreachable!(),
    });
    let raw = super::read_optional(&path)?;
    let mut doc = if raw.trim().is_empty() {
        json!({})
    } else {
        serde_json::from_str(&raw).with_context(|| format!("parse {}", path.display()))?
    };
    ensure!(
        doc["disableAllHooks"] != true,
        "{agent} hooks disabled in {}",
        path.display()
    );
    let changed = merge(&mut doc, agent).with_context(|| format!("check {}", path.display()))?;
    if agent == "codex" {
        enable_codex(&home.join(".codex/config.toml"))?;
    }
    if changed {
        super::write_config(&path, &(serde_json::to_string_pretty(&doc)? + "\n"))?;
    }
    Ok(())
}

fn merge(doc: &mut Value, agent: &str) -> Result<bool> {
    let hooks = doc
        .as_object_mut()
        .context("expected an object")?
        .entry("hooks")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .context("invalid hooks object")?;
    let mut changed = false;
    for ev in [
        "SessionStart",
        "UserPromptSubmit",
        "PreToolUse",
        "Stop",
        "Notification",
    ] {
        if ev == "Notification" && agent != "claude" {
            continue;
        }
        let groups = hooks
            .entry(ev)
            .or_insert_with(|| json!([]))
            .as_array_mut()
            .with_context(|| format!("invalid {ev} array"))?;
        let invocation = format!("hook --agent {agent}");
        let command = format!("aw {invocation} --event {ev}");
        let mut found = false;
        for group in groups.iter() {
            for item in group["hooks"].as_array().context("expected hook group")? {
                let Some(cmd) = item["command"].as_str() else {
                    continue;
                };
                if cmd == command && item["type"] == "command" {
                    found = true;
                } else {
                    ensure!(
                        !cmd.contains(&invocation),
                        "custom {agent} hook for {ev}, leaving it intact"
                    );
                }
            }
        }
        if !found {
            groups.push(json!({"hooks":[{"type":"command","command":command}]}));
            changed = true;
        }
    }
    Ok(changed)
}

fn enable_codex(path: &Path) -> Result<()> {
    let raw = super::read_optional(path)?;
    let mut doc = raw
        .parse::<toml_edit::DocumentMut>()
        .map_err(|_| anyhow::anyhow!("invalid TOML in {}", path.display()))?;
    if let Some(features) = doc.get("features") {
        let table = features
            .as_table_like()
            .context("invalid Codex features table")?;
        if let Some(item) = table.get("hooks").or_else(|| table.get("codex_hooks")) {
            ensure!(
                item.as_bool() == Some(true),
                "Codex hooks disabled or invalid in {}",
                path.display()
            );
            return Ok(());
        }
    } else {
        doc["features"] = toml_edit::table();
    }
    doc["features"]["hooks"] = toml_edit::value(true);
    super::write_config(path, &doc.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merges_once_and_preserves_unrelated_settings() {
        for agent in ["claude", "codex"] {
            let mut doc = json!({"theme":"dark","hooks":{"Stop":[{"hooks":[{"type":"command","command":"other"}]}]}});
            assert!(merge(&mut doc, agent).unwrap());
            assert!(!merge(&mut doc, agent).unwrap());
            assert_eq!(doc["theme"], "dark");
            assert_eq!(doc["hooks"]["Stop"][0]["hooks"][0]["command"], "other");
            assert_eq!(
                doc["hooks"].as_object().unwrap().len(),
                if agent == "claude" { 5 } else { 4 }
            );
        }
    }

    #[test]
    fn preserves_existing_features_and_comments() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        for original in [
            "[features]\nother_thing = true # keep\n",
            "features = { other_thing = true }\n",
        ] {
            std::fs::write(&path, original).unwrap();
            enable_codex(&path).unwrap();
            let text = std::fs::read_to_string(&path).unwrap();
            assert!(text.contains("other_thing = true") && text.contains("hooks = true"));
            assert_eq!(text.contains("# keep"), original.contains("# keep"));
            enable_codex(&path).unwrap();
            assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        }
    }
}
