//! Rex reads one Lua config, with an optional explicit path override.
use crate::install::marker;
use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

pub fn install(path: Option<&Path>, uninstall: bool) -> Result<()> {
    let path = path
        .map(Path::to_owned)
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
        .context("cannot find Rex config")?;
    let label = "rex bindings";
    if uninstall {
        marker::remove(&path, "--", label)?;
    } else {
        if path.exists() {
            std::fs::read_to_string(&path)?;
        }
        let exe = crate::paths::which("aw").unwrap_or(std::env::current_exe()?);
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
