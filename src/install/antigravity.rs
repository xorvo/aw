//! Antigravity groups global hooks under a named provider.
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};

pub fn install() -> Result<()> {
    let path = dirs::home_dir()
        .context("missing home directory")?
        .join(".gemini/config/hooks.json");
    let raw = super::read_optional(&path)?;
    let mut config: Value = if raw.trim().is_empty() {
        json!({})
    } else {
        serde_json::from_str(&raw).with_context(|| format!("parse {}", path.display()))?
    };
    let table = config.as_object_mut().context("expected a hooks object")?;
    let mut hooks = json!({});
    for event in ["SessionStart", "PreInvocation", "Stop"] {
        let command = command("antigravity", event)?;
        hooks[event] = json!([{"type":"command","command":command}]);
    }
    if let Some(old) = table.get("aw-outputs") {
        let mut normalized = old.clone();
        for event in ["SessionStart", "PreInvocation", "Stop"] {
            // A missing event is repairable. Preserve deliberate overrides
            // such as an empty array, a disabled provider or a wrapper.
            if normalized.is_object() && normalized.get(event).is_none() {
                normalized[event] = hooks[event].clone();
            } else if managed(&normalized[event][0]["command"], "antigravity", event) {
                normalized[event][0]["command"] = hooks[event][0]["command"].clone();
            }
        }
        ensure!(
            normalized == hooks,
            "custom aw-outputs entry in {}, leaving it intact",
            path.display()
        );
    }
    if table.get("aw-outputs") != Some(&hooks) {
        table.insert("aw-outputs".into(), hooks);
        super::write_config(&path, &(serde_json::to_string_pretty(&config)? + "\n"))?;
    }
    Ok(())
}

fn command(agent: &str, event: &str) -> Result<String> {
    let exe = super::aw_path()?;
    let path = exe.to_str().context("invalid aw executable path")?;
    Ok(format!(
        "{} hook --agent {agent} --event {event}",
        crate::workspace::start::sh_quote(path)
    ))
}

/// Recognize the exact invocation from a previous installation, even if the
/// binary moved. Leave wrappers and custom arguments alone.
fn managed(command: &Value, agent: &str, event: &str) -> bool {
    let suffix = format!(" hook --agent {agent} --event {event}");
    let Some(exe) = command.as_str().and_then(|cmd| cmd.strip_suffix(&suffix)) else {
        return false;
    };
    exe == "aw"
        || (exe.starts_with("'/")
            && exe.ends_with("/aw'")
            && !exe[1..exe.len() - 1].replace("'\\''", "").contains('\''))
}
