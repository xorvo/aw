//! A workspace is a Rex session. Rex tiles belong to a window, so each tab
//! gets a pair of views onto one shared snapshot. No detached daemon.
use super::{Row, Session};
use crate::{dash, paths::Paths, workspace::meta::WorkspaceMeta};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    collections::HashSet,
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

mod names;
mod repos;
mod resume;
pub(crate) use resume::restored_panel;
mod ui;
pub(super) const SIDE: &str = "aw-workspaces";
pub(super) const BOTTOM: &str = "aw-activity";
const REFRESH: Duration = Duration::from_millis(1200);

#[derive(Serialize, Deserialize)]
#[serde(default)]
struct Settings {
    enabled: bool,
    outputs: bool,
    sidebar_percent: u8,
    bottom_percent: u8,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: false,
            outputs: true,
            sidebar_percent: 20,
            bottom_percent: 16,
        }
    }
}

fn config_path() -> Result<PathBuf> {
    Ok(Paths::from_env()?.install_dir.join("rex-layout.yaml"))
}

fn settings() -> Result<Settings> {
    match fs::read(config_path()?) {
        Ok(bytes) => Ok(serde_yaml::from_slice(&bytes).context("invalid rex-layout.yaml")?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Settings::default()),
        Err(e) => Err(e.into()),
    }
}

pub fn enabled() -> bool {
    crate::mux::use_rex() && settings().is_ok_and(|s| s.enabled)
}

pub fn configure(action: &str) -> Result<()> {
    let mut s = settings()?;
    if action != "status" {
        if matches!(action, "outputs" | "repos") {
            s.outputs = action == "outputs";
        }
        s.enabled = action != "off";
        if s.enabled {
            ensure!(
                crate::mux::use_rex(),
                "select Rex first with aw backend rex"
            );
        }
        let path = config_path()?;
        fs::create_dir_all(path.parent().unwrap())?;
        atomic(&path, serde_yaml::to_string(&s)?.as_bytes())?;
        if s.enabled || (crate::mux::use_rex() && dash::state_root()?.join("names.json").exists()) {
            refresh()?;
        }
    }
    println!(
        "Rex workspace layout {}  ·  sidebar {}%  ·  bottom {}%  ·  {}",
        if s.enabled { "on" } else { "off" },
        s.sidebar_percent,
        s.bottom_percent,
        if s.outputs { "outputs" } else { "repos" }
    );
    Ok(())
}

pub fn auto() {
    if enabled() {
        if let Err(err) = refresh() {
            eprintln!("aw: could not open Rex panels: {err:#}");
        }
    }
}

fn atomic(path: &Path, data: &[u8]) -> Result<()> {
    let mut tmp = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
    tmp.write_all(data)?;
    tmp.persist(path)?;
    Ok(())
}

fn managed(session: &Session, paths: &Paths) -> bool {
    let Some(name) = session.label.strip_prefix("aw-") else {
        return false;
    };
    !name.is_empty()
        && !name.contains('/')
        && name != "."
        && name != ".."
        && WorkspaceMeta::read(&paths.workspace_dir(name)).is_some_and(|m| m.name == name)
}

// Split the whole tree of work panes, including any existing helper splits.
// Focus stays on the user's terminal. Never resize an already placed panel.
fn split(
    sid: &str,
    anchor: &str,
    panel: &str,
    percent: u8,
    size: Option<(i64, i64)>,
) -> Result<String> {
    let side = panel == SIDE;
    let fraction = f64::from(percent.clamp(10, 45)) / 100.;
    let mut command = super::terminal_env(None);
    command.extend([
        crate::install::aw_path()?
            .to_str()
            .context("invalid aw path")?
            .into(),
        "_rex-panel".into(),
        panel.into(),
    ]);
    let mut options = json!({"shell":"none","command":command});
    // Until a client requests the PTY size Rex defaults every new block to
    // 80x24. Seed the sidebar from the original terminal before either split.
    if let Some((cols, rows)) = size {
        let columns = ((cols as f64 * fraction).round() as i64 - 2).clamp(16, 65535);
        options["size"] = json!({"columns":columns,"rows":rows.clamp(4,65535)});
    }
    let req = json!({
        "anchor_id":anchor, "focus":false,
        "direction":if side {"horizontal"} else {"vertical"},
        "side":if side {"before"} else {"after"},
        "ratio":if side {fraction} else {1.-fraction},
        "layout":{"block":{"flavor":"com.superlogical.terminal.shell", "label":panel,
            "options":options}}
    });
    let reply = super::query(&[
        "api",
        "call",
        "-s",
        sid,
        "session.new_split",
        &req.to_string(),
    ])?;
    Ok(reply["split_ids"][0]
        .as_str()
        .context("missing Rex split ID")?
        .to_owned())
}

fn reconcile(rows: &[Row], settings: &Settings) -> Result<bool> {
    let mut changed = false;
    let mut seen = HashSet::new();
    for work in rows.iter().filter(|r| !r.ui() && !r.extra.root.is_empty()) {
        if !seen.insert(&work.window) {
            continue;
        }
        let has = |label: &str| {
            rows.iter()
                .any(|r| r.window == work.window && r.label == label)
        };
        let sidebar = has(SIDE);
        let initial_size = if sidebar {
            None
        } else {
            super::size(&work.id).ok()
        };
        let mut root = work.extra.root.clone();
        if !has(BOTTOM) {
            // A closed bottom pane leaves the sidebar as the left child.
            let anchor = if sidebar && !work.extra.right.is_empty() {
                &work.extra.right
            } else {
                &root
            };
            root = split(
                &work.extra.sid,
                anchor,
                BOTTOM,
                settings.bottom_percent,
                None,
            )?;
            changed = true;
        }
        if !sidebar {
            split(
                &work.extra.sid,
                &root,
                SIDE,
                settings.sidebar_percent,
                initial_size,
            )?;
            changed = true;
        }
    }
    Ok(changed)
}

// Some Rex clients rebalance an attached tab to 50/50 as the new PTYs
// report their initial sizes. Set only newly created borders once, after
// that first layout pass. Later user resizes are left alone.
fn size_new_panels(previous: &[Row], current: &[Row], settings: &Settings) {
    for panel in current.iter().filter(|p| {
        matches!(p.label.as_str(), SIDE | BOTTOM) && !previous.iter().any(|old| old.id == p.id)
    }) {
        let Some(work) = current
            .iter()
            .find(|r| r.window == panel.window && !r.ui() && !r.extra.root.is_empty())
        else {
            continue;
        };
        let (direction, before, after, pct) = if panel.label == SIDE {
            (
                "horizontal",
                panel,
                work,
                settings.sidebar_percent.clamp(10, 45),
            )
        } else {
            (
                "vertical",
                work,
                panel,
                100 - settings.bottom_percent.clamp(10, 45),
            )
        };
        if let Err(err) = super::resize_border(
            &panel.extra.sid,
            direction,
            &before.id,
            &after.id,
            f64::from(pct) / 100.,
        ) {
            eprintln!("aw: could not size {}: {err:#}", panel.label);
        }
    }
}

fn lock(path: &Path) -> Result<File> {
    Ok(File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?)
}

// Serialize creation across concurrent aw open, a new panel starting up and
// a refresh tick. Only a complete listing is ever published.
fn refresh() -> Result<()> {
    let dir = dash::state_root()?;
    fs::create_dir_all(&dir)?;
    let guard = lock(&dir.join("layout-sync.lock"))?;
    guard.lock()?;
    let s = settings()?;
    if !s.enabled && !dir.join("names.json").exists() {
        return Ok(());
    }
    let _ = crate::worker::refresh();
    let paths = Paths::from_env()?;
    let mut sessions = super::sessions()?;
    sessions.retain(|session| managed(session, &paths));
    let mut rows = super::rows(&sessions, true)?;
    if !s.enabled {
        return names::sync(&dir, &mut rows, false);
    }
    if reconcile(&rows, &s)? {
        std::thread::sleep(Duration::from_millis(250));
        let updated = super::rows(&sessions, true)?;
        size_new_panels(&rows, &updated, &s);
        rows = updated;
    }
    if let Err(err) = names::sync(&dir, &mut rows, true) {
        eprintln!("aw: could not sync Rex labels: {err:#}");
    }
    crate::manager::housekeeping(sessions.iter().filter_map(|s| s.label.strip_prefix("aw-")));
    // Hook payloads remain in their existing private state files. No terminal
    // output is captured. Avoid rewriting the cache on idle ticks.
    let path = dir.join("layout.json");
    let data = serde_json::to_vec(&rows)?;
    if fs::read(&path).ok().as_ref() != Some(&data) {
        atomic(&path, &data)?;
    }
    Ok(())
}

// Only one panel polls Rex. If its tab closes, another takes the OS lock.
// A failed poll preserves the last good frame and never closes a work pane.
pub fn panel(kind: &str) -> Result<()> {
    let id = super::current_pane().context("workspace panels run inside Rex")?;
    let dir = dash::state_root()?;
    fs::create_dir_all(&dir)?;
    let leader = lock(&dir.join("layout-reader.lock"))?;
    let mut elected = false;
    let mut last = Instant::now() - REFRESH;
    let mut missing = 0;
    let mut app = ui::App::new(kind == SIDE);
    resume::report(kind);
    ui::run(|terminal| {
        loop {
            if last.elapsed() >= REFRESH {
                last = Instant::now();
                let preferences = settings()?;
                if !preferences.enabled || !crate::mux::rex_selected()? {
                    return Ok(());
                }
                if !elected {
                    elected = leader.try_lock().is_ok();
                }
                let snapshot = || -> Result<Vec<Row>> {
                    if elected {
                        refresh()?;
                    }
                    Ok(serde_json::from_slice(&fs::read(dir.join("layout.json"))?)?)
                };
                match snapshot() {
                    Ok(rows) => {
                        if let Some(me) = rows.iter().find(|r| r.id == id) {
                            // Closing the last work pane must still close a tab.
                            if !rows.iter().any(|r| r.window == me.window && !r.ui()) {
                                return Ok(());
                            }
                            missing = 0;
                            app.update(&rows, me, preferences.outputs);
                        } else {
                            missing += 1;
                            if missing >= 4 {
                                return Ok(());
                            }
                        }
                    }
                    Err(_) => app.offline = true,
                }
            }
            app.tick(terminal)?;
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scoped_to_named_workspaces_with_matching_metadata() {
        let root = tempfile::tempdir().unwrap();
        let mut paths = Paths::from_env().unwrap();
        paths.workspaces_dir = root.path().to_owned();
        let test = |name: &str| {
            managed(
                &Session {
                    session_id: "session:x".into(),
                    label: name.into(),
                },
                &paths,
            )
        };
        let dir = paths.workspace_dir("trial").join(".agent-workspace");
        fs::create_dir_all(&dir).unwrap();
        assert!(!test("aw-trial"));
        fs::write(dir.join("name"), "other").unwrap();
        assert!(!test("aw-trial"));
        fs::write(dir.join("name"), "trial").unwrap();
        assert!(test("aw-trial"));
        assert!(!test("trial"));
        assert!(!test("aw-../trial"));
        assert!(!test("aw-unknown"));
    }
}
