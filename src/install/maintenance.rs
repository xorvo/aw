//! Reconcile a full install once per upgrade and when a new agent appears.
//! Never run the interactive installer from a workspace command. In particular
//! _shell-start's stdout is executable shell source.
use super::*;
use anyhow::ensure;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, PartialEq)]
struct Receipt {
    version: String,
    binary: PathBuf,
    agents: Vec<String>,
}

impl Receipt {
    fn current() -> Result<Self> {
        let agents = ["claude", "codex", "pi", "agy", "opencode", "kimi"]
            .into_iter()
            .filter(|name| crate::paths::which(name).is_some())
            .map(String::from)
            .collect();
        Ok(Self {
            version: env!("CARGO_PKG_VERSION").into(),
            binary: aw_path()?,
            agents,
        })
    }

    fn has(&self, name: &str) -> bool {
        self.agents.iter().any(|a| a == name)
    }

    fn save(&self, path: &Path) -> Result<()> {
        let text = serde_json::to_string_pretty(self)? + "\n";
        if read_optional(path)? != text {
            write_config(path, &text)?;
        }
        Ok(())
    }
}

fn receipt() -> Result<PathBuf> {
    let path = crate::paths::Paths::from_env()?
        .install_dir
        .join("integrations.json");
    ensure!(!path.is_symlink(), "ignoring linked {}", path.display());
    Ok(path)
}

// Pre-receipt versions of install all wrote both the shell marker and
// terminal bindings. Also recognize setups where the bindings moved but
// one of the original agent hooks is still present.
fn legacy(home: &Path) -> bool {
    let shell = [".zshrc", ".bashrc", ".config/fish/config.fish"]
        .iter()
        .any(|p| marker::has(&home.join(p), "#", "shell-init"));
    if !shell {
        return false;
    }
    rex::config_path().is_ok_and(|p| marker::has(&p, "--", "rex bindings"))
        || tmux::tmux_candidate_configs().is_ok_and(|items| {
            items
                .iter()
                .any(|c| marker::has(&c.path, "#", "tmux bindings"))
        })
        || [".claude/settings.json", ".codex/hooks.json"]
            .iter()
            .any(|p| fs::read_to_string(home.join(p)).is_ok_and(|s| s.contains("aw hook --agent ")))
}

fn lock(path: &Path) -> Result<fs::File> {
    let dir = path.parent().context("missing install directory")?;
    fs::create_dir_all(dir)?;
    let file = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join("integrations.lock"))?;
    file.lock()?;
    Ok(file)
}

#[derive(Default)]
struct Report {
    manual: bool,
    failed: Vec<&'static str>,
}

impl Report {
    fn step(&mut self, label: &'static str, result: Result<()>) {
        match result {
            Ok(()) if self.manual => println!("✓ {label}"),
            Ok(()) => (),
            Err(e) => {
                eprintln!("aw: {label}: {e:#}");
                self.failed.push(label);
            }
        }
    }

    fn agents(&mut self, current: &Receipt, home: &Path) {
        for (agent, file) in [
            ("claude", ".claude/settings.json"),
            ("codex", ".codex/hooks.json"),
        ] {
            if self.manual
                || current.has(agent)
                || fs::read_to_string(home.join(file))
                    .is_ok_and(|s| s.contains(&format!("aw hook --agent {agent}")))
            {
                self.step(agent, hooks::install(agent));
            }
        }
        if self.manual || current.has("pi") || home.join(".pi/agent/extensions/aw-dash").exists() {
            self.step("Pi", pi::install(false));
        }
        if current.has("agy")
            || fs::read_to_string(home.join(".gemini/config/hooks.json"))
                .is_ok_and(|s| s.contains("\"aw-outputs\""))
        {
            self.step("Antigravity", antigravity::install());
        }
        self.step("fallback skill", guidance::skill());
    }

    fn finish(self) -> Result<()> {
        ensure!(
            self.failed.is_empty(),
            "incomplete setup ({})",
            self.failed.join(", ")
        );
        Ok(())
    }
}

pub(super) fn install(all: bool) -> Result<()> {
    let path = receipt()?;
    let _lock = lock(&path)?;
    let home = dirs::home_dir().context("missing home directory")?;
    let current = Receipt::current()?;
    let mut report = Report {
        manual: true,
        ..Default::default()
    };
    if all {
        report.step("shell", run_shell(None));
    }
    report.agents(&current, &home);
    if all {
        if crate::mux::use_rex() {
            report.step("Rex bindings", rex::sync(true));
        } else {
            report.step("tmux bindings", tmux::sync(true));
        }
        if hammerspoon::available() {
            report.step("Hammerspoon", hammerspoon::sync(true));
        }
        report.finish()?;
        current.save(&path)?;
        println!(
            "AW setup complete. Managed integrations will be checked when you open a workspace."
        );
        Ok(())
    } else {
        report.finish()
    }
}

fn disabled() -> bool {
    std::env::var("AW_AUTO_INSTALL").as_deref() == Ok("0")
        || std::env::var_os("AW_WORKER_ID").is_some()
}

pub(super) fn status(home: &Path) -> Result<&'static str> {
    if disabled() {
        return Ok("off");
    }
    let path = receipt()?;
    if path.try_exists()? {
        let previous: Receipt = serde_json::from_str(&fs::read_to_string(path)?)?;
        if previous == Receipt::current()? {
            return Ok("on");
        }
    } else if !legacy(home) {
        return Ok("manual setup — aw install all");
    }
    Ok("update pending on next workspace open")
}

pub fn maintain() {
    if disabled() {
        return;
    }
    if let Err(e) = refresh() {
        eprintln!("aw: integration update: {e:#}. Run 'aw doctor' to check your setup.");
    }
}

fn refresh() -> Result<()> {
    let path = receipt()?;
    let home = dirs::home_dir().context("missing home directory")?;
    if !path.try_exists()? && !legacy(&home) {
        return Ok(());
    }
    let _lock = lock(&path)?;
    let current = Receipt::current()?;
    let previous = if path.try_exists()? {
        Some(
            serde_json::from_str::<Receipt>(&fs::read_to_string(&path)?)
                .with_context(|| format!("parse {}", path.display()))?,
        )
    } else {
        None
    };
    if previous.as_ref() == Some(&current) {
        return Ok(());
    }
    let mut report = Report::default();
    report.agents(&current, &home);
    if previous
        .as_ref()
        .is_none_or(|old| old.version != current.version || old.binary != current.binary)
    {
        for shell in [ShellKind::Zsh, ShellKind::Bash, ShellKind::Fish] {
            report.step("shell", shell_rc::sync(shell, false));
        }
        report.step("Rex bindings", rex::sync(false));
        report.step("tmux bindings", tmux::sync(false));
        report.step("Hammerspoon", hammerspoon::sync(false));
    }
    report.finish()?;
    current.save(&path)
}
