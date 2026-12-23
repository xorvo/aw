//! These operations use full session, window and block IDs. There is
//! deliberately no terminal input, arbitrary command or close operation.
use super::*;
use crate::manager::{shelf, Entry};
pub(crate) struct Live {
    main: String,
    parked: String,
    rows: Vec<Row>,
}
fn unique(sessions: &[Session], label: &str) -> Result<String> {
    let mut hits = sessions.iter().filter(|s| s.label == label);
    let first = hits
        .next()
        .map(|s| s.session_id.clone())
        .unwrap_or_default();
    ensure!(hits.next().is_none(), "multiple Rex sessions named {label}");
    Ok(first)
}
pub(crate) fn inspect(name: &str) -> Result<Live> {
    let mut sessions = running_sessions()?;
    let main = unique(&sessions, &format!("aw-{name}"))?;
    let parked = unique(&sessions, &shelf(name))?;
    sessions.retain(|s| s.session_id == main || s.session_id == parked);
    let rows = rows(&sessions, true)?;
    Ok(Live { main, parked, rows })
}
impl Live {
    fn row(&self, e: &Entry) -> Option<&Row> {
        let r = self.rows.iter().find(|r| r.id == e.pane && !r.ui())?;
        let agent = match r.agent() {
            "agy" => "antigravity",
            a => a,
        };
        if agent != e.agent || r.extra.pid == 0 {
            return None;
        }
        let identity = crate::output::pane_session(&e.pane);
        if identity
            .as_ref()
            .is_some_and(|(a, s)| *a != e.agent || *s != e.session)
        {
            return None;
        }
        if e.pid != 0 && e.pid != r.extra.pid {
            return None;
        }
        if identity.is_none() && e.pid == 0 {
            return None;
        }
        Some(r)
    }
    pub(crate) fn annotate(&self, e: &mut Entry) {
        if let Some(r) = self.row(e) {
            e.live = if r.extra.sid == self.parked {
                "parked"
            } else {
                "open"
            }
            .into();
            if let Some((state, at)) = r.native() {
                if at >= e.updated {
                    e.state = match state {
                        Status::Idle if e.state == "done" => "done",
                        Status::Idle => "idle",
                        Status::Waiting => "waiting",
                        Status::Working => "working",
                    }
                    .into();
                    e.updated = at;
                }
            }
            if !e.manual {
                if let Some(title) = r.conversation().or_else(|| {
                    (!matches!(r.label.as_str(), "" | "shell")).then(|| r.label.clone())
                }) {
                    e.title = crate::manager::clip(&title, 96);
                }
            }
        } else if self.rows.iter().any(|r| {
            r.id == e.pane
                && !r.agent().is_empty()
                && crate::output::pane_session(&e.pane).is_none_or(|(_, sid)| sid == e.session)
        }) {
            e.live = "unverified".into();
        } else {
            e.live = if e.archived { "archived" } else { "saved" }.into();
        }
    }
    fn workspace(&self) -> Result<&str> {
        ensure!(!self.main.is_empty(), "open this workspace in Rex first");
        Ok(&self.main)
    }
    pub(crate) fn park(&self, name: &str, e: &Entry, idle_seconds: Option<u64>) -> Result<()> {
        let main = self.workspace()?;
        let r = self.row(e).context("cannot verify this live agent")?;
        ensure!(
            r.extra.sid == main && !r.extra.other && !r.extra.root.is_empty(),
            "not a workspace terminal"
        );
        ensure!(
            !e.pinned
                && matches!(e.state.as_str(), "done" | "idle")
                && !matches!(r.extra.state.as_str(), "working" | "blocked" | "error"),
            "pinned, busy or waiting conversation"
        );
        if let Some(delay) = idle_seconds {
            ensure!(
                !r.extra.active
                    && r.native()
                        .is_some_and(|(state, at)| matches!(state, Status::Idle)
                            && crate::dash::state::now_epoch().saturating_sub(at.max(e.updated))
                                >= delay),
                "auto-park needs positive idle status on another tab"
            );
        }
        ensure!(
            self.rows.iter().any(|p| p.extra.sid == main
                && p.window != r.window
                && (!p.ui() || p.label == "aw-manager")),
            "keep at least one other workspace tab open"
        );
        // Validate all layers including workers filtered out of the dashboard.
        let view = query(&["session", "inspect", main, "--json"])?;
        if idle_seconds.is_some() {
            ensure!(
                view["active_window_id"]
                    .as_str()
                    .is_some_and(|id| id != r.window),
                "active tab"
            );
        }
        let win = view["windows"]
            .as_array()
            .and_then(|ws| ws.iter().find(|w| w["window_id"] == r.window))
            .context("window changed")?;
        let layers = win["layers"].as_array().context("missing layers")?;
        ensure!(layers.len() == 1, "dismiss overlays before parking");
        let blocks = layers[0]["blocks"]
            .as_array()
            .context("missing terminal list")?;
        ensure!(
            blocks.iter().any(|p| p["block_id"] == r.id)
                && blocks.iter().all(|p| p["block_id"] == r.id
                    || matches!(p["label"].as_str(), Some("aw-activity" | "aw-workspaces"))),
            "shared tab, park only a single conversation"
        );
        let dest = if self.parked.is_empty() {
            let key = format!("aw-park-{main}");
            let created = query(&[
                "api",
                "call",
                "session.create",
                &json!({"label":shelf(name),"idempotency_key":key}).to_string(),
            ])?;
            created["session_id"]
                .as_str()
                .context("missing shelf ID")?
                .to_string()
        } else {
            self.parked.clone()
        };
        run(&["window", "move", "-s", main, &r.window, "--to", &dest])?;
        Ok(())
    }
    pub(crate) fn bring_back(&self, e: &Entry) -> Result<bool> {
        let main = self.workspace()?;
        if let Some(r) = self.row(e) {
            if r.extra.sid == self.parked {
                run(&[
                    "window",
                    "move",
                    "-s",
                    &self.parked,
                    &r.window,
                    "--to",
                    main,
                    "--focus",
                ])?;
            }
            run(&["focus", "-s", main, &r.id])?;
            return Ok(true);
        }
        ensure!(
            !self.rows.iter().any(|r| r.id == e.pane
                && !r.agent().is_empty()
                && crate::output::pane_session(&e.pane).is_none_or(|(_, sid)| sid == e.session)),
            "live pane ownership unclear, refusing a duplicate"
        );
        Ok(false)
    }
    pub(crate) fn manager_tab(
        &self,
        name: &str,
        root: &Path,
        stored: &str,
        focus: bool,
    ) -> Result<String> {
        let sid = self.workspace()?;
        let existing = self
            .rows
            .iter()
            .filter(|r| r.extra.sid == sid && r.label == "aw-manager" && !r.extra.root.is_empty())
            .max_by_key(|r| r.id == stored);
        let (block, window) = if let Some(r) = existing {
            if focus {
                run(&["focus", "-s", sid, &r.id])?;
            }
            (r.id.clone(), r.window.clone())
        } else {
            let mut args = terminal_env(Some((name, root.to_str().context("invalid path")?)));
            // A pin can be requested from a shell with provider overrides.
            // Never put the API key into a Rex command or its saved state.
            for key in ["AW_MANAGER_PROVIDER", "AW_MANAGER_MODEL"] {
                if let Ok(value) = std::env::var(key) {
                    args.push(format!("{key}={value}"));
                }
            }
            args.extend([
                crate::install::aw_path()?.to_string_lossy().into_owned(),
                "manager".into(),
                "--restored".into(),
            ]);
            let spec = json!({"focus":focus,"window_label":"✦ Manager","idempotency_key":format!("manager-{sid}"),
                "layout":{"block":{"label":"aw-manager","flavor":"com.superlogical.terminal.shell",
                    "options":{"shell":"none","cwd":root,"command":args}}}});
            let result = query(&[
                "api",
                "call",
                "-s",
                sid,
                "session.new_window",
                &spec.to_string(),
            ])?;
            (
                result["block_ids"][0]
                    .as_str()
                    .context("missing manager block")?
                    .into(),
                result["window_id"]
                    .as_str()
                    .context("missing manager window")?
                    .into(),
            )
        };
        run(&["window", "move", "-s", sid, &window, "--index", "1"])?;
        Ok(block)
    }
    pub(crate) fn launch(
        &self,
        name: &str,
        root: &Path,
        cwd: &Path,
        args: &[String],
    ) -> Result<String> {
        let sid = self.workspace()?;
        let strings: Vec<&str> = args.iter().map(String::as_str).collect();
        let response = terminal(
            &[
                "window",
                "new",
                "-s",
                sid,
                "-c",
                cwd.to_str().context("invalid cwd")?,
            ],
            Some((name, root.to_str().context("invalid workspace")?)),
            &strings,
        )?;
        Ok(response["block_ids"][0]
            .as_str()
            .context("no new block ID")?
            .into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unsafe_tabs_are_rejected_before_any_move() {
        let mut e = Entry {
            id: "history".into(),
            agent: "codex".into(),
            pane: "fake".into(),
            pid: 404,
            state: "done".into(),
            ..Entry::default()
        };
        let r = Row {
            command: "codex".into(),
            id: e.pane.clone(),
            extra: Extra {
                root: "root".into(),
                sid: "main".into(),
                pid: e.pid,
                ..Extra::default()
            },
            ..Row::default()
        };
        let mut live = Live {
            main: "main".into(),
            parked: "shelf".into(),
            rows: vec![r],
        };
        assert!(live.row(&e).is_some());
        for state in ["working", "waiting", "opening"] {
            e.state = state.into();
            assert!(live
                .park("test", &e, None)
                .unwrap_err()
                .to_string()
                .contains("busy"));
        }
        e.state = "done".into();
        e.pinned = true;
        assert!(live
            .park("test", &e, None)
            .unwrap_err()
            .to_string()
            .contains("pinned"));
        e.pinned = false;
        assert!(live
            .park("test", &e, Some(3600))
            .unwrap_err()
            .to_string()
            .contains("idle"));
        live.rows[0].extra.active = true;
        live.rows[0].extra.state = "idle".into();
        live.rows[0].extra.updated = "2020-02-03T00:00:00Z".into();
        assert!(live
            .park("test", &e, Some(3600))
            .unwrap_err()
            .to_string()
            .contains("idle"));
        live.rows[0].extra.active = false;
        assert!(live
            .park("test", &e, Some(3600))
            .unwrap_err()
            .to_string()
            .contains("other workspace tab"));
        live.rows[0].extra.pid += 1;
        assert!(live.row(&e).is_none());
        live.annotate(&mut e);
        assert_eq!(e.live, "unverified");
    }
}
