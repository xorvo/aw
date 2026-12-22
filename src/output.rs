//! Workspace-local deliverable index. No conversation text or file contents
//! are kept. Session identity is independent of a particular Rex window.
mod agent;
mod target;
use crate::{
    dash::state::{now_epoch, pane_state_path, PaneState},
    paths::Paths,
};
pub(crate) use agent::hook;
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
use target::Destination;

#[derive(Debug, clap::Args)]
pub struct Args {
    /// Workspace root (defaults to the enclosing aw workspace)
    #[arg(long, global = true)]
    root: Option<PathBuf>,
    /// Agent conversation ID (normally supplied by a hook)
    #[arg(long, global = true)]
    session: Option<String>,
    #[arg(long, global = true)]
    agent: Option<String>,
    /// Rex block for agents whose shell does not inherit REX_BLOCK
    #[arg(long, global = true)]
    pane: Option<String>,
    #[command(subcommand)]
    command: Action,
}

#[derive(Debug, clap::Subcommand)]
enum Action {
    /// Publish a URL, existing file/folder or local Git branch
    Add {
        #[arg(value_hint = clap::ValueHint::AnyPath)]
        target: String,
        #[arg(long)]
        title: Option<String>,
        /// Explicit label such as pr, notion, jira, branch, repo, report or video
        #[arg(long)]
        kind: Option<String>,
        /// Git checkout for a branch name
        #[arg(long)]
        repo: Option<PathBuf>,
        /// Skip the notification
        #[arg(long)]
        quiet: bool,
    },
    /// Show the current conversation's outputs
    List {
        /// Include every session in this workspace
        #[arg(long, alias = "workspace")]
        all: bool,
        #[arg(long)]
        json: bool,
    },
    /// Open a published item. Branches open a read-only report.
    Open {
        id: String,
        #[arg(long)]
        dry_run: bool,
    },
    /// Remove the reference only, never the target
    Remove { id: String },
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct Item {
    pub id: String,
    pub title: String,
    pub kind: String,
    pub target: String,
    pub repo: Option<PathBuf>,
    pub session: String,
    pub agent: String,
    pub pane: String,
    pub at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker: Option<String>,
    #[serde(default)]
    revision: String,
}

#[derive(Clone)]
pub(crate) struct Store {
    pub root: PathBuf,
    dir: PathBuf,
}
fn digest(s: &str) -> String {
    format!("{:x}", Sha256::digest(s.as_bytes()))[..16].to_owned()
}

impl Store {
    pub fn workspace(name: &str) -> Result<Self> {
        let paths = Paths::from_env()?;
        ensure!(
            Path::new(name).file_name() == Some(name.as_ref()),
            "invalid workspace name"
        );
        Self::find(&paths.workspace_dir(name))
    }
    fn find(path: &Path) -> Result<Self> {
        let paths = Paths::from_env()?;
        let (root, _) = crate::workspace::meta::WorkspaceMeta::containing(&paths, path)
            .context("outside a managed aw workspace")?;
        let dir = paths
            .install_dir
            .join("outputs")
            .join(digest(&root.to_string_lossy()));
        Ok(Self { root, dir })
    }
    pub fn read(&self) -> Result<Vec<Item>> {
        match fs::read(self.dir.join("index.json")) {
            Ok(data) => Ok(serde_json::from_slice(&data).context("invalid output index")?),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(vec![]),
            Err(e) => Err(e.into()),
        }
    }
    fn write<T>(&self, f: impl FnOnce(&mut Vec<Item>) -> Result<T>) -> Result<T> {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&self.dir)?;
        let lock = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.dir.join("lock"))?;
        lock.lock()?;
        let mut items = self.read()?;
        let value = f(&mut items)?;
        let mut tmp = tempfile::NamedTempFile::new_in(&self.dir)?;
        serde_json::to_writer(&mut tmp, &items)?;
        tmp.flush()?;
        tmp.persist(self.dir.join("index.json"))?;
        Ok(value)
    }
    fn publish(&self, mut item: Item) -> Result<(Item, bool)> {
        if let Some(w) = crate::worker::current()? {
            ensure!(self.root == w.root, "worker belongs to a different workspace");
            item.worker = Some(w.id);
            item.pane = w.parent_pane;
            if !w.parent_session.is_empty() {
                item.agent = w.parent_agent;
                item.session = w.parent_session;
            }
        }
        ensure!(
            [&item.agent, &item.session, &item.pane, &item.target]
                .iter()
                .all(|s| !s.chars().any(char::is_control))
                && item.agent.len() <= 80
                && item.session.len() <= 256
                && item.pane.len() <= 128,
            "invalid output metadata"
        );
        item.id = digest(&serde_json::to_string(&(
            &item.agent,
            &item.session,
            &item.target,
            &item.repo,
        ))?);
        let changed = self.write(|items| {
            if item.pane.is_empty() {
                if let Some(old) = items.iter().find(|x| {
                    x.agent == item.agent && x.session == item.session && !x.pane.is_empty()
                }) {
                    item.pane = old.pane.clone();
                }
            }
            if let Some(old) = items.iter().find(|x| x.id == item.id) {
                if old.title == item.title
                    && old.kind == item.kind
                    && old.pane == item.pane
                    && old.worker == item.worker
                    && old.revision == item.revision
                {
                    return Ok(false);
                }
            }
            items.retain(|x| x.id != item.id);
            items.insert(0, item.clone());
            Ok(true)
        })?;
        Ok((item, changed))
    }
    pub fn open(&self, item: &Item, dry_run: bool) -> Result<()> {
        let destination = target::destination(self, item)?;
        if dry_run {
            println!("{}", serde_json::to_string(&destination)?);
            return Ok(());
        }
        destination.open()
    }
    fn notify(&self, item: &Item, inbox_only: bool) {
        if item.worker.is_some() || env::var("AW_OUTPUT_NOTIFY").as_deref() == Ok("0")
            || env::var("AW_DASH_NOTIFY").as_deref() == Ok("0")
        {
            return;
        }
        let Some(bin) = crate::paths::which("cheers").or_else(|| {
            dirs::home_dir()
                .map(|h| h.join(".local/bin/cheers"))
                .filter(|p| p.is_file())
        }) else {
            return;
        };
        let Ok(dest) = target::destination(self, item) else {
            return;
        };
        let mut cmd = Command::new(bin);
        let ws = self.root.file_name().unwrap_or_default().to_string_lossy();
        let group = digest(&self.root.to_string_lossy());
        let session = digest(&format!("{}:{}", item.agent, item.session));
        cmd.arg("send")
            .arg(format!("--title={ws} · {}", item.agent))
            .arg(format!("--subtitle={}", item.kind))
            .arg(format!("--message={}", item.title))
            .arg(format!("--id=aw-{group}-{session}"))
            .arg("--sound=none");
        // Support the Homebrew release as well as preview builds.
        let help = Command::new(cmd.get_program())
            .args(["send", "--help"])
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default();
        if inbox_only {
            if !help.contains("--inbox-only") {
                return;
            }
            cmd.arg("--inbox-only");
        }
        if help.contains("--keep-history") {
            cmd.args(["--source=aw", "--keep-history"]);
        }
        let modern = help.contains("--thread");
        if modern {
            cmd.arg(format!("--thread=aw-{group}"));
        }
        match dest {
            Destination::Web(url) => {
                cmd.arg(format!("--open={url}"));
            }
            Destination::Open(path) => {
                if let Ok(url) = url::Url::from_file_path(&path) {
                    cmd.arg(format!("--open={url}"));
                }
                if modern && target::thumbnail(&path) {
                    cmd.arg("--preview").arg(path);
                }
            }
            Destination::Reveal(path) => {
                if modern {
                    cmd.arg("--reveal").arg(path);
                } else if let Some(dir) = path
                    .parent()
                    .and_then(|p| url::Url::from_directory_path(p).ok())
                {
                    cmd.arg(format!("--open={dir}"));
                }
            }
        }
        let _ = cmd
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }
}

pub fn pane_session(pane: &str) -> Option<(String, String)> {
    let state = PaneState::read(&pane_state_path(pane).ok()?).ok()?;
    if state.session_id.is_empty() {
        None
    } else {
        Some((state.agent, state.session_id))
    }
}
pub fn identity_for(pane: &str, items: &[Item]) -> Option<(String, String)> {
    if pane.is_empty() {
        return None;
    }
    pane_session(pane).or_else(|| {
        items
            .iter()
            .find(|i| i.pane == pane)
            .map(|i| (i.agent.clone(), i.session.clone()))
    })
}
pub fn belongs(item: &Item, pane: &str, identity: Option<&(String, String)>) -> bool {
    match identity {
        Some((agent, id)) => item.session == *id && (agent.is_empty() || item.agent == *agent),
        None => !pane.is_empty() && item.pane == pane,
    }
}

pub fn run(args: Args) -> Result<()> {
    let cwd = env::current_dir()?;
    let implicit_pane = args.pane.is_none();
    let mut pane = args
        .pane
        .or_else(crate::rex::current_pane)
        .unwrap_or_default();
    let store = if let Some(root) = args.root {
        Store::find(&root)?
    } else {
        Store::find(&cwd)
            .or_else(|_| {
                let (name, _) = crate::rex::location(&pane)?;
                Store::workspace(name.strip_prefix("aw-").context("not an aw session")?)
            })
            .context("run inside an aw workspace or pass --root")?
    };
    if implicit_pane && !pane.is_empty() {
        if let Some(state) = pane_state_path(&pane).ok().and_then(|p| PaneState::read(&p).ok()) {
            let expected = args.session.clone().or_else(||env::var("CODEX_THREAD_ID").ok());
            if (!state.workspace.is_empty() && store.root.file_name() != Some(state.workspace.as_ref()))
                || expected.is_some_and(|id| id != state.session_id)
            {
                pane.clear();
            }
        }
    }
    let mut identity = pane_session(&pane);
    if let Some(id) = args.session {
        identity = Some((args.agent.clone().unwrap_or_default(), id));
    } else if let Ok(id) = env::var("CODEX_THREAD_ID") {
        identity = Some(("codex".into(), id));
    }
    match args.command {
        Action::Add {
            target,
            kind,
            title,
            repo,
            quiet,
        } => {
            let (agent, session) = identity.unwrap_or_else(|| ("manual".into(), pane.clone()));
            let agent = args.agent.unwrap_or(agent);
            let mut item = target::resolve(&cwd, &target, kind, title, repo)?;
            item.agent = if agent.is_empty() {
                "agent".into()
            } else {
                agent
            };
            item.session = if session.is_empty() {
                "manual".into()
            } else {
                session
            };
            item.pane = pane;
            let (item, changed) = store.publish(item)?;
            println!("{}  {}  {}", item.id, item.kind, item.title);
            if changed && !quiet {
                store.notify(&item, false);
            }
        }
        Action::List { all, json } => {
            let entries = store.read()?;
            let identity = identity.or_else(|| identity_for(&pane, &entries));
            let items: Vec<_> = entries
                .into_iter()
                .filter(|x| {
                    all || belongs(x, &pane, identity.as_ref())
                        || (identity.is_none() && pane.is_empty() && x.session == "manual")
                })
                .collect();
            if json {
                println!("{}", serde_json::to_string_pretty(&items)?);
            } else {
                for item in items {
                    println!(
                        "{}  {}  {}  {}  {}",
                        item.id, item.agent, item.kind, item.title, item.target
                    );
                }
            }
        }
        Action::Open { id, dry_run } => {
            let items = store.read()?;
            let item = items
                .iter()
                .find(|x| x.id == id)
                .context("unknown output")?;
            store.open(item, dry_run)?;
        }
        Action::Remove { id } => store.write(|items| {
            let i = items
                .iter()
                .position(|x| x.id == id)
                .context("unknown output")?;
            items.remove(i);
            Ok(())
        })?,
    }
    Ok(())
}
