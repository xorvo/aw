//! Rex backend. Use the installed CLI for discovery and control, and always
//! pass full server-issued IDs. Labels are user editable and can be ambiguous.
pub mod layout;
pub(crate) mod organize;
use crate::dash::state::Status;
use crate::mux::PaneInfo;
use anyhow::{bail, ensure, Context, Result};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    path::{Path, PathBuf},
    process::Command,
};

const APP: &str = "/Applications/Rex.app/Contents/Helpers/Rex Server.rex/Contents/MacOS/rex";
const SIDEBAR: &str = "aw-sidebar";
const POPUP: &str = "aw-popup";

fn binary() -> PathBuf {
    crate::paths::which("rex")
        .or_else(|| Path::new(APP).is_file().then(|| APP.into()))
        .unwrap_or_else(|| "rex".into())
}

pub(crate) fn run(args: &[&str]) -> Result<String> {
    let out = Command::new(binary())
        .args(args)
        .output()
        .context("running rex (install Rex or add rex to PATH)")?;
    ensure!(
        out.status.success(),
        "rex {}: {}",
        args[0],
        String::from_utf8_lossy(&out.stderr).trim()
    );
    Ok(String::from_utf8(out.stdout)?)
}

// Older running Rex servers silently ignore the CLI's --env option. Pass
// these non-secret settings as separate argv entries to env instead. Rex
// supplies the new block ID itself, never inherit the caller's.
fn terminal(options: &[&str], workspace: Option<(&str, &str)>, command: &[&str]) -> Result<Value> {
    let mut args = options.to_vec();
    args.extend(["--json", "--shell=none", "--"]);
    let vars = terminal_env(workspace);
    args.extend(vars.iter().map(String::as_str));
    args.extend_from_slice(command);
    query(&args)
}

pub(crate) fn terminal_env(workspace: Option<(&str, &str)>) -> Vec<String> {
    let mut vars = vec![
        "/usr/bin/env".to_owned(),
        "-u".into(),
        "TMUX".into(),
        "-u".into(),
        "TMUX_PANE".into(),
        "-u".into(),
        "AW_BACKEND".into(),
    ];
    if std::env::var("AW_BACKEND").is_ok_and(|s| !s.is_empty()) {
        vars.push("AW_BACKEND=rex".into());
    }
    for key in [
        "AW_HISTORY",
        "AW_DASH_ICONS",
        "AW_STATE_DIR",
        "AW_INSTALL_DIR",
        "AW_CONFIG_FILE",
        "AW_WORKSPACES_DIR",
    ] {
        if let Ok(value) = std::env::var(key) {
            vars.push(format!("{key}={value}"));
        }
    }
    if let Some((name, dir)) = workspace {
        vars.push(format!("AGENT_WORKSPACE={dir}"));
        vars.push(format!("AGENT_WORKSPACE_NAME={name}"));
    }
    vars
}

pub(crate) fn query(args: &[&str]) -> Result<Value> {
    serde_json::from_str(&run(args)?).with_context(|| format!("invalid JSON from rex {}", args[0]))
}

pub fn current_pane() -> Option<String> {
    std::env::var("REX_BLOCK").ok().filter(|id| valid_block(id))
}
pub(crate) fn valid_block(id: &str) -> bool {
    id.strip_prefix("block:")
        .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
}
pub fn server_pid() -> Option<u32> {
    query(&["whoami", "--json"]).ok()?["pid"]
        .as_u64()?
        .try_into()
        .ok()
}

#[derive(Deserialize)]
pub struct Session {
    pub(crate) session_id: String,
    pub label: String,
}
pub fn sessions() -> Result<Vec<Session>> {
    parse_sessions(query(&["ls", "--json"])?)
}

pub fn running_sessions() -> Result<Vec<Session>> {
    parse_sessions(query(&["ls", "--json", "--autostart=false"])?)
}

fn parse_sessions(mut value: Value) -> Result<Vec<Session>> {
    let list = value
        .get_mut("sessions")
        .context("missing Rex session list")?
        .take();
    if list.is_null() {
        return Ok(Vec::new());
    }
    Ok(serde_json::from_value(list)?)
}

#[derive(Deserialize)]
pub struct Target {
    pub session_id: String,
    pub window_id: String,
    block_id: String,
}
pub fn target(id: &str) -> Result<Option<Target>> {
    ensure!(valid_block(id), "invalid Rex block id");
    let args = json!({"kinds":["block"],"queries":[id]}).to_string();
    let response = query(&["api", "call", "target.resolve", &args])?;
    let row = &response["results"][0];
    match row["status"].as_str() {
        Some("not_found") => Ok(None),
        Some("resolved") => {
            let t: Target = serde_json::from_value(row["target"].clone())?;
            ensure!(t.block_id == id, "Rex target did not match block id");
            Ok(Some(t))
        }
        _ => bail!("cannot resolve Rex block {id}"),
    }
}

pub fn location(id: &str) -> Result<(String, String)> {
    let target = target(id)?.context("Rex block is gone")?;
    let name = sessions()?
        .into_iter()
        .find(|s| s.session_id == target.session_id)
        .context("Rex session is gone")?
        .label;
    Ok((name, target.window_id))
}

#[derive(Deserialize)]
struct View {
    windows: Vec<Window>,
}
#[derive(Deserialize)]
struct Window {
    layers: Vec<Layer>,
}
#[derive(Deserialize)]
struct Layer {
    blocks: Vec<Block>,
}
#[derive(Deserialize)]
struct Block {
    block_id: String,
    #[serde(default)]
    label: String,
}

fn view(session_id: &str) -> Result<View> {
    Ok(serde_json::from_value(query(&[
        "session", "inspect", session_id, "--json",
    ])?)?)
}

#[derive(Deserialize, serde::Serialize, Default, Clone, Debug)]
struct Row {
    #[serde(default, flatten)]
    extra: Extra,
    id: String,
    session: String,
    window: String,
    tab: String,
    label: String,
    title: String,
    cwd: String,
    command: String,
}

#[derive(Deserialize, serde::Serialize, Default, Clone, Debug)]
#[serde(default)]
struct Extra {
    sid: String,
    pid: u32,
    index: usize,
    active: bool,
    focused: bool,
    root: String,
    right: String,
    state: String,
    updated: String,
    app: String,
    agent_title: String,
    other: bool,
    message: String,
    progress: Option<u8>,
}

impl Row {
    fn ui(&self) -> bool {
        matches!(
            self.label.as_str(),
            SIDEBAR | POPUP | "aw-manager" | layout::SIDE | layout::BOTTOM
        )
    }
    fn native(&self) -> Option<(Status, u64)> {
        let time = time::OffsetDateTime::parse(
            &self.extra.updated,
            &time::format_description::well_known::Rfc3339,
        )
        .ok()?;
        let status = match self.extra.state.as_str() {
            "working" => Status::Working,
            "blocked" | "error" => Status::Waiting,
            "idle" | "done" => Status::Idle,
            _ => return None,
        };
        Some((status, time.unix_timestamp().try_into().ok()?))
    }
    fn agent(&self) -> &str {
        [self.extra.app.as_str(), self.command.as_str()]
            .into_iter()
            .find(|s| {
                matches!(
                    *s,
                    "codex" | "claude" | "pi" | "opencode" | "kimi" | "gemini" | "copilot" | "agy" | "antigravity"
                )
            })
            .unwrap_or("")
    }
    fn conversation(&self) -> Option<String> {
        if self.agent().is_empty() {
            return None;
        }
        let native = self.extra.agent_title.trim();
        let raw = if native.is_empty() {
            let osc = self.title.split(" | ").next()?.trim();
            if osc.contains('@') || osc.starts_with(['/', '~']) {
                return None;
            }
            osc.trim_start_matches(|c: char| ('\u{2800}'..='\u{28ff}').contains(&c) || "✳✻✽✶✢✦".contains(c))
        } else {
            native
        };
        let text: String = raw.chars().filter(|c| !c.is_control()
            && !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
            .take(96).collect();
        let text = text.trim();
        match text.to_ascii_lowercase().as_str() {
            "" | "shell" | SIDEBAR | POPUP | "aw-manager" | layout::SIDE | layout::BOTTOM | "codex"
            | "claude" | "claude code" | "pi" | "opencode" | "kimi" | "gemini" | "copilot"
            | "agy" | "antigravity" => None,
            _ => Some(text.to_owned()),
        }
    }
    fn name(&self) -> String {
        let tab = self.tab.trim();
        if !self.label.is_empty() && self.label != "shell" {
            return self.label.clone();
        }
        if let Some(title) = self.conversation() {
            return title;
        }
        if !tab.is_empty() && !tab.starts_with("Window ") {
            return tab.to_owned();
        }
        if !self.agent().is_empty() {
            return self.agent().to_owned();
        }
        if !self.cwd.is_empty() {
            if let Some(dir) = Path::new(&self.cwd).file_name() {
                return dir.to_string_lossy().into_owned();
            }
        }
        self.command.clone()
    }
}

fn rows(sessions: &[Session], managed_only: bool) -> Result<Vec<Row>> {
    // Rex requires an explicit context when multiple sessions exist. The
    // script attaches to every view itself, regardless of the caller's pane.
    let Some(first) = sessions.first() else {
        return Ok(Vec::new());
    };
    let mut args = vec![
        "do",
        "-s",
        &first.session_id,
        "-e",
        include_str!("rex_panes.lua"),
        "--json",
    ];
    let scope;
    if managed_only {
        let managed: std::collections::BTreeMap<_, _> =
            sessions.iter().map(|s| (&s.session_id, &s.label)).collect();
        scope = json!({"managed":managed}).to_string();
        args.extend(["--args", &scope]);
    }
    let mut listing = query(&args)?;
    let count = listing["count"]
        .as_u64()
        .context("missing Rex pane count")?;
    if count == 0 {
        return Ok(Vec::new());
    }
    let rows: Vec<Row> = serde_json::from_value(listing["panes"].take())?;
    ensure!(rows.len() as u64 == count, "incomplete Rex session list");
    ensure!(
        rows.iter().all(|row| valid_block(&row.id)),
        "invalid Rex block id"
    );
    // An interactive worker can be temporarily placed for input. Keep it
    // out of layout, naming, dashboard, snapshots and recovery throughout.
    let workers = crate::worker::blocks()?;
    Ok(rows.into_iter().filter(|r| !workers.contains(&r.id)).collect())
}

/// A restarted server can leave Codex at a shell prompt. Require a
/// unique live target and positive evidence of a shell in the saved cwd.
/// A running Codex or an unreadable foreground process makes it unsafe
/// to assume the conversation is missing.
pub fn recovery_shells(label: &str) -> Result<Option<(String, Vec<String>)>> {
    let mut matches = sessions()?.into_iter().filter(|s| s.label == label);
    let Some(session) = matches.next() else {
        return Ok(None);
    };
    ensure!(
        matches.next().is_none(),
        "multiple Rex sessions named {label}"
    );
    let mut dirs = Vec::new();
    for row in rows(std::slice::from_ref(&session), true)? {
        if row.ui() {
            continue;
        }
        if row.session != label
            || (!row.extra.sid.is_empty() && row.extra.sid != session.session_id)
            || row.command.is_empty()
            || row.agent() == "codex"
        {
            return Ok(None);
        }
        if crate::hook::is_shell(&row.command) && row.agent().is_empty() {
            dirs.push(row.cwd);
        }
    }
    Ok(Some((session.session_id, dirs)))
}

pub fn panes() -> Result<Vec<PaneInfo>> {
    pane_listing(&sessions()?, false)
}

pub fn pane_listing(sessions: &[Session], managed_only: bool) -> Result<Vec<PaneInfo>> {
    rows(sessions, managed_only)?
        .into_iter()
        .map(|row| {
            let ui = row.ui();
            let activity = row.native();
            let name = row.name();
            let agent = row.agent().to_owned();
            Ok(PaneInfo {
                pane_id: row.id,
                session: row.session,
                window_id: row.window,
                window_name: name,
                activity,
                pane_title: row.title,
                command: row.command,
                path: row.cwd,
                aw_agent: agent,
                aw_session_id: String::new(),
                aw_sidebar: ui,
            })
        })
        .collect()
}
fn select_session(id: &str, window: Option<&str>) -> Result<()> {
    if current_pane()
        .and_then(|b| target(&b).ok().flatten())
        .is_some_and(|t| t.session_id == id)
    {
        return Ok(());
    }
    let client = match std::env::var("REX_CLIENT").ok().filter(|s| !s.is_empty()) {
        Some(c) => c,
        None => {
            let v = query(&["client", "ls", "--json"])?;
            let mut apps = v["clients"]
                .as_array()
                .context("missing Rex client list")?
                .iter()
                .filter(|c| c["info"]["kind"] == "app")
                .filter_map(|c| c["client_id"].as_str());
            let c = apps.next().context("open Rex.app to view this session")?;
            ensure!(
                apps.next().is_none(),
                "multiple Rex apps connected, set REX_CLIENT to the desired client ID"
            );
            c.to_owned()
        }
    };
    let session_arg = format!("session_id={id}");
    let window_arg;
    let mut args = vec!["-C", &client, "do", "session.select", &session_arg];
    if let Some(w) = window {
        window_arg = format!("window_id={w}");
        args.push(&window_arg);
    }
    run(&args)?;
    Ok(())
}

pub fn focus(id: &str) -> Result<()> {
    let t = target(id)?.context("Rex pane is gone")?;
    run(&["focus", "-s", &t.session_id, id])?;
    select_session(&t.session_id, Some(&t.window_id))
        .with_context(|| format!("select Rex session {} manually", t.session_id))
}

pub fn start(name: &str, dir: &Path) -> Result<()> {
    let label = format!("aw-{name}");
    let mut matches = sessions()?.into_iter().filter(|s| s.label == label);
    let cwd = dir.to_str().context("invalid workspace path")?;
    let id = if let Some(s) = matches.next() {
        ensure!(
            matches.next().is_none(),
            "multiple Rex sessions named {label}, rename one in Rex"
        );
        s.session_id
    } else {
        let result = terminal(
            &["new", &label, "-c", cwd],
            Some((name, cwd)),
            &["/bin/sh", "-c", r#"exec "$SHELL" -l"#],
        )?;
        result["session_id"]
            .as_str()
            .context("missing Rex session id")?
            .to_owned()
    };
    crate::manifest::record_session(&label, name, cwd);
    crate::manager::on_open(dir);
    layout::auto();
    if let Err(e) = select_session(&id, None) {
        eprintln!("Rex session {label} is ready. Select it in Rex. {e:#}");
    }
    Ok(())
}

pub fn sidebar(left: bool) -> Result<()> {
    let id = current_pane().context("run aw dash sidebar in a Rex pane")?;
    let t = target(&id)?.context("Rex pane is gone")?;
    if layout::enabled() {
        if let Some(bar) = rows(&sessions()?, false)?
            .into_iter()
            .find(|r| r.window == t.window_id && r.label == layout::SIDE)
        {
            return focus(&bar.id);
        }
    }
    for w in view(&t.session_id)?.windows {
        for b in w.layers.into_iter().flat_map(|l| l.blocks) {
            if b.label == SIDEBAR {
                return focus(&b.block_id);
            }
        }
    }
    let exe = std::env::current_exe()?;
    let width = size(&id).map(|s| s.0).unwrap_or(140).max(1);
    let made = terminal(
        &[
            "split",
            "-b",
            &id,
            "--split",
            if left { "left" } else { "right" },
            "--label",
            SIDEBAR,
        ],
        None,
        &[exe.to_str().context("invalid aw path")?, "_sidebar-loop"],
    )?;
    // Older servers accept --ratio but silently split 50/50. Size the
    // specific border explicitly so a wide terminal still has a narrow rail.
    let bar = made["block_ids"][0]
        .as_str()
        .context("missing sidebar id")?;
    let fraction = (44.0 / width as f64).clamp(0.05, 0.5);
    let (before, after, ratio) = if left {
        (bar, id.as_str(), fraction)
    } else {
        (id.as_str(), bar, 1.0 - fraction)
    };
    if let Err(e) = resize_border(&t.session_id, "horizontal", before, after, ratio) {
        eprintln!("Rex sidebar is open at the default width. {e:#}");
    }
    Ok(())
}

fn resize_border(sid: &str, direction: &str, before: &str, after: &str, ratio: f64) -> Result<()> {
    let border = json!({
        "direction": direction, "before_block_id": before,
        "after_block_id": after, "ratio": ratio,
    });
    run(&[
        "api",
        "call",
        "-s",
        sid,
        "session.resize_pane",
        &border.to_string(),
    ])?;
    Ok(())
}

pub fn capture(id: &str, lines: usize) -> Result<String> {
    ensure!(valid_block(id), "invalid Rex block id");
    let output = run(&["capture", "-b", id, "--trim", "--format", "text"])?;
    let start = output
        .trim_end_matches('\n')
        .rmatch_indices('\n')
        .nth(lines.saturating_sub(1))
        .map_or(0, |(i, _)| i + 1);
    Ok(output[start..].to_owned())
}

fn size(id: &str) -> Result<(i64, i64)> {
    let v = query(&["block", "call", "-b", id, "size"])?;
    Ok((
        v["columns"].as_i64().context("missing columns")?,
        v["rows"].as_i64().context("missing rows")?,
    ))
}

/// Create the first pane, an additional tab, or a helper split, respectively.
/// Launch the configured command through the interactive shell so startup
/// hooks have run before the agent starts. Leave a shell after it exits.
pub fn restore(
    label: &str,
    session: &mut String,
    last: &str,
    cwd: &str,
    resume: Option<&str>,
) -> Result<(String, String)> {
    ensure!(Path::new(cwd).is_dir(), "missing restore directory {cwd}");
    let first = session.is_empty();
    let mut args = if first {
        ensure!(
            !sessions()?.iter().any(|s| s.label == label),
            "Rex session {label} already exists"
        );
        vec!["new", label]
    } else if last.is_empty() {
        vec!["run", "-s", session.as_str(), "--focus=false"]
    } else {
        vec!["split", "-b", last, "--focus=false"]
    };
    args.extend(["-c", cwd]);
    let workspace = label
        .strip_prefix("aw-")
        .context("invalid Rex workspace session")?;
    let dir = crate::paths::Paths::from_env()?.workspace_dir(workspace);
    let dir = dir.to_str().context("invalid workspace path")?;
    let command;
    let launch: &[&str] = if let Some(cmd) = resume {
        command = format!("{cmd}\nexec \"$SHELL\" -i");
        &[
            "/bin/sh",
            "-c",
            r#"exec "$SHELL" -lic "$1""#,
            "aw",
            &command,
        ]
    } else {
        &["/bin/sh", "-c", r#"exec "$SHELL" -l"#]
    };
    let result = terminal(&args, Some((workspace, dir)), launch)?;
    let window = if first {
        *session = result["session_id"]
            .as_str()
            .context("missing Rex session id")?
            .to_owned();
        &result["initial_windows"][0]
    } else {
        &result
    };
    let id = window["block_ids"][0]
        .as_str()
        .context("missing Rex block id")?;
    ensure!(
        valid_block(id) && !session.is_empty(),
        "invalid Rex restore target"
    );
    let win = if last.is_empty() {
        window["window_id"]
            .as_str()
            .context("missing Rex window id")?
            .to_owned()
    } else {
        target(id)?.context("missing Rex split")?.window_id
    };
    Ok((id.to_owned(), win))
}
