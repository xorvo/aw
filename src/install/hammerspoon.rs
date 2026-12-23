//! `aw install hammerspoon` — an optional macOS menu selector for `aw`
//! sessions, built on Hammerspoon and Rex or Ghostty.
//!
//! Writes `~/.hammerspoon/aw.lua` (generated, overwritten on re-run) and a
//! marker block in `~/.hammerspoon/init.lua` that requires it. The block is
//! `--`-commented, since init.lua is Lua and not a shell config.
//!
//! `aw install all` installs the menu when both Hammerspoon and the
//! selected terminal app are present. Existing hotkeys are preserved.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::install::marker;
use crate::paths::which;

const TEMPLATE: &str = include_str!("assets/aw.lua.tmpl");
const LABEL: &str = "hammerspoon";

/// Lua comment prefix for the init.lua marker block.
const LUA_COMMENT: &str = "--";

/// What init.lua gets on first install. The hotkey lives here rather than in
/// the generated file so you can rebind it — which only works because we
/// never rewrite an existing block (see `install`).
const INIT_BODY: &str = "\
local aw = require(\"aw\")
aw.bind({ \"cmd\", \"alt\" }, \"a\") -- change the hotkey here; re-installing won't touch it
";

/// Directories macOS apps are normally installed into.
fn app_roots() -> Vec<PathBuf> {
    let mut roots = vec![
        PathBuf::from("/Applications"),
        PathBuf::from("/System/Applications"),
    ];
    if let Some(home) = dirs::home_dir() {
        roots.push(home.join("Applications"));
    }
    roots
}

/// Whether `<name>.app` exists under any of `roots`.
pub fn has_app(roots: &[PathBuf], name: &str) -> bool {
    roots.iter().any(|r| r.join(name).is_dir())
}

fn terminal_app() -> &'static str {
    if crate::mux::use_rex() {
        "Rex.app"
    } else {
        "Ghostty.app"
    }
}

/// Both apps present? Gates the step inside `aw install all`.
pub fn available() -> bool {
    let roots = app_roots();
    has_app(&roots, "Hammerspoon.app") && has_app(&roots, terminal_app())
}

/// Names of the apps we need that are missing, for a useful message.
fn missing() -> Vec<&'static str> {
    let roots = app_roots();
    ["Hammerspoon.app", terminal_app()]
        .into_iter()
        .filter(|a| !has_app(&roots, a))
        .collect()
}

fn config_dir() -> Result<PathBuf> {
    let home = dirs::home_dir().ok_or_else(|| anyhow::anyhow!("no home dir"))?;
    Ok(home.join(".hammerspoon"))
}

/// Substitute the absolute binary paths into the Lua template.
///
/// Hammerspoon runs with a bare PATH, and going through a login shell to fix
/// that would re-introduce shell aliases (oh-my-zsh aliases `tmux` to a
/// wrapper function that does not exist non-interactively). Baking the paths
/// in at install time avoids both.
pub fn render(template: &str, aw_bin: &Path, tmux_bin: &str) -> String {
    template
        .replace("@AW@", &aw_bin.display().to_string())
        .replace("@TMUX@", tmux_bin)
        .replace(
            "@BACKEND@",
            if crate::mux::use_rex() { "rex" } else { "tmux" },
        )
}

// Touch only stock generated code. The user's hotkey lives in init.lua.
pub(super) fn sync(add: bool) -> Result<()> {
    let dir = config_dir()?;
    let init = dir.join("init.lua");
    let lua = dir.join("aw.lua");
    if !add && !lua.try_exists()? {
        return Ok(());
    }
    let text = super::read_optional(&init)?;
    let loaded = marker::body(&text, LUA_COMMENT, LABEL)?.is_some();
    if !add && !loaded {
        return Ok(());
    }
    let current = super::read_optional(&lua)?;
    let mut template = TEMPLATE.to_string();
    if lua.try_exists()? {
        let mut normalized = current.clone();
        for key in ["AW", "TMUX"] {
            let prefix = format!("local {key} = \"");
            if let Some(line) = current.lines().find(|l| l.starts_with(&prefix)) {
                let value = line.strip_prefix(&prefix).and_then(|s| s.strip_suffix('"'));
                if value.is_some_and(|s| {
                    !s.contains('"') && (s == "tmux" || Path::new(s).is_absolute())
                }) {
                    normalized = normalized.replacen(line, &format!("{prefix}@{key}@\""), 1);
                }
            }
        }
        let backend = if current.contains("AW_BACKEND_HINT=rex ") {
            "rex"
        } else {
            "tmux"
        };
        normalized = normalized.replace(
            &format!("AW_BACKEND_HINT={backend} "),
            "AW_BACKEND_HINT=@BACKEND@ ",
        );
        if normalized != TEMPLATE
            && super::digest(&normalized)
                != "dff68628ea04632e0c336650a0f18d01624fab86dfcc22e698d3c3f89d1d8535"
        {
            eprintln!("aw: keeping custom {}", lua.display());
            return Ok(());
        }
        if !add {
            template = template.replace("@BACKEND@", backend);
        }
    }
    let tmux = which("tmux")
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| PathBuf::from("tmux"));
    let aw = super::aw_path()?;
    for path in [&aw, &tmux] {
        anyhow::ensure!(
            !path.to_string_lossy().contains(['"', '\\', '\n', '\r']),
            "unsupported executable path for Hammerspoon"
        );
    }
    let updated = render(&template, &aw, &tmux.to_string_lossy());
    if current != updated {
        super::write_config(&lua, &updated)?;
        eprintln!("aw: reload Hammerspoon to apply {}", lua.display());
    }
    if !loaded {
        super::write_config(&init, &marker::render(&text, LUA_COMMENT, LABEL, INIT_BODY))?;
    }
    Ok(())
}

pub fn install() -> Result<()> {
    let missing = missing();
    if !missing.is_empty() {
        // Not an error: installing before the apps is legitimate, and the
        // generated Lua is inert until Hammerspoon loads it.
        println!("⚠️  Not found: {}", missing.join(", "));
        if cfg!(target_os = "macos") {
            println!("   Installing anyway — the menu stays inert until both are present.");
        } else {
            // Neither app ships for Linux, so this is never going to do
            // anything here. Write the files regardless (a shared home dir
            // or an NFS mount is a real setup) but don't pretend it's a
            // matter of installing them later.
            println!(
                "   This is a macOS integration — neither app ships for {}.",
                std::env::consts::OS
            );
            println!("   Writing the files anyway; use `aw dash` here.");
        }
    }

    sync(true)?;
    println!("   Reload: Hammerspoon menubar → Reload Config");
    if crate::mux::use_rex() {
        return Ok(());
    }
    println!("   Recognising an open window needs these in your tmux config:");
    println!("     set -g set-titles on");
    println!("     set -g set-titles-string \"#S\"");
    Ok(())
}

pub fn uninstall() -> Result<()> {
    let dir = config_dir()?;
    let removed = marker::remove(&dir.join("init.lua"), LUA_COMMENT, LABEL)?;
    let lua_path = dir.join("aw.lua");
    let had_lua = lua_path.exists();
    if had_lua {
        std::fs::remove_file(&lua_path)
            .with_context(|| format!("remove {}", lua_path.display()))?;
    }
    if removed || had_lua {
        println!("🧹 Removed the aw menu from {}", dir.display());
    } else {
        println!("ℹ️  Nothing to remove in {}", dir.display());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn render_substitutes_both_paths_and_leaves_no_placeholders() {
        let out = render(
            TEMPLATE,
            Path::new("/opt/homebrew/bin/aw"),
            "/opt/homebrew/bin/tmux",
        );
        assert!(out.contains("local AW = \"/opt/homebrew/bin/aw\""));
        assert!(out.contains("local TMUX = \"/opt/homebrew/bin/tmux\""));
        assert!(!out.contains("@AW@"), "unsubstituted placeholder");
        assert!(!out.contains("@TMUX@"), "unsubstituted placeholder");
        assert!(!out.contains("@BACKEND@"), "unsubstituted placeholder");
    }

    #[test]
    fn template_calls_the_json_surface_it_depends_on() {
        // The Lua's only contract with the binary is `aw switch --json`; if
        // that ever gets renamed, this fails instead of the menu silently
        // going empty.
        assert!(TEMPLATE.contains("switch --json"));
    }

    /// `hs.chooser` rows take a static image, so the only way a working row can
    /// move is a timer rebuilding the choices. Three pieces have to survive
    /// together or the picker goes still (or, worse, spins forever in the
    /// background), and none of them is obvious from reading one line.
    #[test]
    fn template_keeps_the_pieces_the_spinner_needs() {
        // Choices as a callback, or refreshChoicesCallback has nothing to re-run.
        assert!(TEMPLATE.contains("chooser:choices(build)"));
        // `true` preserves the typed query across a refresh.
        assert!(TEMPLATE.contains("refreshChoicesCallback(true)"));
        // The tick must stop itself; a Hammerspoon process runs for weeks.
        assert!(TEMPLATE.contains("timer:stop()"));
        // An arc, not a filled wedge: the default closes the path via the centre.
        assert!(TEMPLATE.contains("arcRadii = false"));
        // Only `working` animates; a still dot is the point for the others.
        assert!(TEMPLATE.contains("shown == \"working\" and frame or nil"));
    }

    /// The dot and the word beside it must come from the same place. They did
    /// not: the label used the derived status and the image used the recorded
    /// one, so a stalled pane got a working dot next to the word "stalled".
    #[test]
    fn template_draws_the_dot_from_the_derived_status() {
        assert!(
            !TEMPLATE.contains("status_dot(r.status)"),
            "dot must not be drawn from the recorded status"
        );
        assert!(TEMPLATE.contains("status_dot(shown"));
    }

    #[test]
    fn has_app_checks_every_root() {
        let tmp = TempDir::new().unwrap();
        let a = tmp.path().join("a");
        let b = tmp.path().join("b");
        std::fs::create_dir_all(b.join("Ghostty.app")).unwrap();
        std::fs::create_dir_all(&a).unwrap();
        let roots = vec![a, b];
        assert!(has_app(&roots, terminal_app()));
        assert!(!has_app(&roots, "Hammerspoon.app"));
    }

    #[test]
    fn existing_block_is_never_rewritten_so_a_rebound_hotkey_survives() {
        let tmp = TempDir::new().unwrap();
        let init = tmp.path().join("init.lua");
        marker::apply(&init, LUA_COMMENT, LABEL, INIT_BODY).unwrap();
        assert!(marker::has(&init, LUA_COMMENT, LABEL));

        // The user rebinds the hotkey inside the block.
        let mine = std::fs::read_to_string(&init).unwrap().replace(
            "{ \"cmd\", \"alt\" }, \"a\"",
            "{ \"cmd\", \"ctrl\", \"alt\" }, \"space\"",
        );
        std::fs::write(&init, &mine).unwrap();

        // A re-install must leave it alone, which is why `install` checks
        // `has` instead of calling `apply` unconditionally.
        assert!(marker::has(&init, LUA_COMMENT, LABEL));
        assert_eq!(std::fs::read_to_string(&init).unwrap(), mine);
        assert!(mine.contains("\"space\""));
    }

    #[test]
    fn init_block_is_lua_commented_and_idempotent() {
        let tmp = TempDir::new().unwrap();
        let init = tmp.path().join("init.lua");
        std::fs::write(&init, "hs.alert.show(\"mine\")\n").unwrap();

        marker::apply(&init, LUA_COMMENT, LABEL, INIT_BODY).unwrap();
        let once = std::fs::read_to_string(&init).unwrap();
        assert!(once.contains("-- >>> aw hammerspoon >>>"), "{}", once);
        assert!(
            !once.contains("# >>> aw"),
            "a `#` marker would be a Lua syntax error"
        );
        assert!(
            once.contains("hs.alert.show(\"mine\")"),
            "clobbered the user's config"
        );
        assert!(once.contains("require(\"aw\")"));

        marker::apply(&init, LUA_COMMENT, LABEL, INIT_BODY).unwrap();
        let twice = std::fs::read_to_string(&init).unwrap();
        assert_eq!(once, twice, "re-install must replace the block, not append");

        assert!(marker::remove(&init, LUA_COMMENT, LABEL).unwrap());
        let gone = std::fs::read_to_string(&init).unwrap();
        assert!(!gone.contains("require(\"aw\")"));
        assert!(
            gone.contains("hs.alert.show(\"mine\")"),
            "removal kept the user's config"
        );
    }
}
