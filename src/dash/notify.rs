//! Clickable Rex requests. Treat a pane reused by another agent as a stale link.
use super::state::{pane_state_path, PaneState};
use crate::{install, paths, rex};
use anyhow::{ensure, Context, Result};
use std::process::{Command, Stdio};

#[derive(clap::Args, Debug)]
pub struct Args {
    pub message: String,
    /// Full Rex block ID from the sender
    #[arg(long)]
    pub pane: String,
    /// Agent conversation ID from the sender
    #[arg(long)]
    pub session: String,
    /// Request attention until read
    #[arg(long)]
    pub attention: bool,
    /// Only record in Cheers Inbox
    #[arg(long)]
    pub inbox_only: bool,
    /// Show the resolved notification without posting
    #[arg(long)]
    pub dry_run: bool,
}

fn owner(pane: &str, session: &str) -> Result<PaneState> {
    ensure!(
        rex::valid_block(pane) && !session.is_empty(),
        "expected a Rex pane and conversation ID"
    );
    let state = PaneState::read(&pane_state_path(pane)?)?;
    ensure!(
        state.pane_id == pane && state.session_id == session,
        "conversation is no longer in that pane"
    );
    ensure!(
        state.agent_pid.is_none_or(super::state::pid_is_alive),
        "agent has exited"
    );
    let (label, _) = rex::location(pane)?;
    ensure!(
        label == state.session && label == format!("aw-{}", state.workspace),
        "Rex workspace has changed"
    );
    Ok(state)
}

pub fn focus(pane: &str, session: &str) -> Result<()> {
    owner(pane, session)?;
    rex::focus(pane)?;
    #[cfg(target_os = "macos")]
    ensure!(
        Command::new("open")
            .args(["-b", "com.superlogical.rex"])
            .status()?
            .success(),
        "could not activate Rex"
    );
    Ok(())
}

fn request(state: &PaneState, message: &str, attention: bool) -> Result<Command> {
    let bin = paths::which("cheers")
        .or_else(|| {
            dirs::home_dir()
                .map(|h| h.join(".local/bin/cheers"))
                .filter(|p| p.is_file())
        })
        .context("install Cheers with Inbox support")?;
    let argv = serde_json::json!([
        install::aw_path()?,
        "focus",
        state.pane_id,
        "--session",
        state.session_id
    ]);
    let mut cmd = Command::new(bin);
    cmd.args(["send", "--source=aw"])
        .arg(format!("--title={} · {}", state.workspace, state.agent))
        .arg(format!("--message={message}"))
        .arg(format!("--on-click={argv}"))
        .arg(format!("--thread=aw-{}", state.workspace));
    if attention {
        cmd.args(["--attention", "--sound=Knock"]);
    } else {
        cmd.arg("--sound=none");
    }
    Ok(cmd)
}

pub fn send(args: Args) -> Result<()> {
    let state = owner(&args.pane, &args.session)?;
    ensure!(
        same_workspace(&state)?,
        "sender workspace does not match this Rex pane"
    );
    ensure!(
        std::env::var("AW_DASH_NOTIFY").as_deref() != Ok("0") || args.dry_run,
        "AW notifications are disabled"
    );
    let mut cmd = request(&state, &args.message, args.attention)?;
    if args.inbox_only {
        cmd.arg("--inbox-only");
    }
    if args.dry_run {
        cmd.arg("--dry-run");
    }
    ensure!(
        cmd.status()?.success(),
        "Cheers could not deliver this request"
    );
    Ok(())
}

pub(crate) fn matches_sender(pane: &str, session: &str, cwd: &std::path::Path) -> bool {
    let Ok(paths) = paths::Paths::from_env() else {
        return false;
    };
    let Some((_, meta)) = crate::workspace::meta::WorkspaceMeta::containing(&paths, cwd) else {
        return false;
    };
    let Some(state) = pane_state_path(pane)
        .ok()
        .and_then(|path| PaneState::read(&path).ok())
    else {
        return false;
    };
    state.pane_id == pane && state.workspace == meta.name && state.session_id == session
}

fn same_workspace(state: &PaneState) -> Result<bool> {
    let paths = paths::Paths::from_env()?;
    let cwd = std::env::current_dir()?;
    Ok(
        crate::workspace::meta::WorkspaceMeta::containing(&paths, &cwd)
            .is_none_or(|(_, m)| m.name == state.workspace),
    )
}

pub fn on_waiting(state: &PaneState) {
    if std::env::var("AW_DASH_NOTIFY").as_deref() == Ok("0") {
        return;
    }
    if crate::mux::use_rex() && !state.session_id.is_empty() && rex::valid_block(&state.pane_id) {
        if !same_workspace(state).unwrap_or(false) {
            return;
        }
        if let Ok(mut cmd) = request(state, "Waiting for your input", true) {
            let help = Command::new(cmd.get_program())
                .args(["send", "--help"])
                .output();
            if help.is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains("--on-click"))
                && cmd
                    .arg(format!("--id=aw-wait-{}", state.pane_id))
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                    .is_ok()
            {
                return;
            }
        }
    }
    let body = if state.workspace.is_empty() {
        format!("{} ({})", state.agent, state.pane_id)
    } else {
        format!("{} ({})", state.workspace, state.agent)
    };
    let _ = notify_rust::Notification::new()
        .summary("Agent waiting")
        .body(&body)
        .show();
}
