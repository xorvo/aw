use super::*;
use serde_json::{json, Value};

fn token(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 180
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b))
}

// Only publish explicit handoffs. URLs quoted from the task, source citations,
// tool output and terminal scrollback do not imply a deliverable.
pub(crate) fn hook(
    agent: &str,
    event: &str,
    payload: &Value,
    pane: &str,
    workspace: &str,
    session: &str,
) {
    // Claude and Codex fire both startup and prompt hooks on the first turn.
    // Only Antigravity needs its instructions at startup.
    if !matches!(
        (agent, event),
        ("antigravity", "SessionStart" | "PreInvocation" | "Stop")
            | ("pi", "before_agent_start")
            | (
                "claude" | "codex" | "opencode" | "kimi",
                "UserPromptSubmit" | "Stop"
            )
    ) || !crate::instructions::enabled()
        || !(token(session)
            || (agent == "pi"
                && session.len() <= 4096
                && Path::new(session).is_absolute()
                && !session.chars().any(char::is_control)))
    {
        return;
    }
    let explicit = payload["cwd"]
        .as_str()
        .filter(|s| !s.is_empty())
        .or_else(|| payload["workspacePaths"][0].as_str());
    let store = if let Some(path) = explicit {
        Store::find(Path::new(path))
    } else {
        Store::workspace(workspace).or_else(|_| Store::find(&env::current_dir()?))
    };
    let Ok(store) = store else { return };
    // A long-lived agent server can inherit another workspace's terminal.
    let pane = if !workspace.is_empty() && store.root.file_name() != Some(workspace.as_ref()) {
        ""
    } else {
        pane
    };
    if event != "Stop" {
        let text = crate::instructions::render(&store.root, agent, session, pane);
        if agent == "antigravity" {
            // Antigravity retains injected steps on resume. Cache only a
            // fingerprint, so a changed pane or instruction refreshes it.
            let dir = store.dir.join("instructions");
            let key = payload["conversationId"].as_str().unwrap_or(session);
            let path = dir.join(digest(key));
            let hash = digest(&text);
            if event == "PreInvocation" && fs::read_to_string(&path).ok().as_ref() == Some(&hash) {
                return;
            }
            if fs::create_dir_all(&dir).is_ok() {
                let _ = fs::write(path, hash);
            }
            println!(
                "{}",
                json!({"injectSteps":[{"systemMessage":{"systemMessage":text}}]})
            );
        } else if agent == "pi" {
            println!("{text}");
        } else {
            println!(
                "{}",
                json!({"hookSpecificOutput":{"hookEventName":event,"additionalContext":text}})
            );
        }
        return;
    }
    let cwd = explicit
        .map(PathBuf::from)
        .or_else(|| env::current_dir().ok())
        .unwrap_or_else(|| store.root.clone());
    let message = payload["last_assistant_message"]
        .as_str()
        .unwrap_or_default();
    let mut latest = None;
    for line in message
        .lines()
        .filter_map(|l| l.strip_prefix("AW_OUTPUT "))
        .take(24)
    {
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let Some(raw) = value["target"].as_str() else {
            continue;
        };
        let Ok(mut item) = target::resolve(
            &cwd,
            raw,
            value["kind"].as_str().map(String::from),
            value["title"].as_str().map(String::from),
            value["repo"].as_str().map(PathBuf::from),
        ) else {
            continue;
        };
        item.session = session.into();
        item.agent = agent.into();
        item.pane = pane.into();
        if let Ok((item, true)) = store.publish(item) {
            if let Some(previous) = latest.replace(item) {
                store.notify(&previous, true);
            }
        }
    }
    if let Some(item) = latest {
        store.notify(&item, false);
    }
}
