//! `aw install ...` — interactive setup helpers.
//!
//! Full setup and automatic maintenance merge agent hooks and update
//! recognized AW templates. Explicit commands can target one integration.

use anyhow::{Context, Result};

use crate::cli::{AgentKind, InstallCmd, ShellKind};

use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

mod guidance;
pub use guidance::doctor;
pub mod antigravity;
mod hooks;
mod maintenance;
pub use maintenance::maintain;
pub mod hammerspoon;
pub mod marker;
pub mod pi;
pub mod rex;
pub mod shell_rc;
pub mod tmux;

pub fn run(cmd: InstallCmd) -> Result<()> {
    match cmd {
        InstallCmd::Shell { shell } => run_shell(shell),
        InstallCmd::Skill => {
            guidance::skill()?;
            println!("AW fallback skill installed.");
            Ok(())
        }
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
        InstallCmd::All => maintenance::install(true),
    }
}

fn run_shell(shell: Option<ShellKind>) -> Result<()> {
    let shell = shell.or_else(detect_shell).unwrap_or(ShellKind::Zsh);
    shell_rc::install(shell)
}

fn run_hooks(agent: AgentKind) -> Result<()> {
    match agent {
        AgentKind::Antigravity => antigravity::install()?,
        AgentKind::Claude => hooks::install("claude")?,
        AgentKind::Codex => hooks::install("codex")?,
        AgentKind::Pi => pi::install(true)?,
        AgentKind::Opencode | AgentKind::Kimi => guidance::skill()?,
        AgentKind::All => return maintenance::install(false),
    }
    println!("AW agent integration installed.");
    Ok(())
}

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

/// Only replace vendored files when their contents match an AW release.
/// Validate the whole bundle before changing any member.
fn bundle(files: &[(PathBuf, &str, &[&str])]) -> Result<()> {
    let mut changes = Vec::new();
    for (path, body, known) in files {
        anyhow::ensure!(
            !path.is_symlink(),
            "leaving symlink {} intact",
            path.display()
        );
        if path.try_exists()? {
            let previous = fs::read_to_string(path)?;
            if previous == *body {
                continue;
            }
            anyhow::ensure!(
                known.contains(&digest(&previous).as_str()),
                "leaving custom file {} intact",
                path.display()
            );
        }
        changes.push((path, body));
    }
    for (path, body) in changes {
        write_config(path, body)?;
    }
    Ok(())
}

fn digest(text: &str) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(text.as_bytes()))
}
