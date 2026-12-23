//! Rex reads one Lua config, with an optional explicit path override.
use crate::install::marker;
use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

pub(super) fn config_path() -> Result<PathBuf> {
    resolve(None)
}

fn resolve(path: Option<&Path>) -> Result<PathBuf> {
    path.map(Path::to_owned)
        .or_else(|| {
            std::env::var_os("REX_CONFIG")
                .filter(|p| !p.is_empty())
                .map(PathBuf::from)
        })
        .or_else(|| {
            std::env::var_os("XDG_CONFIG_HOME")
                .filter(|p| !p.is_empty())
                .map(PathBuf::from)
                .or_else(|| dirs::home_dir().map(|p| p.join(".config")))
                .map(|p| p.join("rex/init.lua"))
        })
        .context("cannot find Rex config")
}

pub fn install(path: Option<&Path>, uninstall: bool) -> Result<()> {
    let path = resolve(path)?;
    let label = "rex bindings";
    if uninstall {
        marker::remove(&path, "--", label)?;
    } else {
        if path.exists() {
            std::fs::read_to_string(&path)?;
        }
        let exe = super::aw_path()?;
        let body =
            include_str!("assets/rex.lua.tmpl").replace("@AW@", &serde_json::to_string(&exe)?);
        marker::apply(&path, "--", label, &body)?;
    }
    println!(
        "Updated {}. Run `rex config reload` to apply.",
        path.display()
    );
    Ok(())
}

/// Normalize the binary path only. Even a one-line edit elsewhere in a
/// managed block (e.g. custom panel restart rules) must survive upgrades.
fn stock(body: &str) -> bool {
    let Some(literal) = body
        .lines()
        .nth(1)
        .and_then(|s| s.strip_prefix("  local aw = "))
    else {
        return false;
    };
    let Ok(binary) = serde_json::from_str::<String>(literal) else {
        return false;
    };
    if !Path::new(&binary).is_absolute() {
        return false;
    }
    let template = body.replacen(literal, "@AW@", 1);
    template == include_str!("assets/rex.lua.tmpl")
        || matches!(
            super::digest(&template).as_str(),
            // 2.0, 2.1–2.3, 2.4, 2.5.0
            "0064e7d62a5878c19c63f68a71ef56eeaf510639ae5197ed1371ba0a2f2d8c3d"
                | "5b356ecbda882ce80b6d05ea8be7b27883d314c02fc6327f590820a597421a77"
                | "aa8b790199a1331c096e5a994ccba6644142db43fd0e9c3367a270b47f6d3d73"
                | "8f21567177b262372f55dd0ea4c6b095b9b2a6c47fe9b0efd1f8b4da7e3b6594"
        )
}

pub(super) fn sync(add: bool) -> Result<()> {
    let path = config_path()?;
    let text = super::read_optional(&path)?;
    let label = "rex bindings";
    match marker::body(&text, "--", label)? {
        None if !add => return Ok(()),
        Some(body) if !stock(body) => {
            eprintln!("aw: keeping custom Rex bindings in {}", path.display());
            return Ok(());
        }
        _ => {}
    }
    let body = include_str!("assets/rex.lua.tmpl")
        .replace("@AW@", &serde_json::to_string(&super::aw_path()?)?);
    let updated = marker::render(&text, "--", label, &body);
    if updated != text {
        super::write_config(&path, &updated)?;
        eprintln!(
            "aw: updated {}. Run `rex config reload` to apply.",
            path.display()
        );
    }
    Ok(())
}
