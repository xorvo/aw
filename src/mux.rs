//! Select the backend once for the entire invocation.
use crate::{dash::tmux, paths::Paths, rex};
use anyhow::{bail, Result};
use std::sync::OnceLock;

pub use tmux::{PaneInfo, PaneListing};

static BACKEND: OnceLock<bool> = OnceLock::new();

fn preference() -> Result<String> {
    let path = Paths::from_env()?.install_dir.join("backend");
    match std::fs::read_to_string(&path) {
        Ok(s) => Ok(s.trim().to_owned()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok("auto".into()),
        Err(e) => Err(e.into()),
    }
}

pub fn rex_selected() -> Result<bool> {
    let name = match std::env::var("AW_BACKEND") {
        Ok(v) if !v.is_empty() => v,
        _ => preference()?,
    };
    let enabled = match name.as_str() {
        "rex" => true,
        "tmux" => false,
        // Hammerspoon has no terminal context. Fall back to the backend
        // chosen at install time only when there is no pane or explicit choice.
        "auto" => {
            tmux::current_pane().is_none()
                && (rex::current_pane().is_some()
                    || std::env::var("AW_BACKEND_HINT").as_deref() == Ok("rex"))
        }
        _ => bail!("unknown aw backend {name:?} (expected rex, tmux or auto)"),
    };
    Ok(enabled)
}

pub fn select() -> Result<()> {
    let _ = BACKEND.set(rex_selected()?);
    Ok(())
}

pub fn select_rex() {
    let _ = BACKEND.set(true);
}

// Hooks belong to the terminal that emitted them. During a migration both
// servers can have active hooks, regardless of the saved CLI preference.
pub fn select_hook() {
    let _ = BACKEND.set(tmux::current_pane().is_none() && rex::current_pane().is_some());
}

pub fn use_rex() -> bool {
    BACKEND.get().copied().unwrap_or(false)
}

pub fn save_preference(value: &str) -> Result<()> {
    use std::io::Write;
    let dir = Paths::from_env()?.install_dir;
    std::fs::create_dir_all(&dir)?;
    let mut tmp = tempfile::NamedTempFile::new_in(&dir)?;
    writeln!(tmp, "{value}")?;
    tmp.persist(dir.join("backend"))?;
    Ok(())
}

pub fn configure(name: Option<&str>) -> Result<()> {
    if let Some(value) = name {
        if value == "rex" {
            rex::sessions()?;
        }
        save_preference(value)?;
    }
    select()?;
    println!(
        "Default: {} (active: {})",
        preference()?,
        if use_rex() { "rex" } else { "tmux" }
    );
    Ok(())
}

pub fn current_pane() -> Option<String> {
    if use_rex() {
        rex::current_pane()
    } else {
        tmux::current_pane()
    }
}
pub fn server_pid() -> Option<u32> {
    if use_rex() {
        rex::server_pid()
    } else {
        tmux::server_pid()
    }
}
pub fn list_session_names() -> Option<Vec<String>> {
    if use_rex() {
        rex::sessions()
            .ok()
            .map(|v| v.into_iter().map(|s| s.label).collect())
    } else {
        tmux::list_session_names()
    }
}
pub fn list_panes_with_metadata() -> PaneListing {
    if use_rex() {
        match rex::panes() {
            Ok(p) => PaneListing::Live(p),
            Err(e) => {
                eprintln!("aw: cannot enumerate Rex panes: {e:#}");
                PaneListing::Unavailable
            }
        }
    } else {
        tmux::list_panes_with_metadata()
    }
}
pub fn list_pane_ids() -> Vec<String> {
    if use_rex() {
        rex::panes()
            .unwrap_or_default()
            .into_iter()
            .map(|p| p.pane_id)
            .collect()
    } else {
        tmux::list_pane_ids()
    }
}
pub fn pane_is_gone(id: &str) -> bool {
    if use_rex() {
        matches!(rex::target(id), Ok(None))
    } else {
        tmux::pane_is_gone(id)
    }
}
pub fn stamp_pane(id: &str, agent: &str, session: &str, pid: Option<u32>) {
    // Rex has no tmux-style pane options. Its immutable block ID keys the
    // hook file and manifest, which already hold these fields.
    if !use_rex() {
        tmux::stamp_pane(id, agent, session, pid)
    }
}
pub fn switch_to_pane(id: &str) -> Result<()> {
    if use_rex() {
        rex::focus(id)
    } else {
        tmux::switch_to_pane(id);
        Ok(())
    }
}
