//! Only an explicit terminal invocation may offer setup. A successful probe
//! uses synthetic data and the very same adapter as a real question.
use super::*;
use std::io::{self, Write};

fn read_config(path: &Path) -> Result<Option<Vec<u8>>> {
    ensure!(
        !path.is_symlink(),
        "refusing to replace linked manager settings"
    );
    match fs::read(path) {
        Ok(data) => Ok(Some(data)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

pub(in crate::manager) fn configure() -> Result<Option<Agent>> {
    ensure!(
        io::stdin().is_terminal() && io::stdout().is_terminal(),
        "run aw manager setup in a terminal"
    );
    ensure!(
        env::var_os("AW_MANAGER_PROVIDER").is_none() && env::var_os("AW_MANAGER_MODEL").is_none(),
        "unset AW_MANAGER_PROVIDER and AW_MANAGER_MODEL before setup"
    );
    let dir = Paths::from_env()?.install_dir;
    let path = dir.join("manager.yaml");
    let original = read_config(&path)?;
    let mut doc: serde_yaml::Mapping = match original.as_deref() {
        Some(data) if !data.iter().all(u8::is_ascii_whitespace) => {
            serde_yaml::from_slice(data).context("invalid manager.yaml, original left intact")?
        }
        _ => Default::default(),
    };
    println!("\n✦  Set up AW Manager\n");
    println!(
        "Choose a CLI for all workspaces on this machine. Each workspace has its own history."
    );
    println!("Questions share session summaries, output titles, activity, notes and recent manager chat.");
    println!("AW uses the CLI login and skips shell aliases. The manager has no project tools.\n");
    let mut choices = vec![];
    for (provider, label) in [("codex", "Codex"), ("claude", "Claude Code")] {
        if let Ok(agent) = from_settings(Settings {
            provider: provider.into(),
            ..Settings::default()
        }) {
            let path = agent.bin.as_ref().context("missing CLI path")?;
            println!(
                "  {}   {label:<14} {}",
                choices.len() + 1,
                clip(&path.to_string_lossy(), 180)
            );
            choices.push((provider, agent));
        }
    }
    if executable("agy").is_ok() {
        println!("  –   Antigravity    worker only · tool isolation unverified");
    }
    ensure!(!choices.is_empty(), "Install Codex and run codex login, or install Claude Code and run claude auth login. Then run aw manager again");
    println!("\nSelecting an agent sends a small test without workspace data.\nAW saves the choice only if the test succeeds.\n");
    loop {
        print!("Agent [1] or q to cancel  › ");
        io::stdout().flush()?;
        let mut line = String::new();
        if io::stdin().read_line(&mut line)? == 0 || matches!(line.trim(), "q" | "Q") {
            println!("Setup cancelled. Nothing changed.");
            return Ok(None);
        }
        let choice = if line.trim().is_empty() {
            "1"
        } else {
            line.trim()
        };
        let Some((name, agent)) = choices
            .iter()
            .enumerate()
            .find(|(i, (name, _))| choice == (i + 1).to_string() || choice == *name)
            .map(|(_, a)| a)
        else {
            println!("Enter a listed number or q.");
            continue;
        };
        println!("Checking {name}…");
        let test = json!({"question":"This is a connection test. Reply with exactly AW_READY.","manager":agent.label()});
        let probe = match harness::run(agent, test) {
            Ok(reply) if reply.text.trim() == "AW_READY" => reply,
            Ok(_) => {
                println!("Unexpected test reply. Nothing saved.");
                continue;
            }
            Err(err) => {
                println!("{err}. Nothing saved.");
                continue;
            }
        };
        doc.insert("provider".into(), (*name).into());
        doc.insert("executable".into(), serde_yaml::to_value(&agent.bin)?);
        doc.insert("model".into(), probe.model.unwrap_or_default().into());
        let data = serde_yaml::to_string(&doc)?;
        let selected = from_settings(serde_yaml::from_str(&data)?)?;
        fs::create_dir_all(&dir)?;
        let mut tmp = tempfile::NamedTempFile::new_in(&dir)?;
        tmp.write_all(data.as_bytes())?;
        ensure!(
            read_config(&path)? == original,
            "manager settings changed during setup, rerun aw manager setup"
        );
        if original.is_none() {
            tmp.persist_noclobber(&path)?;
        } else {
            tmp.persist(&path)?;
        }
        println!("✓  {} · saved to {}", selected.label(), path.display());
        return Ok(Some(selected));
    }
}
