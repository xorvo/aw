//! Workers have a workspace owner and their own lifecycle, independent of
//! pane state. Only explicit launches enter this registry.
mod process;
pub(crate) use process::launch;
mod terminal;
use crate::{
    dash::{cache_root, state::now_epoch},
    paths::Paths,
    rex,
    workspace::meta::WorkspaceMeta,
};
use anyhow::{ensure, Context, Result};
pub use process::runner;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    env,
    fs::{self, File},
    io::Write,
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(clap::Args, Debug)]
pub struct Args {
    /// Machine-readable result
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    command: Action,
}
#[derive(clap::Subcommand, Debug)]
enum Action {
    /// Start a background job. The default mode has no terminal or stdin.
    Run {
        #[arg(long)]
        title: Option<String>,
        /// Allocate a detached Rex terminal that can later receive input
        #[arg(long)]
        interactive: bool,
        #[arg(long, requires = "parent_agent")]
        parent_session: Option<String>,
        #[arg(long, requires = "parent_session")]
        parent_agent: Option<String>,
        #[arg(last=true,required=true,num_args=1..)]
        command: Vec<String>,
    },
    /// List active and recent workers in this workspace
    List,
    /// Read recent output without focusing the terminal
    Peek {
        id: String,
        #[arg(long, default_value_t = 40)]
        lines: usize,
    },
    /// Bring a live interactive worker into this window
    Attach {
        id: String,
        #[arg(long)]
        anchor: Option<String>,
    },
    /// Hide the worker without ending it
    Detach { id: String },
    /// Wait and return the command's exit status
    Wait { id: String },
    /// Stop a running command, retaining its recent output
    Stop { id: String },
    /// Remove a finished worker and its saved log
    Dismiss { id: String },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Worker {
    pub id: String,
    pub root: PathBuf,
    pub title: String,
    pub program: String,
    pub started: u64,
    pub finished: Option<u64>,
    pub code: Option<i32>,
    pub status: String,
    pub parent_agent: String,
    pub parent_session: String,
    pub parent_pane: String,
    pub sid: String,
    pub block: String,
}

fn base() -> Result<PathBuf> {
    Ok(cache_root()?.join("workers"))
}
fn valid(id: &str) -> bool {
    id.len() == 12 && id.bytes().all(|c| c.is_ascii_alphanumeric())
}
fn dir(id: &str) -> Result<PathBuf> {
    ensure!(valid(id), "invalid worker ID");
    Ok(base()?.join(id))
}
fn atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut tmp = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
    tmp.write_all(bytes)?;
    tmp.persist(path)?;
    Ok(())
}
fn read(id: &str) -> Result<Worker> {
    let path = dir(id)?.join("worker.json");
    let mut w: Worker = serde_json::from_slice(&fs::read(path).context("worker not found")?)?;
    ensure!(w.id == id, "worker ID mismatch");
    if w.code.is_none() && (w.path("waiting")?.exists() || w.path("blocked")?.exists()) {
        w.status = "waiting".into();
    }
    Ok(w)
}

pub fn current() -> Result<Option<Worker>> {
    env::var("AW_WORKER_ID")
        .ok()
        .map(|id| read(&id))
        .transpose()
}

pub fn activity(waiting: bool) -> Result<()> {
    if let Some(w) = current()? {
        let flag = w.path("waiting")?;
        if waiting {
            File::create(flag)?;
        } else {
            let _ = fs::remove_file(flag);
        }
    }
    Ok(())
}

fn all() -> Result<Vec<Worker>> {
    let entries = match fs::read_dir(base()?) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        other => other?,
    };
    let mut workers = Vec::new();
    for item in entries {
        let item = item?;
        if !item.file_type()?.is_dir() {
            continue;
        }
        let id = item.file_name();
        let id = id.to_string_lossy();
        if !valid(&id) {
            continue;
        }
        if let Ok(w) = read(&id) {
            workers.push(w);
        }
    }
    workers.sort_by_key(|w| std::cmp::Reverse((w.started, w.id.clone())));
    Ok(workers)
}
pub fn blocks() -> Result<HashSet<String>> {
    // Isolate a damaged job record from normal pane discovery.
    let mut ids = HashSet::new();
    if let Ok(entries) = fs::read_dir(base()?) {
        for entry in entries.flatten() {
            if valid(&entry.file_name().to_string_lossy()) {
                if let Ok(id) = fs::read_to_string(entry.path().join("block")) {
                    if rex::valid_block(&id) {
                        ids.insert(id);
                    }
                }
            }
        }
    }
    Ok(ids)
}
pub fn list(root: &Path) -> Result<Vec<Worker>> {
    Ok(all()?.into_iter().filter(|w| w.root == root).collect())
}

impl Worker {
    fn path(&self, file: &str) -> Result<PathBuf> {
        Ok(dir(&self.id)?.join(file))
    }
    fn save(&self) -> Result<()> {
        atomic(&self.path("worker.json")?, &serde_json::to_vec(self)?)
    }
    fn lock(&self) -> Result<File> {
        let file = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(self.path("lock")?)?;
        file.lock()?;
        Ok(file)
    }
    fn finish(&mut self, code: i32) -> Result<()> {
        self.code = Some(code);
        self.finished = Some(now_epoch());
        self.status = if self.path("stop")?.exists() {
            "stopped"
        } else if code == 0 {
            "done"
        } else {
            "error"
        }
        .into();
        self.save()?;
        let _ = fs::remove_file(self.path("launch")?);
        let _ = fs::remove_file(self.path("block")?);
        Ok(())
    }
    pub fn dismiss(&self) -> Result<()> {
        let _lock = self.lock()?;
        let w = read(&self.id)?;
        ensure!(
            w.code.is_some(),
            "stop the running worker before dismissing it"
        );
        fs::remove_dir_all(dir(&w.id)?)?;
        Ok(())
    }
    fn stop(&self) -> Result<()> {
        let _lock = self.lock()?;
        let mut w = read(&self.id)?;
        ensure!(w.code.is_none(), "worker already finished");
        if w.block.is_empty() {
            File::create(w.path("stop")?)?;
        } else {
            w.close_terminal(true)?;
        }
        Ok(())
    }
    pub fn peek(&self) -> Result<String> {
        let bytes = if !self.block.is_empty() && self.code.is_none() {
            self.capture()
                .or_else(|_| fs::read(self.path("log")?).map_err(anyhow::Error::from))?
        } else {
            match fs::read(self.path("log")?) {
                Ok(data) => data,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => vec![],
                Err(e) => return Err(e.into()),
            }
        };
        Ok(clean(&String::from_utf8_lossy(&bytes)))
    }
}

fn clean(s: &str) -> String {
    // Never replay escape sequences from a worker into the user's terminal.
    s.chars()
        .filter(|c| {
            *c == '\n'
                || *c == '\t'
                || (!c.is_control() && !matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
        })
        .collect()
}

// Called from the elected panel reader and the CLI. Never infer completion
// from an agent's Stop hook, which can be a turn boundary.
pub fn refresh() -> Result<()> {
    let mut failures = std::collections::HashMap::new();
    let jobs = all()?;
    let states = terminal::sample(&jobs).unwrap_or_default();
    for mut w in jobs {
        if w.code.is_none() {
            if !w.block.is_empty() {
                let state = states.get(&w.block).map(String::as_str);
                let flag = w.path("blocked")?;
                if matches!(state, Some("blocked" | "error")) {
                    if !flag.exists() {
                        let _ = File::create(flag);
                    }
                } else if state.is_some() && flag.exists() {
                    let _ = fs::remove_file(flag);
                }
                if matches!(state, Some("exit" | "gone") | None) || w.abandoned().unwrap_or(true) {
                    let _ = w.poll_terminal();
                }
            } else if now_epoch().saturating_sub(w.started) > 10 {
                if let Ok(lease) = File::open(w.path("lease")?) {
                    if lease.try_lock().is_ok() {
                        let _lock = w.lock()?;
                        w = read(&w.id)?;
                        if w.code.is_none() {
                            w.finish(125)?;
                        }
                    }
                }
            }
        }
        if let Some(end) = w.finished {
            let count = failures.entry(w.root.clone()).or_insert(0usize);
            if w.code != Some(0) {
                *count += 1;
            }
            if (w.code == Some(0) && now_epoch().saturating_sub(end) >= 1800)
                || (w.code != Some(0) && *count > 20)
            {
                let _ = w.dismiss();
            }
        }
    }
    Ok(())
}

pub fn collapse(block: &str) -> Result<()> {
    ensure!(rex::valid_block(block), "invalid block");
    if let Some(w) = all()?
        .into_iter()
        .find(|w| w.block == block && w.code.is_none())
    {
        w.detach()?;
    }
    Ok(())
}

fn show(json: bool, w: &Worker) -> Result<()> {
    if json {
        println!("{}", serde_json::to_string(w)?);
    } else {
        println!("{}  {:9}  {}", w.id, w.status, w.title);
    }
    Ok(())
}

pub fn run(args: Args) -> Result<()> {
    let (root, _) = WorkspaceMeta::containing(&Paths::from_env()?, &env::current_dir()?)
        .context("run inside an aw workspace")?;
    let json = args.json;
    let Action::Run {
        title,
        interactive,
        parent_session,
        parent_agent,
        command,
    } = args.command
    else {
        refresh()?;
        let jobs = list(&root)?;
        let find = |id: &str| {
            jobs.iter()
                .find(|w| w.id == id)
                .context("worker not found in this workspace")
        };
        match args.command {
            Action::List => {
                if json {
                    println!("{}", serde_json::to_string(&jobs)?);
                } else {
                    for w in jobs {
                        show(false, &w)?;
                    }
                }
            }
            Action::Peek { id, lines } => {
                let w = find(&id)?;
                let text = w.peek()?;
                let lines = text
                    .lines()
                    .rev()
                    .take(lines)
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                    .collect::<Vec<_>>()
                    .join("\n");
                if json {
                    println!("{}", serde_json::json!({"worker":w,"output":lines}));
                } else {
                    println!("{lines}");
                }
            }
            Action::Attach { id, anchor } => {
                let w = find(&id)?;
                let anchor = anchor
                    .or_else(rex::current_pane)
                    .context("specify --anchor BLOCK inside the workspace")?;
                w.attach(&anchor, &anchor)?;
                show(json, w)?;
            }
            Action::Detach { id } => {
                let w = find(&id)?;
                w.detach()?;
                show(json, w)?;
            }
            Action::Wait { id } => {
                find(&id)?;
                loop {
                    let mut w = read(&id)?;
                    if let Some(code) = w.code {
                        show(json, &w)?;
                        std::process::exit(code);
                    }
                    if !w.block.is_empty() {
                        w.poll_terminal()?;
                    } else if now_epoch().saturating_sub(w.started) > 10 {
                        refresh()?;
                    }
                    std::thread::sleep(Duration::from_millis(if w.block.is_empty() {
                        100
                    } else {
                        500
                    }));
                }
            }
            Action::Stop { id } => {
                let w = find(&id)?;
                w.stop()?;
                let mut current = read(&id)?;
                for _ in 0..40 {
                    if current.code.is_some() {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(50));
                    current = read(&id)?;
                }
                ensure!(
                    current.code.is_some(),
                    "stop requested, still waiting for worker exit"
                );
                show(json, &current)?;
            }
            Action::Dismiss { id } => {
                let w = find(&id)?;
                w.dismiss()?;
                show(json, w)?;
            }
            Action::Run { .. } => unreachable!(),
        }
        return Ok(());
    };
    let job = process::launch(
        root,
        title,
        interactive,
        parent_agent.zip(parent_session),
        command,
    )?;
    if json {
        show(true, &job)?;
    } else {
        println!("{}", job.id);
    }
    Ok(())
}
