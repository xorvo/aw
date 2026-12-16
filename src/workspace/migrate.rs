//! Copy live tmux workspaces into Rex. The journal is also a recovery
//! snapshot. Never seed destination hook files: those are our independent
//! evidence that the agent actually reopened the requested conversation.
use super::resurrect::{build_snapshot_records, Launcher, KNOWN_AGENTS};
use crate::{
    config::Config,
    dash::{
        self,
        state::{self, PaneState, Status},
        tmux,
    },
    manifest::{self, SessionManifest, SessionRecord},
    mux,
    paths::Paths,
    rex,
};
use anyhow::{bail, ensure, Context, Result};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs::{self, File},
    path::Path,
    time::{Duration, Instant},
};

type Sessions = BTreeMap<String, SessionRecord>;

#[derive(Serialize, Deserialize)]
struct Destination {
    session: String,
    window: String,
    block: String,
}

#[derive(Serialize, Deserialize)]
struct Journal {
    source: Sessions,
    rex_pid: u32,
    // tmux pane IDs are unique within the snapshotted server.
    targets: BTreeMap<String, Destination>,
    complete: bool,
}

fn read<T: DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    match fs::read(path) {
        Ok(raw) => {
            Ok(Some(serde_json::from_slice(&raw).with_context(|| {
                format!("invalid data in {}", path.display())
            })?))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
    }
}

fn save(path: &Path, journal: &Journal) -> Result<()> {
    let mut tmp = tempfile::NamedTempFile::new_in(dash::state_root()?)?;
    serde_json::to_writer_pretty(&mut tmp, journal)?;
    tmp.as_file().sync_all()?;
    tmp.persist(path)?;
    Ok(())
}

// Unlike dashboard discovery, an incomplete or ambiguous inventory is fatal.
// No writes, pruning, or guesses based on the latest conversation in a cwd.
fn inventory(paths: &Paths, config: &Config) -> Result<Sessions> {
    let root = dash::cache_root()?;
    let pid = tmux::server_pid().context("cannot reach tmux. Leave the source server running")?;
    let tmux::PaneListing::Live(panes) = tmux::list_panes_with_metadata() else {
        bail!("cannot list tmux panes")
    };
    let ids = tmux::list_pane_ids();
    ensure!(
        !ids.is_empty()
            && ids.iter().eq(panes.iter().map(|p| &p.pane_id))
            && tmux::server_pid() == Some(pid),
        "incomplete or changing tmux inventory"
    );
    let old: SessionManifest = read(&root.join("sessions.json"))?.unwrap_or_default();
    let prior = manifest::agent_hints(&old, Some(pid));
    let mut hints = HashMap::new();
    let mut seen = HashSet::new();
    let mut errors = vec![];
    for p in panes
        .iter()
        .filter(|p| !p.aw_sidebar && p.session.starts_with("aw-"))
    {
        let id = &p.pane_id;
        let name = &p.session[3..];
        let label = format!("{} {id}", p.session);
        ensure!(
            id.strip_prefix('%')
                .and_then(|s| s.parse::<u64>().ok())
                .is_some()
                && p.window_id
                    .strip_prefix('@')
                    .and_then(|s| s.parse::<u64>().ok())
                    .is_some(),
            "{label}: invalid tmux pane metadata"
        );
        ensure!(
            !matches!(name, "" | "." | "..")
                && !name.contains('/')
                && paths.workspace_dir(name).is_dir(),
            "{label}: missing or invalid workspace"
        );
        ensure!(
            Path::new(&p.path).is_absolute() && Path::new(&p.path).is_dir(),
            "{label}: unavailable directory {}",
            p.path
        );
        let hook = read::<PaneState>(&root.join(format!("panes/{id}.json")))?
            .filter(|h| h.server_pid == Some(pid));
        let mut agent = p.aw_agent.clone();
        let mut sid = p.aw_session_id.clone();
        if let Some(h) = hook {
            ensure!(
                h.agent_pid.is_none_or(state::pid_is_alive) || crate::hook::is_shell(&p.command),
                "{label}: stale agent process. Refresh the agent hooks first"
            );
            ensure!(
                h.pane_id == *id && (h.session.is_empty() || h.session == p.session),
                "{label}: inconsistent tmux hook owner"
            );
            if h.status != Status::Idle {
                errors.push(format!("{label}: {} is busy or waiting for input", h.agent));
            }
            ensure!(
                (agent.is_empty() || agent == h.agent) && (sid.is_empty() || sid == h.session_id),
                "{label}: conflicting hook and tmux conversation IDs"
            );
            agent = h.agent;
            sid = h.session_id;
        } else if agent.is_empty() && sid.is_empty() {
            if let Some(pair) = prior.get(id) {
                (agent, sid) = pair.clone();
            }
        }
        if KNOWN_AGENTS.contains(&p.command.as_str()) {
            ensure!(
                agent.is_empty() || agent == p.command,
                "{label}: agent changed since its last hook"
            );
            agent = p.command.clone();
        }
        if agent.is_empty() {
            if !sid.is_empty() || !(crate::hook::is_shell(&p.command) || p.command == "aw") {
                errors.push(format!(
                    "{label}: untracked program {:?}. Return it to a shell or enable its hooks",
                    p.command
                ));
            }
        } else if sid.trim().is_empty() {
            errors.push(format!(
                "{label}: missing {agent} conversation ID. Refresh the agent hooks first"
            ));
        } else if config.exact_resume(&agent, &sid).is_none() {
            errors.push(format!(
                "{label}: {agent} needs a valid ID and a resume command containing {{session_id}}"
            ));
        } else if agent == "pi" && !Path::new(&sid).is_file() {
            errors.push(format!("{label}: Pi session file unavailable"));
        } else if !seen.insert((agent.clone(), sid.clone())) {
            errors.push(format!("{label}: duplicate {agent} conversation"));
        }
        ensure!(
            hints.insert(id.clone(), (agent, sid)).is_none(),
            "{label}: linked tmux pane"
        );
    }
    ensure!(
        errors.is_empty(),
        "tmux migration blocked:\n{}",
        errors.join("\n")
    );
    // Keep the inventory stable across retries. Real timestamps come from
    // the resumed agents' hooks, never a synthetic launch event.
    Ok(build_snapshot_records(&panes, &hints, Some(pid), 0))
}

// Check *all* labels before the first launch. A retry may reuse only the
// exact blocks we recorded. An unrecorded creation (e.g. a lost CLI reply)
// must be inspected by the user, never guessed at or launched twice.
fn check_rex(j: &Journal) -> Result<Vec<tmux::PaneInfo>> {
    let sessions = rex::running_sessions().context("open Rex before migrating")?;
    ensure!(
        rex::server_pid() == Some(j.rex_pid),
        "Rex server changed during migration"
    );
    let dest: SessionManifest = read(&manifest::manifest_path()?)?.unwrap_or_default();
    let expected: HashSet<_> = j
        .source
        .values()
        .flat_map(|rec| rec.panes.values())
        .filter(|p| !p.agent.is_empty())
        .map(|p| (&p.agent, &p.session_id))
        .collect();
    for (label, rec) in &dest.sessions {
        if !j.source.contains_key(label) {
            ensure!(
                !rec.panes
                    .values()
                    .chain(rec.pending_codex.values())
                    .any(|p| expected.contains(&(&p.agent, &p.session_id))),
                "{label} already tracks a source conversation in Rex"
            );
        }
    }
    let sessions: Vec<_> = sessions
        .into_iter()
        .filter(|s| j.source.contains_key(&s.label))
        .collect();
    let live = rex::pane_listing(&sessions, true)?;
    for (label, rec) in &j.source {
        let matches: Vec<_> = sessions.iter().filter(|s| s.label == *label).collect();
        let targets: Vec<_> = rec
            .panes
            .keys()
            .filter_map(|id| j.targets.get(id))
            .collect();
        if targets.is_empty() {
            ensure!(matches.is_empty() && !dest.sessions.contains_key(label),
                "{label} already exists in Rex or its recovery manifest. Resolve the conflict first");
            continue;
        }
        ensure!(
            matches.len() == 1 && targets.iter().all(|t| t.session == matches[0].session_id),
            "{label}: Rex session changed. Inspect the migration journal"
        );
        let blocks: Vec<_> = live
            .iter()
            .filter(|p| p.session == *label && !p.aw_sidebar)
            .collect();
        ensure!(
            blocks.len() == targets.len()
                && targets.iter().all(|t| blocks
                    .iter()
                    .any(|p| p.pane_id == t.block && p.window_id == t.window)),
            "{label}: unexpected or missing Rex blocks. Inspect the migration journal"
        );
    }
    Ok(live)
}

fn launch(
    j: &mut Journal,
    path: &Path,
    paths: &Paths,
    config: &Config,
    launcher: &mut Launcher,
) -> Result<()> {
    for (label, rec) in &j.source {
        let mut session = String::new();
        let mut last = HashMap::new();
        let mut panes: Vec<_> = rec.panes.iter().collect();
        panes.sort_by_key(|(id, p)| {
            (
                p.window_id[1..].parse::<u64>().ok(),
                id[1..].parse::<u64>().ok(),
            )
        });
        for (id, pane) in panes {
            if let Some(t) = j.targets.get(id) {
                session.clone_from(&t.session);
                last.insert(&pane.window_id, t.block.clone());
                continue;
            }
            let resume = config.exact_resume(&pane.agent, &pane.session_id);
            if resume.is_some() {
                launcher.wait_turn();
            }
            ensure!(
                inventory(paths, config)? == j.source && rex::server_pid() == Some(j.rex_pid),
                "source inventory or Rex server changed before launching {label} {id}"
            );
            let split = last.get(&pane.window_id).map_or("", String::as_str);
            let (block, window) =
                rex::restore(label, &mut session, split, &pane.cwd, resume.as_deref())
                    .with_context(|| {
                        format!("creating {label} {id}. Inspect Rex before retrying aw migrate")
                    })?;
            ensure!(
                !j.targets.values().any(|t| t.block == block),
                "Rex returned a duplicate block"
            );
            last.insert(&pane.window_id, block.clone());
            j.targets.insert(
                id.clone(),
                Destination {
                    session: session.clone(),
                    window,
                    block,
                },
            );
            save(path, j)?;
            if resume.is_some() {
                launcher.launched(label, &pane.agent, "exact conversation ID");
            }
        }
    }
    Ok(())
}

fn verify(j: &Journal, timeout: Duration) -> Result<()> {
    let start = Instant::now();
    loop {
        let mut pending = vec![];
        for (label, rec) in &j.source {
            for (id, p) in &rec.panes {
                if p.agent.is_empty() {
                    continue;
                }
                let block = &j.targets[id].block;
                let state = read::<PaneState>(&state::pane_state_path(block)?)?;
                if let Some(s) =
                    state.filter(|s| !s.session_id.is_empty() && !s.last_event.is_empty())
                {
                    ensure!(s.server_pid == Some(j.rex_pid) && s.pane_id == *block
                        && s.session == *label && s.agent == p.agent && s.session_id == p.session_id,
                        "{label} {block}: Rex hook reported a different agent, conversation or owner");
                } else {
                    pending.push(format!("{label} {block} ({})", p.agent));
                }
            }
        }
        if pending.is_empty() {
            break;
        }
        ensure!(start.elapsed() < timeout,
            "waiting for exact Rex hook confirmation from {}. Check these blocks and run aw migrate again. tmux remains intact", pending.join(", "));
        std::thread::sleep(Duration::from_millis(250));
    }
    let live = check_rex(j)?;
    for rec in j.source.values() {
        for (id, p) in &rec.panes {
            let block = &j.targets[id].block;
            ensure!(
                p.agent.is_empty()
                    || live.iter().any(|b| b.pane_id == *block
                        && !b.command.is_empty()
                        && !crate::hook::is_shell(&b.command)
                        && (b.aw_agent.is_empty() || b.aw_agent == p.agent)),
                "{block}: cannot confirm {} is still running",
                p.agent
            );
        }
    }
    Ok(())
}

// A hook may have written its state while its manifest update is still
// in flight. Persist the entire verified set together, including shells.
fn commit_manifest(j: &Journal, paths: &Paths) -> Result<()> {
    let _guard = manifest::lock()?;
    let mut dest: SessionManifest = read(&manifest::manifest_path()?)?.unwrap_or_default();
    for (label, rec) in &j.source {
        let mut restored = rec.clone();
        restored.cwd = paths.workspace_dir(&rec.workspace).display().to_string();
        restored.server_pid = Some(j.rex_pid);
        restored.last_activity = state::now_epoch();
        restored.panes.clear();
        for (id, p) in &rec.panes {
            let target = &j.targets[id];
            let mut pane = p.clone();
            pane.window_id.clone_from(&target.window);
            pane.last_activity = restored.last_activity;
            restored.panes.insert(target.block.clone(), pane);
        }
        if let Some(prev) = dest.sessions.get(label) {
            ensure!(
                prev.server_pid == Some(j.rex_pid)
                    && prev.pending_codex.is_empty()
                    && prev
                        .panes
                        .iter()
                        .all(|(id, p)| restored.panes.get(id).is_some_and(|new| new.agent
                            == p.agent
                            && new.session_id == p.session_id)),
                "{label}: refusing to replace conflicting Rex recovery data"
            );
        }
        dest.sessions.insert(label.clone(), restored);
    }
    dest.save()
}

fn copy_marker(dir: &str, from: &str, to: &str) -> Result<()> {
    if dash::cache_root()?.join(dir).join(from).is_file() {
        let dest = dash::state_root()?.join(dir);
        fs::create_dir_all(&dest)?;
        let _file = File::options()
            .create(true)
            .append(true)
            .open(dest.join(to))?;
    }
    Ok(())
}

pub fn run(dry_run: bool, per_minute: Option<u32>, timeout: u64) -> Result<()> {
    let paths = Paths::from_env()?;
    let config = Config::for_migration(&paths.config_file)?;
    let root = dash::state_root()?;
    let path = root.join("migration.json");
    let _lock = if dry_run {
        None
    } else {
        fs::create_dir_all(&root)?;
        let f = File::options()
            .create(true)
            .append(true)
            .open(root.join("migration.lock"))?;
        f.try_lock()
            .context("another aw migrate is already running")?;
        Some(f)
    };
    let source = inventory(&paths, &config)?;
    if source.is_empty() {
        println!("No live aw tmux sessions. Backend unchanged.");
        return Ok(());
    }
    let mut journal = match read::<Journal>(&path)? {
        Some(j) => {
            ensure!(
                j.source == source,
                "tmux inventory changed. Review {} before continuing",
                path.display()
            );
            if j.complete {
                println!("Already migrated. No sessions or preferences changed.");
                return Ok(());
            }
            j
        }
        None => {
            rex::running_sessions().context("open Rex before migrating")?;
            Journal {
                source,
                rex_pid: rex::server_pid().context("cannot identify the Rex server")?,
                targets: BTreeMap::new(),
                complete: false,
            }
        }
    };
    check_rex(&journal)?;
    let mut launches = 0;
    for (label, rec) in &journal.source {
        for (id, p) in &rec.panes {
            let action = if journal.targets.contains_key(id) {
                "verify"
            } else if p.agent.is_empty() {
                "shell"
            } else {
                launches += 1;
                "resume"
            };
            let detail = if dry_run && !p.session_id.is_empty() {
                format!(" ({})", p.session_id)
            } else {
                String::new()
            };
            println!(
                "{label} {} {id}  {action} {}{detail}  {}",
                p.window_id, p.agent, p.cwd
            );
        }
    }
    println!(
        "{} workspace(s), {launches} new agent launch(es). tmux stays open.",
        journal.source.len()
    );
    if dry_run {
        return Ok(());
    }
    save(&path, &journal)?;
    println!("Recovery snapshot saved to {}", path.display());
    println!("Keep both copies idle until all conversations are verified.");
    let mut launcher = Launcher::new(
        per_minute.unwrap_or_else(|| config.resurrect_per_minute()),
        launches,
    );
    launch(&mut journal, &path, &paths, &config, &mut launcher)?;
    verify(&journal, Duration::from_secs(timeout))?;
    ensure!(
        inventory(&paths, &config)? == journal.source,
        "tmux changed. Review the recovery snapshot before switching"
    );
    commit_manifest(&journal, &paths)?;
    for rec in journal.source.values() {
        copy_marker("pinned", &rec.workspace, &rec.workspace)?;
        for id in rec.panes.keys() {
            copy_marker("parked", id, &journal.targets[id].block)?;
        }
    }
    mux::save_preference("rex")?;
    journal.complete = true;
    save(&path, &journal)?;
    println!("Verified all conversations. Default backend is Rex. Leave the old agents idle.");
    println!(
        "Run aw install all and reload Rex and Hammerspoon. Use aw backend tmux to switch back."
    );
    if std::env::var("AW_BACKEND").is_ok_and(|s| !s.is_empty()) {
        println!("Unset AW_BACKEND to use the saved preference.");
    }
    rex::layout::auto();
    Ok(())
}
