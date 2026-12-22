//! The activity pane reads small worker records. Only a selected preview
//! requests output, and only while its window is visible.
use super::*;
use crate::{
    paths::Paths,
    worker::{self, Worker},
};
use std::collections::{BTreeMap, HashSet};

#[derive(Default)]
pub(super) struct View {
    pub(super) jobs: Vec<Worker>,
    groups: BTreeMap<String, String>,
    expanded: HashSet<String>,
    pub(super) peek: Option<String>,
    lines: Vec<String>,
    scroll: usize,
    sid: String,
    block: String,
    zoomed: bool,
    error: String,
}

impl View {
    pub(super) fn update(&mut self, items: &mut Vec<Item>, me: &Row, workspace: &str) {
        self.sid.clone_from(&me.extra.sid);
        self.block.clone_from(&me.id);
        let Ok(root) =
            Paths::from_env().and_then(|p| Ok(p.workspace_dir(workspace).canonicalize()?))
        else {
            return;
        };
        let Ok(jobs) = worker::list(&root) else {
            return;
        };
        self.jobs = jobs;
        self.group_rows(items);
        if let Some(id) = &self.peek {
            if let Some(w) = self.jobs.iter().find(|w| w.id == *id) {
                if me.extra.active && me.extra.focused {
                    self.load(&w.clone());
                }
            } else {
                self.close();
            }
        }
    }

    pub(super) fn group_rows(&mut self, items: &mut Vec<Item>) {
        self.groups.clear();
        if self.jobs.is_empty() {
            self.expanded.clear();
            return;
        }
        let mut by_parent: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        let panes: Vec<_> = items
            .iter()
            .map(|p| (&p.id, crate::output::pane_session(&p.id)))
            .collect();
        for (index, w) in self.jobs.iter().enumerate() {
            let matching: Vec<_> = panes
                .iter()
                .filter(|(_, identity)| {
                    identity.as_ref().is_some_and(|(a, s)| {
                        !w.parent_session.is_empty()
                            && *a == w.parent_agent
                            && *s == w.parent_session
                    })
                })
                .collect();
            let parent = matching
                .iter()
                .find(|(id, _)| **id == w.parent_pane)
                .copied()
                .or_else(|| {
                    if matching.len() == 1 {
                        Some(matching[0])
                    } else {
                        None
                    }
                })
                .map(|(id, _)| (*id).clone())
                .unwrap_or_default();
            by_parent.entry(parent).or_default().push(index);
        }
        for pane in std::mem::take(items) {
            let id = pane.id.clone();
            items.push(pane);
            if let Some(indices) = by_parent.get(&id) {
                self.group(items, &id, indices);
            }
        }
        if let Some(indices) = by_parent.get("") {
            self.group(items, "", indices);
        }
        self.expanded.retain(|group| by_parent.contains_key(group));
    }

    fn group(&mut self, items: &mut Vec<Item>, parent: &str, indices: &[usize]) {
        let children: Vec<_> = indices.iter().map(|i| &self.jobs[*i]).collect();
        let running = children.iter().filter(|w| w.code.is_none()).count();
        let attention = children.iter().filter(|w| w.status == "waiting").count();
        let failed = children.iter().filter(|w| w.status == "error").count();
        let open = self.expanded.contains(parent);
        let group = format!("group-{parent}");
        self.groups.insert(group.clone(), parent.into());
        self.groups.insert(parent.into(), parent.into());
        let count = plural(children.len(), "worker");
        let label = if parent.is_empty() {
            format!("Workspace · {count}")
        } else {
            count
        };
        items.push(Item {
            id: group,
            name: format!("{} {label}", if open { "  ▾" } else { "  ▸" }),
            status: if attention > 0 {
                "waiting"
            } else if failed > 0 {
                "error"
            } else if running > 0 {
                "working"
            } else {
                "done"
            }
            .into(),
            detail: format!(
                "{} active · {} waiting · {} failed · Tab to {}",
                running - attention,
                attention,
                failed,
                if open { "collapse" } else { "expand" }
            ),
            updated: children
                .iter()
                .map(|w| w.finished.unwrap_or(w.started))
                .max()
                .unwrap_or(0),
            ..Default::default()
        });
        if open {
            for w in children {
                self.groups.insert(w.id.clone(), parent.into());
                items.push(Item {
                    id: w.id.clone(),
                    name: format!("    ↳ {}", clean(&w.title)),
                    program: clean(&w.program),
                    status: w.status.clone(),
                    updated: w.finished.unwrap_or(w.started),
                    detail: format!(
                        "{} · {}",
                        w.id,
                        if let Some(code) = w.code {
                            format!("exit {code}")
                        } else if w.block.is_empty() {
                            "headless".into()
                        } else {
                            "interactive".into()
                        }
                    ),
                    ..Default::default()
                });
            }
        }
    }
    fn load(&mut self, w: &Worker) {
        match w.peek() {
            Ok(text) => {
                self.lines = text.lines().map(|s| s.to_owned()).collect();
            }
            Err(e) => self.lines = vec![clean(&e.to_string())],
        }
    }
    fn zoom(&mut self, on: bool) -> Result<()> {
        if on != self.zoomed {
            crate::rex::run(&[
                "zoom",
                "-s",
                &self.sid,
                "-b",
                &self.block,
                if on { "--on" } else { "--off" },
            ])?;
            self.zoomed = on;
        }
        Ok(())
    }
    fn close(&mut self) {
        let _ = self.zoom(false);
        self.peek = None;
        self.error.clear();
        self.lines.clear();
        self.scroll = 0;
    }
    fn action(&mut self, key: KeyCode, id: &str, home: &str) -> Result<bool> {
        if self.peek.is_none() {
            if key == KeyCode::Tab || (key == KeyCode::Enter && id.starts_with("group-")) {
                if let Some(group) = self.groups.get(id).or_else(|| self.groups.get("")) {
                    if !self.expanded.remove(group) {
                        self.expanded.insert(group.clone());
                    }
                    return Ok(true);
                }
            }
            let Some(w) = self.jobs.iter().find(|w| w.id == id).cloned() else {
                return Ok(false);
            };
            match key {
                KeyCode::Enter => {
                    self.peek = Some(id.into());
                    self.load(&w);
                }
                KeyCode::Char('x') => w.dismiss()?,
                _ => return Ok(false),
            }
        } else {
            let Some(w) = self
                .jobs
                .iter()
                .find(|w| Some(&w.id) == self.peek.as_ref())
                .cloned()
            else {
                self.close();
                return Ok(true);
            };
            self.error.clear();
            match key {
                KeyCode::Esc | KeyCode::Char('q') => self.close(),
                KeyCode::Char('z') => self.zoom(!self.zoomed)?,
                KeyCode::Up | KeyCode::Char('k') => {
                    self.scroll = (self.scroll + 1).min(self.lines.len().saturating_sub(1))
                }
                KeyCode::Down | KeyCode::Char('j') => self.scroll = self.scroll.saturating_sub(1),
                KeyCode::End => self.scroll = 0,
                KeyCode::Char('x') => {
                    w.dismiss()?;
                    self.close();
                }
                KeyCode::Enter if w.code.is_none() && !w.block.is_empty() => {
                    self.zoom(false)?;
                    w.attach(&self.block, home)?;
                    self.close();
                }
                _ => {}
            }
        }
        Ok(true)
    }

    pub(super) fn draw(&self, f: &mut Frame, w: u16, h: u16) -> bool {
        let Some(job) = self.jobs.iter().find(|j| Some(&j.id) == self.peek.as_ref()) else {
            return false;
        };
        let title = format!(" {} · {} · {}", clean(&job.title), job.status, job.id);
        text(f, 0, 0, w, &title, bold(ACCENT));
        let end = self.lines.len().saturating_sub(self.scroll);
        let start = end.saturating_sub(h.saturating_sub(2) as usize);
        for (y, line) in self.lines[start..end].iter().enumerate() {
            text(
                f,
                1,
                1 + y as u16,
                w.saturating_sub(1),
                line,
                Style::default().fg(INK),
            );
        }
        let hint = if !self.error.is_empty() {
            &self.error
        } else if job.code.is_some() {
            " ↑↓ scroll   z zoom   x dismiss   esc back"
        } else if job.block.is_empty() {
            " ↑↓ scroll   z zoom   esc back"
        } else {
            " ↵ interact   Ctrl+B Esc hide terminal   z zoom   esc back"
        };
        if h > 1 {
            text(
                f,
                0,
                h - 1,
                w,
                hint,
                Style::default().fg(if self.error.is_empty() { DIM } else { ALERT }),
            );
        }
        true
    }
}

impl App {
    pub(super) fn worker_key(&mut self, key: KeyCode) -> bool {
        if self.side || self.workers.jobs.is_empty() {
            return false;
        }
        let Some(item) = self.items.get(self.cursor) else {
            return false;
        };
        match self.workers.action(key, &item.id, &self.home) {
            Ok(true)
                if key == KeyCode::Tab
                    || (key == KeyCode::Enter && item.id.starts_with("group-")) =>
            {
                let selected = item.id.clone();
                let group = self
                    .workers
                    .groups
                    .get(&selected)
                    .cloned()
                    .unwrap_or_default();
                self.items.retain(|i| i.number > 0);
                self.workers.group_rows(&mut self.items);
                self.cursor = self
                    .items
                    .iter()
                    .position(|p| p.id == selected)
                    .or_else(|| {
                        self.items
                            .iter()
                            .position(|p| p.id == format!("group-{group}"))
                    })
                    .unwrap_or(0);
                true
            }
            Ok(handled) => handled,
            Err(e) => {
                let msg = clean(&e.to_string());
                self.workers.error = msg.clone();
                self.notice = Some((Instant::now(), msg));
                true
            }
        }
    }
}
