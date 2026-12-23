//! A local conversation library with separate, typed user controls. The
//! advisory model returns display text only. Never interpret it as an action.
mod advisor;
mod brief;
mod library;
mod ui;
use crate::{
    dash::state::{now_epoch as now, pane_state_path, PaneState, Status},
    paths::Paths,
    rex, worker,
    workspace::meta::WorkspaceMeta,
};
use anyhow::{bail, ensure, Context, Result};
use brief::{age, snapshot};
pub(crate) use library::Entry;
pub(crate) use library::{clip, fallback_title, record, remember_title};
use library::{edit, read, Book};
use serde_json::json;
use std::{
    env, fs,
    io::IsTerminal,
    path::{Path, PathBuf},
};

#[derive(clap::Args, Debug)]
pub struct Args {
    /// Keep a dedicated manager tab first in this Rex workspace
    #[arg(long, conflicts_with = "unpin")]
    pin: bool,
    /// Stop reopening the manager tab, leaving the current tab alone
    #[arg(long)]
    unpin: bool,
    #[arg(long, hide = true)]
    from: Option<String>,
    #[arg(long, hide = true)]
    task_ticket: Option<String>,
    #[arg(long, hide = true)]
    restored: bool,
    #[command(subcommand)]
    command: Option<Command>,
}
#[derive(clap::Subcommand, Debug)]
enum Command {
    /// Choose and test a signed-in manager CLI for this machine
    Setup,
    /// Start one agent with the exact task you supply
    Launch {
        #[arg(value_parser=["codex","claude","agy"])]
        agent: String,
        #[arg(long)]
        background: bool,
        #[arg(required=true,num_args=1..)]
        task: Vec<String>,
    },
    /// Show the current manager configuration and availability
    Status,
    #[command(hide = true)]
    Check,
}
#[derive(clap::Args, Debug)]
pub struct History {
    #[arg(long, global = true)]
    json: bool,
    /// Search across managed workspaces
    #[arg(long, global = true)]
    all: bool,
    #[command(subcommand)]
    command: Option<Action>,
}
#[derive(clap::Subcommand, Debug)]
enum Action {
    Search {
        #[arg(required=true,num_args=1..)]
        query: Vec<String>,
    },
    Show {
        id: String,
    },
    Rename {
        id: String,
        #[arg(required=true,num_args=1..)]
        title: Vec<String>,
    },
    Pin {
        id: String,
    },
    Unpin {
        id: String,
    },
    /// Remove an idle tab from view without stopping the agent
    Park {
        id: String,
    },
    /// File a closed conversation. Never terminate a live terminal.
    Archive {
        id: String,
    },
    /// Hide an attention item temporarily
    Snooze {
        id: String,
        #[arg(long, default_value_t = 60)]
        minutes: u32,
    },
}
pub(crate) fn shelf(name: &str) -> String {
    format!("AW Shelf {name}")
}
fn name(root: &Path) -> Result<&str> {
    root.file_name()
        .and_then(|s| s.to_str())
        .context("invalid workspace")
}
fn root() -> Result<PathBuf> {
    ensure!(library::enabled(), "AW history disabled");
    Ok(
        WorkspaceMeta::containing(&Paths::from_env()?, &env::current_dir()?)
            .context("run in an AW workspace")?
            .0,
    )
}
fn roots(all: bool) -> Result<Vec<PathBuf>> {
    ensure!(library::enabled(), "AW history disabled");
    if !all {
        return Ok(vec![root()?]);
    }
    let paths = Paths::from_env()?;
    let mut result: Vec<_> = fs::read_dir(&paths.workspaces_dir)?
        .flatten()
        .filter_map(|p| WorkspaceMeta::containing(&paths, &p.path()).map(|p| p.0))
        .collect();
    result.sort();
    result.dedup();
    Ok(result)
}
fn control() -> Result<()> {
    ensure!(
        env::var_os("AW_WORKER_ID").is_none(),
        "workers cannot operate the manager"
    );
    Ok(())
}
fn executable(agent: &str) -> Result<String> {
    let bin = match agent {
        "antigravity" | "agy" => "agy",
        "codex" | "claude" | "pi" | "kimi" | "opencode" => agent,
        _ => bail!("unsupported agent"),
    };
    crate::paths::which(bin)
        .filter(|p| p.is_absolute())
        .or_else(|| {
            let local = dirs::home_dir()?.join(".local/bin").join(bin);
            local.is_file().then_some(local)
        })
        .and_then(|p| p.to_str().map(String::from))
        .with_context(|| format!("{bin} not found"))
}
fn arguments(agent: &str, task: &str) -> Result<Vec<String>> {
    let task = task.trim();
    ensure!(
        !task.is_empty()
            && task.len() <= 4096
            && !task.starts_with(['-', '/'])
            && !task.chars().any(char::is_control),
        "enter a plain task in one line"
    );
    ensure!(
        matches!(agent, "codex" | "claude" | "agy"),
        "choose codex, claude or agy"
    );
    let mut args = vec![executable(agent)?];
    if agent == "agy" {
        args.push("--prompt-interactive".into());
    }
    args.push(task.to_owned());
    Ok(args)
}
// Rex persists launch commands. Only save a random, single-use reference
// there so restoring a tab cannot replay a user request.
fn dispatch(root: &Path, ticket: &str) -> Result<()> {
    use std::os::unix::process::CommandExt;
    ensure!(
        ticket.len() == 16 && ticket.bytes().all(|b| b.is_ascii_alphanumeric()),
        "invalid launch ticket"
    );
    let path = library::dir(root)?.join(format!("task-{ticket}"));
    ensure!(!path.is_symlink(), "linked launch ticket");
    let data = fs::read(&path).context("task already started or expired")?;
    fs::remove_file(path)?;
    let (expires, agent, task, path): (u64, String, String, String) =
        serde_json::from_slice(&data)?;
    ensure!(now() <= expires, "task expired");
    env::set_var("PATH", path);
    let args = arguments(&agent, &task)?;
    let error = std::process::Command::new(&args[0])
        .args(&args[1..])
        .current_dir(root)
        .exec();
    Err(error.into())
}
fn launch(root: &Path, agent: &str, task: &str, bg: bool) -> Result<String> {
    control()?;
    let task = task.trim();
    let args = arguments(agent, task)?;
    let n = name(root)?;
    let result = if bg {
        let w = worker::launch(
            root.into(),
            Some(clip(task, 64)),
            true,
            Some(("manager".into(), library::digest(n))),
            args,
        )?;
        format!("Background {agent} · {} · inspect in Activity", w.id)
    } else {
        use std::io::Write;
        let live = rex::organize::inspect(n)?;
        let guard = library::lock(root, "actions.lock")?;
        guard.lock()?;
        let mut ticket = tempfile::Builder::new()
            .prefix("task-")
            .rand_bytes(16)
            .tempfile_in(library::dir(root)?)?;
        ticket.write_all(&serde_json::to_vec(&(
            now() + 60,
            agent,
            task,
            env::var("PATH")?,
        ))?)?;
        let key = ticket.path().file_name().unwrap().to_string_lossy()[5..].to_string();
        let args = vec![
            crate::install::aw_path()?.display().to_string(),
            "manager".into(),
            "--task-ticket".into(),
            key,
        ];
        let (_, file) = ticket.keep()?;
        if let Err(err) = live.launch(n, root, root, &args) {
            let _ = fs::remove_file(file);
            return Err(err);
        }

        format!("Opened {agent} in a new tab")
    };
    edit(root, |b| {
        b.event("", format!("{result} · {}", clip(task, 90)));
        Ok(())
    })?;
    Ok(result)
}
fn reopen_args(e: &Entry) -> Result<Vec<String>> {
    ensure!(library::valid(&e.agent, &e.session), "invalid provider ID");
    let config = crate::config::Config::for_migration(&Paths::from_env()?.config_file)?;
    ensure!(
        !config.agent_config.resume_commands.contains_key(&e.agent),
        "custom resume policy, use your provider's resume command for {}",
        e.session
    );
    let flag = match e.agent.as_str() {
        "antigravity" => "--conversation",
        "claude" => "--resume",
        "codex" => "resume",
        "pi" | "kimi" | "opencode" => "--session",
        _ => bail!("unsupported provider"),
    };
    if e.agent == "pi" {
        let path = Path::new(&e.session).canonicalize()?;
        ensure!(
            path.is_file()
                && path.starts_with(
                    dirs::home_dir()
                        .context("no home")?
                        .join(".pi/agent/sessions")
                        .canonicalize()?
                ),
            "outside Pi session directory"
        );
    }
    Ok(vec![executable(&e.agent)?, flag.into(), e.session.clone()])
}
fn resume_in(root: &Path, id: &str) -> Result<String> {
    control()?;
    let n = name(root)?;
    let guard = library::lock(root, "actions.lock")?;
    guard.lock()?;
    let book = read(root)?;
    let e = book.resolve(id)?;
    ensure!(
        !worker::list(root)?
            .iter()
            .any(|w| w.id == e.worker && w.code.is_none()),
        "open the running worker in Activity"
    );
    let live = rex::organize::inspect(n)?;
    if live.bring_back(e)? {
        return Ok(format!("Focused {}", e.title));
    }
    ensure!(
        e.state != "opening" || now().saturating_sub(e.updated) >= 30,
        "a resume is already pending"
    );
    let cwd = e
        .cwd
        .canonicalize()
        .context("original directory is missing")?;
    ensure!(
        cwd.starts_with(root) && cwd.is_dir(),
        "original directory outside this workspace"
    );
    let args = reopen_args(e)?;
    let pane = live.launch(n, root, &cwd, &args)?;
    edit(root, |b| {
        if let Some(row) = b.entries.get_mut(&e.id) {
            if row.updated == e.updated && row.pane == e.pane {
                row.pane = pane.clone();
                row.pid = 0;
                row.archived = false;
                row.state = "opening".into();
                row.updated = now();
            }
        }
        b.event(&e.id, "requested exact resume".into());
        Ok(())
    })?;
    for _ in 0..12 {
        if let Some((agent, session)) = crate::output::pane_session(&pane) {
            ensure!(
                agent == e.agent && session == e.session,
                "agent reported a different conversation, inspect the new tab"
            );
            return Ok(format!("Resumed {} · {}", e.agent, e.id));
        }
        std::thread::sleep(std::time::Duration::from_millis(120));
    }
    Ok(format!(
        "Requested {} resume · {} · awaiting provider confirmation",
        e.agent, e.id
    ))
}
pub fn resume(id: &str) -> Result<()> {
    println!("{}", resume_in(&root()?, id)?);
    Ok(())
}
fn change(root: &Path, kind: &str, id: &str, text: &str) -> Result<String> {
    control()?;
    let n = name(root)?;
    let guard = library::lock(root, "actions.lock")?;
    guard.lock()?;
    let row = read(root)?.resolve(id)?.clone();
    if kind == "park" {
        ensure!(
            !worker::list(root)?
                .iter()
                .any(|w| w.code.is_none() && w.parent_session == row.session),
            "wait for dependent workers"
        );
        rex::organize::inspect(n)?.park(n, &row, None)?;
    }
    if kind == "archive" {
        let mut check = row.clone();
        rex::organize::inspect(n)?.annotate(&mut check);
        ensure!(
            !row.pinned
                && matches!(check.live.as_str(), "saved" | "archived")
                && !matches!(row.state.as_str(), "working" | "waiting" | "opening"),
            "park live sessions first. Archive only closed conversations"
        );
    }
    edit(root, |b| {
        let e = b.entries.get_mut(&row.id).context("conversation changed")?;
        match kind {
            "rename" => {
                let title = clip(text, 80);
                ensure!(!title.is_empty(), "include a name");
                e.manual = true;
                e.title = title;
            }
            "pin" => e.pinned = true,
            "unpin" => e.pinned = false,
            "snooze" => e.snoozed = now() + 60 * u64::from(text.parse::<u32>()?),
            "archive" => e.archived = true,
            "park" => {}
            _ => bail!("unknown action"),
        }
        let msg = format!("{kind} · {}", e.title);
        b.event(&row.id, msg.clone());
        Ok(msg)
    })
}
pub fn history(args: History) -> Result<()> {
    let mut out = vec![];
    for root in roots(args.all)? {
        let n = name(&root)?;
        let query = match &args.command {
            None => String::new(),
            Some(Action::Search { query }) => query.join(" "),
            Some(a) => {
                ensure!(!args.all, "select a workspace first");
                let (cmd, id, value) = match a {
                    Action::Show { id } => {
                        let b = snapshot(&root)?;
                        let r = b.book.resolve(id)?;
                        println!("{}", serde_json::to_string_pretty(&b.detail(r))?);
                        return Ok(());
                    }
                    Action::Pin { id } => ("pin", id, String::new()),
                    Action::Unpin { id } => ("unpin", id, String::new()),
                    Action::Park { id } => ("park", id, String::new()),
                    Action::Archive { id } => ("archive", id, String::new()),
                    Action::Snooze { id, minutes } => ("snooze", id, minutes.to_string()),
                    Action::Rename { id, title } => ("rename", id, title.join(" ")),
                    Action::Search { .. } => unreachable!(),
                };
                let msg = change(&root, cmd, id, &value)?;
                println!(
                    "{}",
                    if args.json {
                        json!({"result":msg}).to_string()
                    } else {
                        msg
                    }
                );
                return Ok(());
            }
        };
        let snap = snapshot(&root)?;
        for e in snap.matches(&query) {
            if args.json {
                out.push(snap.detail(e))
            } else {
                println!("{n}  {}", e.label());
            }
        }
    }
    if args.json {
        println!("{}", serde_json::to_string_pretty(&out)?);
    }
    Ok(())
}
pub fn catchup(all: bool, seen: bool, json: bool) -> Result<()> {
    let mut out = vec![];
    for root in roots(all)? {
        let since = now();
        let snap = snapshot(&root)?;
        let summary = snap.brief();
        if json {
            out.push(json!({"workspace":name(&root)?,"since":snap.book.seen,"brief":summary,"workers":snap.jobs,"sessions":snap.matches("").iter().map(|e|snap.detail(e)).collect::<Vec<_>>()}));
        } else {
            println!("✦ {}\n{}", name(&root)?, summary);
        }
        if seen {
            mark(&root, since)?;
        }
    }
    if json {
        println!("{}", serde_json::to_string_pretty(&out)?);
    }
    Ok(())
}
fn mark(root: &Path, through: u64) -> Result<()> {
    control()?;
    edit(root, |b| {
        b.seen = b.seen.max(through);
        Ok(())
    })
}
pub const CATCHUP: &str = "Catch me up. What needs my decision first? What changed since review, and which idle tabs can I safely put away? Include exact conversation IDs and skip empty sections.";
pub fn ask(question: &str) -> Result<()> {
    control()?;
    let agent = advisor::configured()?;
    println!("{}", advisor::answer(&root()?, question, &agent)?);
    Ok(())
}
pub fn run(args: Args) -> Result<()> {
    control()?;
    let direct = args.from.is_none() && !args.restored;
    if let Some(from) = args.from {
        ensure!(rex::valid_block(&from), "invalid source pane");
        let (session, _) = rex::location(&from)?;
        let n = session.strip_prefix("aw-").context("not an AW tab")?;
        ensure!(
            Path::new(n).file_name() == Some(n.as_ref()),
            "invalid workspace"
        );
        let dir = Paths::from_env()?.workspace_dir(n);
        env::set_current_dir(&dir)?;
    }
    if matches!(args.command, Some(Command::Setup)) {
        ensure!(
            direct && args.task_ticket.is_none() && !args.pin && !args.unpin,
            "run aw manager setup in your shell"
        );
        ensure!(library::enabled(), "AW history disabled");
        if advisor::configure()?.is_some() {
            println!("Run aw manager in a workspace or press Ctrl+B then Shift+M in Rex.");
        }
        return Ok(());
    }
    let root = root()?;
    env::set_current_dir(&root)?;
    if let Some(ticket) = args.task_ticket {
        return dispatch(&root, &ticket);
    }
    // Configuration diagnostics and removing a saved pin must work even
    // after the user removes the agent or its credentials.
    let configured = advisor::configured();
    match args.command {
        Some(Command::Setup) => unreachable!(),
        Some(Command::Status) => match configured {
            Ok(agent) => println!(
                "{} · {} · {}",
                name(&root)?,
                agent.label(),
                activity(name(&root)?)
            ),
            Err(err) => println!("{} · {err}", name(&root)?),
        },
        Some(Command::Check) => {
            configured?;
        }
        Some(Command::Launch {
            agent,
            task,
            background,
        }) => {
            configured?;
            println!("{}", launch(&root, &agent, &task.join(" "), background)?);
        }
        None if args.unpin => edit(&root, |b| {
            b.manager_tab.clear();
            Ok(())
        })?,
        None if args.pin => {
            configured?;
            pin(&root, true)?;
        }
        None => {
            let agent = match configured {
                Ok(agent) => agent,
                Err(_)
                    if direct
                        && std::io::stdin().is_terminal()
                        && std::io::stdout().is_terminal() =>
                {
                    let Some(agent) = advisor::configure()? else {
                        return Ok(());
                    };
                    agent
                }
                Err(e) => return Err(e),
            };
            ensure!(std::io::stdin().is_terminal() && std::io::stdout().is_terminal(),
                "AW Manager requires a terminal. Use aw ask for a question or aw catchup for a briefing");
            ui::run(&root, agent)?;
        }
    }
    Ok(())
}
fn pin(root: &Path, focus: bool) -> Result<()> {
    let n = name(root)?;
    let guard = library::lock(root, "actions.lock")?;
    guard.lock()?;
    let old = read(root)?.manager_tab;
    let id = rex::organize::inspect(n)?.manager_tab(n, root, &old, focus)?;
    edit(root, |b| {
        b.manager_tab = id;
        Ok(())
    })
}
pub(crate) fn on_open(dir: &Path) {
    if !library::enabled() || env::var_os("AW_WORKER_ID").is_some() {
        return;
    }
    if let Ok(root) = dir.canonicalize() {
        if read(&root).is_ok_and(|b| !b.manager_tab.is_empty()) && advisor::configured().is_ok() {
            if let Err(e) = pin(&root, false) {
                eprintln!("aw: manager tab: {e}");
            }
        }
    }
}
pub(crate) fn indicator(n: &str) -> String {
    if !library::enabled() || advisor::configured().is_err() {
        return String::new();
    }
    activity(n)
}
fn activity(n: &str) -> String {
    let check = |file: &str| -> Result<bool> {
        let root = Paths::from_env()?.workspace_dir(n).canonicalize()?;
        let path = library::dir(&root)?.join(file);
        if !path.exists() {
            return Ok(false);
        }
        let lock = fs::File::options().write(true).open(path)?;
        Ok(lock.try_lock().is_err())
    };
    if check("thinking.lock").unwrap_or(false) {
        "✦ Manager · thinking".into()
    } else if check("housekeeping.lock").unwrap_or(false) {
        "✦ Manager · organizing".into()
    } else {
        "✦ Manager".into()
    }
}

// Called by the existing panel refresh leader. Default is suggestions only.
pub(crate) fn housekeeping<'a>(names: impl Iterator<Item = &'a str>) {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    if !library::enabled() || NEXT.load(Ordering::Relaxed) > now() {
        return;
    }
    NEXT.store(now() + 60, Ordering::Relaxed);
    let Ok(agent) = advisor::configured() else {
        return;
    };
    let delay = agent.auto_park_hours.saturating_mul(3600);
    if delay == 0 || control().is_err() {
        return;
    }
    for n in names {
        if organize(n, delay).unwrap_or(false) {
            break;
        }
    }
}
fn organize(n: &str, delay: u64) -> Result<bool> {
    let paths = Paths::from_env()?;
    let root = paths.workspace_dir(n).canonicalize()?;
    ensure!(
        root.parent() == Some(paths.workspaces_dir.canonicalize()?.as_path()),
        "outside AW"
    );
    let guard = library::lock(&root, "actions.lock")?;
    guard.try_lock()?;
    let book = read(&root)?;
    let stale: Vec<_> = book
        .entries
        .values()
        .filter(|e| {
            !e.pinned
                && !e.archived
                && e.worker.is_empty()
                && !e.pane.is_empty()
                && matches!(e.state.as_str(), "done" | "idle")
                && now().saturating_sub(e.updated) >= delay
        })
        .collect();
    if stale.is_empty() {
        return Ok(false);
    }
    let busy = library::lock(&root, "housekeeping.lock")?;
    busy.try_lock()?;
    let jobs = worker::list(&root)?;
    let live = rex::organize::inspect(n)?;
    for e in stale {
        if jobs
            .iter()
            .any(|w| w.code.is_none() && w.parent_session == e.session)
        {
            continue;
        }
        if live.park(n, e, Some(delay)).is_ok() {
            edit(&root, |b| {
                b.event(&e.id, "auto-park".into());
                Ok(())
            })?;
            return Ok(true);
        }
    }
    Ok(false)
}
