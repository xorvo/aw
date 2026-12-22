//! AW guidance lives outside the project's shared instruction files.
use crate::{
    dash::state::{pane_state_path, PaneState},
    mux,
    paths::Paths,
    workspace::{meta::WorkspaceMeta, start::sh_quote},
};
use anyhow::{ensure, Context, Result};
use std::{
    env, fs,
    io::Read,
    path::{Path, PathBuf},
    process::Command,
};

const LOCAL: &str = ".agent-workspace/instructions.md";
const LIMIT: u64 = 8192;

#[derive(clap::Subcommand, Debug)]
pub enum Action {
    /// Edit this workspace's instructions or personal defaults
    Edit {
        #[arg(long)]
        global: bool,
    },
}

fn current(paths: &Paths) -> Result<(PathBuf, WorkspaceMeta)> {
    WorkspaceMeta::containing(paths, &env::current_dir()?)
        .context("run inside a managed aw workspace")
}

fn checked(path: &Path) -> Result<()> {
    ensure!(
        !path.is_symlink() && !path.parent().is_some_and(|p| p.is_symlink()),
        "refusing linked instructions at {}",
        path.display()
    );
    if let Ok(meta) = path.metadata() {
        ensure!(
            meta.is_file(),
            "expected a regular file at {}",
            path.display()
        );
    }
    Ok(())
}

fn read(path: &Path) -> Result<String> {
    checked(path)?;
    let file = match fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(String::new()),
        Err(e) => return Err(e.into()),
    };
    let mut s = String::new();
    file.take(LIMIT + 1).read_to_string(&mut s)?;
    ensure!(
        s.len() <= LIMIT as usize,
        "limit is {LIMIT} bytes per instruction file"
    );
    Ok(s)
}

fn edit(path: &Path) -> Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    checked(path)?;
    fs::create_dir_all(path.parent().unwrap())?;
    fs::OpenOptions::new()
        .append(true)
        .create(true)
        .mode(0o600)
        .open(path)?;
    let editor = env::var("VISUAL")
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| env::var("EDITOR").ok().filter(|s| !s.is_empty()))
        .unwrap_or_else(|| "vi".into());
    let mut parts = editor.split_whitespace();
    let mut cmd = if Path::new(&editor).is_file() {
        Command::new(&editor)
    } else {
        let mut cmd = Command::new(parts.next().context("empty editor")?);
        cmd.args(parts);
        cmd
    };
    ensure!(
        cmd.arg(path).status()?.success(),
        "editor exited unsuccessfully"
    );
    Ok(())
}

pub fn enabled() -> bool {
    env::var("AW_INSTRUCTIONS").as_deref() != Ok("0")
}

pub fn render(root: &Path, agent: &str, session: &str, pane: &str) -> String {
    let mut args = String::new();
    if !agent.is_empty() && !session.is_empty() {
        for (flag, v) in [("agent", agent), ("session", session)] {
            let value = if v
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b))
            {
                v.to_owned()
            } else {
                sh_quote(v)
            };
            args.push_str(&format!(" --{flag} {value}"));
        }
    }
    let bound = crate::rex::valid_block(pane) && !session.is_empty();
    if bound {
        args.push_str(&format!(" --pane {pane}"));
    }
    let mut text=format!(
        "AW workspace {}. Use this turn's session and pane in place of any older AW IDs. \
         Repositories may be independent. Preserve other agents' worktrees and uncommitted changes. \
         If supported, give unnamed conversations concise task names and keep manual names. \
         Use `aw context`, `aw output list --all` and `aw --help` for discovery.\n\
         Before replying, register finished deliverables with `aw output add{args} --title 'Short title' TARGET`. \
         Use an existing file, directory or stable HTTP(S) URL (PR, Notion, Jira, preview or media). \
         For a local branch add --kind branch --repo /path/to/repo and use the branch name as TARGET. \
         Skip credentials, signed URLs, citations, scratch files and tasks without deliverables. \
         Registration is best effort. Never create or send anything externally for this.",
         root.display());
    let parent = if agent.is_empty() || session.is_empty() {
        String::new()
    } else {
        format!(
            " --parent-agent {} --parent-session {}",
            sh_quote(agent),
            sh_quote(session)
        )
    };
    text.push_str(&format!("\nFor delegated CLI jobs use `aw worker run{parent} --title 'Task' -- COMMAND ...` (add --interactive before --title for terminal input). Track with `aw worker list`, `aw worker peek ID` and `aw worker wait ID`. Keep workers in the background. Never open Rex tabs, splits or windows for them unless explicitly requested."));
    if env::var_os("AW_WORKER_ID").is_some() {
        text.push_str(" You are a background worker. Leave Rex layout and focus to the user.");
    }
    if bound && crate::dash::notify::matches_sender(pane, session, root) {
        text.push_str(&format!(" For requested Cheers notifications linked to this session use `aw notify --session {} --pane {pane} 'Message'`. Add --attention when a response is needed.",sh_quote(session)));
    }
    if let Ok(paths) = Paths::from_env() {
        for (label, path) in [
            ("Personal", paths.install_dir.join("instructions.md")),
            ("Workspace", root.join(LOCAL)),
        ] {
            match read(&path) {
                Ok(s) if !s.trim().is_empty() => {
                    text.push_str(&format!("\n\n{label} preferences\n{}", s.trim()))
                }
                Err(e) => eprintln!("aw: skipping {}: {e}", path.display()),
                _ => {}
            }
        }
    }
    text
}

pub fn run(action: Option<Action>, context: bool) -> Result<()> {
    let paths = Paths::from_env()?;
    if let Some(Action::Edit { global }) = action {
        return edit(&if global {
            paths.install_dir.join("instructions.md")
        } else {
            current(&paths)?.0.join(LOCAL)
        });
    }
    let (root, meta) = current(&paths)?;
    let pane = mux::current_pane().unwrap_or_default();
    let state = if !pane.is_empty() {
        pane_state_path(&pane)
            .ok()
            .and_then(|p| PaneState::read(&p).ok())
            .filter(|s| {
                s.workspace == meta.name
                    && s.pane_id == pane
                    && !s.session_id.is_empty()
                    && s.agent_pid.is_none_or(crate::dash::state::pid_is_alive)
                    && env::var("CODEX_THREAD_ID").map_or(true, |id| s.session_id == id)
            })
    } else {
        None
    };
    let (agent, session, pane) = state
        .map(|s| (s.agent, s.session_id, s.pane_id))
        .or_else(|| {
            env::var("CODEX_THREAD_ID")
                .ok()
                .filter(|id| !id.is_empty() && !id.chars().any(char::is_control))
                .map(|id| ("codex".to_owned(), id, String::new()))
        })
        .unwrap_or_default();
    if context {
        println!(
            "Workspace  {}\nRoot       {}\nBase       {}\nBackend    {}",
            meta.name,
            root.display(),
            meta.base,
            if mux::use_rex() { "rex" } else { "tmux" }
        );
        if session.is_empty() {
            println!("Session    unknown")
        } else {
            let pane = if pane.is_empty() { "unverified" } else { &pane };
            println!("Agent      {agent}\nSession    {session}\nPane       {pane}");
        }
        println!(
            "Personal   {}\nLocal      {}",
            paths.install_dir.join("instructions.md").display(),
            root.join(LOCAL).display()
        );
    } else if enabled() {
        println!("{}", render(&root, &agent, &session, &pane));
    }
    Ok(())
}
