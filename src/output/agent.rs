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
        ("antigravity", "SessionStart" | "Stop")
            | ("claude" | "codex", "UserPromptSubmit" | "Stop")
    ) || !crate::rex::layout::outputs_enabled()
        || !token(session)
    {
        return;
    }
    let Some(cwd) = payload["cwd"]
        .as_str()
        .filter(|s| !s.is_empty())
        .or_else(|| payload["workspacePaths"][0].as_str())
        .map(PathBuf::from)
        .or_else(|| env::current_dir().ok())
    else {
        return;
    };
    let Ok(store) = Store::workspace(workspace).or_else(|_| Store::find(&cwd)) else {
        return;
    };
    if event != "Stop" {
        let pane_arg = if pane.starts_with("block:") && token(pane) {
            format!(" --pane {pane}")
        } else {
            String::new()
        };
        let mut text = format!(
            "For finished deliverables in this aw workspace, run `aw output add --agent {agent} --session {session}{pane_arg} --title 'Short title' TARGET` before replying. \
             TARGET is an existing file, directory or stable HTTP(S) URL (PR, Notion page, Jira issue, preview, media, etc.). \
             For a local branch use --kind branch --repo /path/to/repo and the branch name as TARGET. \
             Only publish intentional results of this task. Skip credentials, signed URLs, incidental references and scratch files. \
             Never create or send anything externally for this. Skip when there is no deliverable. Registration is best effort."
        );
        if !pane_arg.is_empty() && crate::dash::notify::matches_sender(pane, session, &cwd) {
            text.push_str(&format!(" If the user asks for a notification that jumps back to this conversation, use `aw notify --session {session}{pane_arg} 'Message'`. Add --attention for requests that need a response."));
        }
        if agent == "antigravity" {
            println!(
                "{}",
                json!({"injectSteps":[{"systemMessage":{"systemMessage":text}}]})
            );
        } else if matches!(agent, "codex" | "claude") {
            println!(
                "{}",
                json!({"hookSpecificOutput":{"hookEventName":event,"additionalContext":text}})
            );
        }
        return;
    }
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
