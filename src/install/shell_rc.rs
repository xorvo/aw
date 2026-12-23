//! `aw install shell` — append `eval "$(aw shell-init <shell>)"` to the
//! user's rc file.

use std::path::PathBuf;

use anyhow::Result;

use crate::cli::ShellKind;
use crate::install::marker;

pub fn install(shell: ShellKind) -> Result<()> {
    sync(shell, true)
}

pub(super) fn sync(shell: ShellKind, add: bool) -> Result<()> {
    let home = dirs::home_dir().ok_or_else(|| anyhow::anyhow!("no home dir"))?;
    let (rc, name): (PathBuf, &str) = match shell {
        ShellKind::Zsh => (home.join(".zshrc"), "zsh"),
        ShellKind::Bash => (home.join(".bashrc"), "bash"),
        ShellKind::Fish => (home.join(".config/fish/config.fish"), "fish"),
    };
    let body = match shell {
        ShellKind::Fish => "source (aw shell-init fish | psub)".to_owned(),
        _ => format!("eval \"$(aw shell-init {})\"", name),
    };
    let existing = super::read_optional(&rc)?;
    if let Some(current) = marker::body(&existing, "#", "shell-init")? {
        if current.trim_end() != body {
            eprintln!("aw: keeping custom shell integration in {}", rc.display());
            return Ok(());
        }
    } else if !add {
        return Ok(());
    }
    // macOS non-login shells skip /etc/zprofile. Make the standard Starship
    // location visible before the user's existing prompt initialization.
    let mut updated = marker::render(&existing, "#", "shell-init", &body);
    if matches!(shell, ShellKind::Zsh)
        && existing.contains("starship init zsh")
        && !existing.contains("# >>> aw Rex prompt path >>>")
    {
        let prefix = r#"# >>> aw Rex prompt path >>>
if [[ $OSTYPE == darwin* && -n ${REX_BLOCK-} && -x /usr/local/bin/starship && :$PATH: != *:/usr/local/bin:* ]]; then
  path+=(/usr/local/bin)
fi
# <<< aw Rex prompt path <<<
"#;
        updated.insert_str(0, prefix);
    }
    if updated != existing {
        super::write_config(&rc, &updated)?;
    }
    if add {
        println!("✅ Shell hook installed in {}", rc.display());
        println!("   Open a new shell or run: source {}", rc.display());
    }
    Ok(())
}
