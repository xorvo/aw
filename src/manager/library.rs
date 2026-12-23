//! A conversation is keyed by workspace, provider and provider ID. Tabs and
//! process IDs are only hints. Never prune history when Rex prunes panes.
use super::*;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::Write,
    os::unix::fs::DirBuilderExt,
};

#[derive(Default, Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub(crate) struct Entry {
    pub id: String,
    pub agent: String,
    pub session: String,
    pub cwd: PathBuf,
    pub pane: String,
    pub pid: u32,
    pub updated: u64,
    pub state: String,
    pub title: String,
    pub manual: bool,
    pub native_title: bool,
    pub summary: String,
    pub topics: Vec<String>,
    pub pinned: bool,
    pub snoozed: u64,
    pub archived: bool,
    pub worker: String,
    #[serde(skip)]
    pub live: String,
    #[serde(skip)]
    pub outputs: Vec<String>,
}

impl Entry {
    pub fn text(&self) -> String {
        format!(
            "{} {} {} {} {} {} {}",
            self.title,
            self.agent,
            self.summary,
            self.topics.join(" "),
            self.outputs.join(" "),
            self.id,
            self.session
        )
    }
    pub fn label(&self) -> String {
        format!(
            "{}  {}{} · {} · {} · {}",
            self.id,
            if self.pinned { "★ " } else { "" },
            self.title,
            self.agent,
            self.live,
            age(self.updated)
        )
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Book {
    pub entries: BTreeMap<String, Entry>,
    pub seen: u64,
    // v2.5.0 mixed search results with real answers without provenance.
    // Preserve those records on disk, but never display or send them as model turns.
    #[serde(rename = "chat", skip_serializing_if = "Vec::is_empty")]
    legacy_chat: Vec<(String, String)>,
    pub agent_chat: Vec<(String, String)>,
    pub events: Vec<(u64, String, String)>,
    pub manager_tab: String,
    pub notes: Vec<String>,
}

pub(super) fn digest(text: &str) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(text.as_bytes()))[..16].into()
}
pub(super) fn enabled() -> bool {
    std::env::var("AW_HISTORY").as_deref() != Ok("0")
}
pub(super) fn dir(root: &Path) -> Result<PathBuf> {
    Ok(Paths::from_env()?
        .install_dir
        .join("library")
        .join(digest(&root.to_string_lossy())))
}
pub(super) fn lock(root: &Path, name: &str) -> Result<File> {
    let d = dir(root)?;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&d)?;
    ensure!(!d.is_symlink(), "linked history directory");
    Ok(File::options()
        .create(true)
        .append(true)
        .open(d.join(name))?)
}
pub(super) fn read(root: &Path) -> Result<Book> {
    let path = dir(root)?.join("sessions.json");
    ensure!(!path.is_symlink(), "linked library");
    match fs::read(&path) {
        Ok(data) => Ok(serde_json::from_slice(&data).context("invalid AW session library")?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Book::default()),
        Err(e) => Err(e.into()),
    }
}
pub(super) fn edit<T>(root: &Path, f: impl FnOnce(&mut Book) -> Result<T>) -> Result<T> {
    ensure!(enabled(), "AW history disabled");
    let guard = lock(root, "write.lock")?;
    guard.lock()?;
    let mut book = read(root)?;
    let result = f(&mut book)?;
    let d = dir(root)?;
    let bytes = serde_json::to_vec(&book)?;
    let path = d.join("sessions.json");
    if fs::read(&path).ok().as_ref() != Some(&bytes) {
        let mut tmp = tempfile::NamedTempFile::new_in(&d)?;
        tmp.write_all(&bytes)?;
        tmp.persist(path)?;
    }
    Ok(result)
}

pub(crate) fn clip(s: &str, n: usize) -> String {
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .filter(|c| !c.is_control() && !matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
        .take(n)
        .collect()
}
fn excerpt(s: &str, n: usize) -> String {
    let text = clip(s, n);
    let lower = text.to_ascii_lowercase();
    if [
        "password",
        "bearer ",
        "api_key",
        "api key",
        "token=",
        "secret=",
        "sk-",
        "ghp_",
        "private key",
        "access_token",
    ]
    .iter()
    .any(|k| lower.contains(k))
    {
        return String::new();
    }
    text
}
pub(super) fn valid(agent: &str, sid: &str) -> bool {
    matches!(
        agent,
        "codex" | "claude" | "antigravity" | "kimi" | "opencode" | "pi"
    ) && !sid.is_empty()
        && !sid.starts_with('-')
        && sid.len() <= 4096
        && !sid.chars().any(char::is_control)
        && (if agent == "pi" {
            Path::new(sid).is_absolute()
        } else {
            sid.len() <= 180
                && sid
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"_-.:".contains(&c))
        })
}
fn title(text: &str) -> String {
    let mut words = text.split_whitespace().peekable();
    while words.peek().is_some_and(|s| {
        matches!(
            s.to_lowercase().as_str(),
            "can" | "could" | "please" | "you" | "i" | "want" | "to" | "help" | "me" | "let's"
        )
    }) {
        words.next();
    }
    clip(&words.take(9).collect::<Vec<_>>().join(" "), 64)
}
impl Book {
    pub fn row(&mut self, root: &Path, agent: &str, sid: &str) -> &mut Entry {
        let id = digest(&format!("{}\0{agent}\0{sid}", root.display()))[..10].to_string();
        self.entries.entry(id.clone()).or_insert_with(|| Entry {
            id,
            session: sid.to_string(),
            agent: agent.into(),
            cwd: root.into(),
            title: format!("{agent} · {}", clip(sid, 8)),
            ..Default::default()
        })
    }
    pub fn event(&mut self, id: &str, text: String) {
        self.events.push((now(), id.into(), text));
        self.events.drain(..self.events.len().saturating_sub(512));
    }
    pub fn resolve(&self, key: &str) -> Result<&Entry> {
        ensure!(key.len() >= 4, "use at least four characters of an ID");
        let mut rows = self
            .entries
            .values()
            .filter(|e| e.id.starts_with(key) || e.session == key);
        let row = rows.next().context("unknown conversation")?;
        ensure!(rows.next().is_none(), "ambiguous conversation ID");
        Ok(row)
    }
}

pub(crate) fn record(
    agent: &str,
    event: &str,
    v: &serde_json::Value,
    prompt: Option<&str>,
    session: &str,
    pane: &str,
    workspace: &str,
) -> Result<()> {
    if !enabled()
        || !valid(agent, session)
        || event == "PreToolUse"
        || (event == "SessionStart" && v["source"] == "compact")
    {
        return Ok(());
    }
    let paths = Paths::from_env()?;
    let cwd = v["cwd"]
        .as_str()
        .filter(|s| !s.is_empty())
        .or_else(|| v["workspacePaths"][0].as_str())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            if workspace.is_empty() {
                std::env::current_dir().unwrap_or_default()
            } else {
                paths.workspace_dir(workspace)
            }
        });
    let Some((root, meta)) = WorkspaceMeta::containing(&paths, &cwd) else {
        return Ok(());
    };
    let text = excerpt(
        prompt.or_else(|| v["lastUserInput"].as_str()).unwrap_or(""),
        180,
    );
    let response = excerpt(
        v["last_assistant_message"]
            .as_str()
            .or_else(|| v["lastAssistantMessage"].as_str())
            .unwrap_or(""),
        260,
    );
    let state = match event {
        "Stop" | "agent_end" => "done",
        "Notification" => "waiting",
        "SessionStart" | "session_start" => "idle",
        _ => "working",
    };
    edit(&root, |book| {
        let row = book.row(&root, agent, session);
        let worker = std::env::var("AW_WORKER_ID").unwrap_or_default();
        if worker.is_empty() && meta.name == workspace && rex::valid_block(pane) {
            row.pane = pane.into();
        } else if !worker.is_empty() {
            row.pane.clear();
        }
        row.worker = worker;
        if !row.pane.is_empty() && row.pane == pane {
            if let Some(h) = hook(row) {
                row.pid = h.agent_pid.unwrap_or_default();
            }
        }
        row.cwd = cwd;
        row.archived = false;
        row.snoozed = 0;
        let mut changed = row.state != state;
        if !text.is_empty() && row.topics.last() != Some(&text) {
            let next = title(&text);
            if !row.manual
                && !row.native_title
                && (row.topics.is_empty()
                    || (row.title.split_whitespace().count() < 3
                        && next.split_whitespace().count() >= 5))
                && !next.is_empty()
            {
                row.title = next;
            }
            row.topics.push(text.clone());
            if row.topics.len() > 10 {
                row.topics.remove(1);
            }
            row.summary = text;
            changed = true;
        }
        if !response.is_empty() {
            row.summary = response;
        }
        row.state = state.into();
        row.updated = now();
        let id = row.id.clone();
        if changed {
            book.event(&id, state.into());
        }
        Ok(())
    })
}

// Backfill already running sessions without parsing private provider logs.
pub(super) fn import(root: &Path, outputs: &[crate::output::Item]) -> Result<()> {
    let manifest = crate::manifest::SessionManifest::load();
    let name = name(root)?;
    let session = manifest
        .sessions
        .get(&format!("aw-{name}"))
        .filter(|s| s.workspace == name);
    let old = read(root)?;
    let candidates: Vec<_> = session
        .into_iter()
        .flat_map(|s| s.panes.iter().chain(s.pending_codex.iter()))
        .filter(|(_, p)| {
            valid(&p.agent, &p.session_id)
                && !old
                    .entries
                    .values()
                    .any(|e| e.agent == p.agent && e.session == p.session_id)
        })
        .collect();
    let previous: Vec<_> = outputs
        .iter()
        .filter(|o| {
            valid(&o.agent, &o.session)
                && !old
                    .entries
                    .values()
                    .any(|e| e.agent == o.agent && e.session == o.session)
        })
        .collect();
    if candidates.is_empty() && previous.is_empty() {
        return Ok(());
    }
    edit(root, |book| {
        for (pane, p) in candidates {
            let r = book.row(root, &p.agent, &p.session_id);
            if r.updated != 0 {
                continue;
            }
            r.updated = p.last_activity;
            if rex::valid_block(pane) {
                r.pane = pane.clone();
            }
            if Path::new(&p.cwd).starts_with(root) {
                r.cwd = PathBuf::from(&p.cwd);
            }
            if let Some(h) = hook(r) {
                r.pid = h.agent_pid.unwrap_or_default();
                let text = excerpt(&h.last_prompt, 180);
                if !text.is_empty() {
                    r.title = title(&text);
                    r.summary = text;
                }
                r.state = match h.status {
                    Status::Working => "working",
                    Status::Waiting => "waiting",
                    Status::Idle => "idle",
                }
                .into();
            }
        }
        for o in previous {
            let r = book.row(root, &o.agent, &o.session);
            if r.updated != 0 {
                continue;
            }
            r.title = clip(&o.title, 80);
            r.updated = o.at;
            r.state = "recorded".into();
        }
        Ok(())
    })
}
pub(super) fn hook(e: &Entry) -> Option<PaneState> {
    if !rex::valid_block(&e.pane) {
        return None;
    }
    let h = PaneState::read(&pane_state_path(&e.pane).ok()?).ok()?;
    (h.pane_id == e.pane && h.session_id == e.session && h.agent == e.agent).then_some(h)
}

pub(crate) fn fallback_title(pane: &str, workspace: &str) -> Option<String> {
    if !enabled() {
        return None;
    }
    let (a, s) = crate::output::pane_session(pane)?;
    let root = Paths::from_env()
        .ok()?
        .workspace_dir(workspace)
        .canonicalize()
        .ok()?;
    let book = read(&root).ok()?;
    let row = book
        .entries
        .values()
        .find(|r| r.agent == a && r.session == s && r.pane == pane)?;
    (row.manual || !row.topics.is_empty()).then(|| row.title.clone())
}

// Capture the provider title when Rex applies it, before the pane can go
// away. Neither an old hook for a reused pane nor a generic label is enough.
pub(crate) fn remember_title(
    pane: &str,
    workspace: &str,
    agent: &str,
    pid: u32,
    title: &str,
) -> Result<()> {
    if !enabled()
        || !rex::valid_block(pane)
        || pid == 0
        || Path::new(workspace).file_name() != Some(workspace.as_ref())
    {
        return Ok(());
    }
    let Some((provider, sid)) = crate::output::pane_session(pane) else {
        return Ok(());
    };
    if provider != (if agent == "agy" { "antigravity" } else { agent }) {
        return Ok(());
    }
    let root = Paths::from_env()?.workspace_dir(workspace).canonicalize()?;
    if !dir(&root)?.join("sessions.json").exists() {
        return Ok(());
    }
    edit(&root, |book| {
        if let Some(e) = book.entries.values_mut().find(|e| {
            e.session == sid
                && e.agent == provider
                && e.pane == pane
                && (e.pid == 0 || e.pid == pid)
        }) {
            e.remember_title(title);
        }
        Ok(())
    })
}
impl Entry {
    fn remember_title(&mut self, title: &str) {
        let title = excerpt(title, 96);
        if !self.manual && !title.is_empty() {
            self.title = title;
            self.native_title = true;
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_titles_survive_closure_and_respect_manual_titles() {
        let mut e = Entry {
            title: "first prompt".into(),
            ..Default::default()
        };
        e.remember_title("Billing migration");
        let mut e: Entry = serde_json::from_slice(&serde_json::to_vec(&e).unwrap()).unwrap();
        assert!(e.native_title);
        e.remember_title("token=secret");
        assert_eq!(e.title, "Billing migration");
        e.manual = true;
        e.title = "My own title".into();
        e.remember_title("New provider title");
        assert_eq!(e.title, "My own title");
    }
}
