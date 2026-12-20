//! `aw install ...` — interactive setup helpers.
//!
//! Every step is idempotent:
//!  - JSON/TOML edits use serde to round-trip, only adding entries that
//!    aren't already present (matched by exact command string).
//!  - Text-file edits (~/.tmux.conf, shell rc files) bracket their content
//!    with `# >>> aw <name> >>>` / `# <<< aw <name> <<<` markers so a
//!    re-run replaces the block in place.

use anyhow::{Context, Result};

use crate::cli::{AgentKind, InstallCmd, ShellKind};

use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

pub mod antigravity;
pub mod claude;
pub mod codex;
pub mod hammerspoon;
pub mod marker;
pub mod pi;
pub mod rex;
pub mod shell_rc;
pub mod tmux;

pub fn run(cmd: InstallCmd) -> Result<()> {
    match cmd {
        InstallCmd::Shell { shell } => run_shell(shell),
        InstallCmd::Hooks { agent } => run_hooks(agent.unwrap_or(AgentKind::All)),
        InstallCmd::RexBindings { config, uninstall } => rex::install(config.as_deref(), uninstall),
        InstallCmd::TmuxBindings { config } => tmux::install(config.as_deref()),
        InstallCmd::Hammerspoon { uninstall } => {
            if uninstall {
                hammerspoon::uninstall()
            } else {
                hammerspoon::install()
            }
        }
        InstallCmd::All => run_all(),
    }
}

fn run_shell(shell: Option<ShellKind>) -> Result<()> {
    let shell = shell.or_else(detect_shell).unwrap_or(ShellKind::Zsh);
    shell_rc::install(shell)
}

fn run_hooks(agent: AgentKind) -> Result<()> {
    match agent {
        AgentKind::Antigravity => antigravity::install(),
        AgentKind::Claude => claude::install(),
        AgentKind::Codex => codex::install(),
        AgentKind::Pi => pi::install(),
        AgentKind::Opencode | AgentKind::Kimi => {
            // No hook installer yet — these agents are supported at runtime
            // (`aw hook --agent opencode|kimi`, resurrect resume commands)
            // but their hook configs must be wired by hand for now.
            println!("ℹ️  No automatic hook installer for this agent yet.");
            println!("   Wire its hooks to call: aw hook --agent <agent> --event <event>");
            Ok(())
        }
        AgentKind::All => {
            // Best-effort: each step prints its own status; don't bail early.
            let _ = claude::install();
            let _ = codex::install();
            let _ = pi::install();
            Ok(())
        }
    }
}

fn run_all() -> Result<()> {
    println!("🛠️  aw install all");
    println!();
    println!("→ Shell integration");
    let _ = run_shell(None);
    println!();
    println!("→ Agent hooks");
    let _ = run_hooks(AgentKind::All);
    println!();
    if crate::mux::use_rex() {
        println!("→ Rex key bindings");
        rex::install(None, false)?;
    } else {
        println!("→ Tmux key bindings");
        let _ = tmux::install(None);
    }
    if hammerspoon::available() {
        println!();
        println!("→ Hammerspoon menu selector");
        hammerspoon::install()?;
    }
    println!();
    println!("✅ Done. You may need to restart your shell.");
    Ok(())
}

/// Best-effort shell detection from $SHELL.
fn detect_shell() -> Option<ShellKind> {
    let s = std::env::var("SHELL").ok()?;
    if s.contains("zsh") {
        Some(ShellKind::Zsh)
    } else if s.contains("fish") {
        Some(ShellKind::Fish)
    } else if s.contains("bash") {
        Some(ShellKind::Bash)
    } else {
        None
    }
}

/// Use a stable Homebrew symlink when it points at this exact binary.
/// A different aw earlier on PATH must never take over the installation.
pub(crate) fn aw_path() -> Result<PathBuf> {
    let exe = std::env::current_exe()?.canonicalize()?;
    let path = std::env::var_os("PATH").unwrap_or_default();
    Ok(std::env::split_paths(&path)
        .map(|dir| dir.join("aw"))
        .find(|p| p.is_absolute() && p.canonicalize().as_ref().ok() == Some(&exe))
        .unwrap_or(exe))
}

fn read_optional(path: &Path) -> Result<String> {
    match fs::read_to_string(path) {
        Ok(s) => Ok(s),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && !path.is_symlink() => {
            Ok(String::new())
        }
        Err(e) => Err(e).with_context(|| format!("read {}", path.display())),
    }
}

/// Commit a validated edit in the same directory. Follow dotfile symlinks.
fn write_config(path: &Path, body: &str) -> Result<()> {
    let target = if path.is_symlink() {
        path.canonicalize()?
    } else {
        path.to_owned()
    };
    let dir = target.parent().context("missing config directory")?;
    fs::create_dir_all(dir)?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    if let Ok(meta) = target.metadata() {
        tmp.as_file().set_permissions(meta.permissions())?;
    }
    tmp.write_all(body.as_bytes())?;
    tmp.persist(&target)
        .with_context(|| format!("write {}", path.display()))?;
    Ok(())
}
