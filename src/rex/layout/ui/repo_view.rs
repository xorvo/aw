use super::*;
use crate::{
    paths::Paths,
    rex::layout::repos::{self, Overview},
};
use std::{
    path::PathBuf,
    thread::{self, JoinHandle},
};

#[derive(Default)]
pub(super) struct RepoView {
    pub hidden: bool,
    pub active: bool,
    root: Option<PathBuf>,
    task: Option<JoinHandle<Result<Overview>>>,
    next: Option<Instant>,
    started: Option<Instant>,
    data: Option<Overview>,
    failed: bool,
    offset: usize,
}

impl RepoView {
    // Git can be slow in a large checkout. Never block the input loop or
    // the shared Rex refresh, and don't keep polling in background tabs.
    pub fn refresh(&mut self, workspace: &str) {
        if workspace.is_empty() || self.hidden {
            return;
        }
        let Ok(paths) = Paths::from_env() else { return };
        let root = paths.workspace_dir(workspace);
        if self.root.as_ref() != Some(&root) {
            *self = Self {
                root: Some(root.clone()),
                active: self.active,
                ..Self::default()
            };
        }
        if self.task.as_ref().is_some_and(|task| task.is_finished()) {
            let result = self.task.take().unwrap().join().ok().and_then(Result::ok);
            self.failed = result.is_none();
            if result.is_some() {
                self.data = result;
            }
            let elapsed = self
                .started
                .take()
                .map(|at| at.elapsed())
                .unwrap_or_default();
            let delay = (elapsed * 8).clamp(Duration::from_secs(4), Duration::from_secs(30));
            self.next = Some(Instant::now() + delay);
        }
        if self.task.is_none() && self.active && self.next.is_none_or(|t| Instant::now() >= t) {
            self.started = Some(Instant::now());
            self.task = Some(thread::spawn(move || repos::scan(&root)));
        }
    }

    pub fn scroll(&mut self, key: KeyCode, h: u16) {
        let page = h.saturating_sub(3) as usize;
        self.offset = match key {
            KeyCode::Down | KeyCode::Char('j') => self.offset.saturating_add(1),
            KeyCode::Up | KeyCode::Char('k') => self.offset.saturating_sub(1),
            KeyCode::PageDown => self.offset.saturating_add(page),
            KeyCode::PageUp => self.offset.saturating_sub(page),
            KeyCode::Home => 0,
            KeyCode::End => usize::MAX,
            _ => self.offset,
        };
    }

    pub fn draw(&mut self, f: &mut Frame, workspace: &str, offline: bool) {
        let (w, h) = (f.area().width, f.area().height);
        let muted = Style::default().fg(DIM);
        let count = self
            .data
            .as_ref()
            .map(|o| o.repos.len().to_string())
            .unwrap_or_default();
        text(f, 0, 0, w, &format!(" REPOS  {count}"), bold(ACCENT));
        if w > 16 {
            let label = tail(workspace, usize::from(w - 13));
            let x = w.saturating_sub(1 + Span::raw(&label).width() as u16);
            text(f, x, 0, w, &label, muted);
        }
        text(
            f,
            1,
            1,
            w,
            &"─".repeat(usize::from(w - 2)),
            Style::default().fg(LINE),
        );
        let mut lines = vec![];
        match &self.data {
            None => lines.push(Line::styled(
                if self.failed {
                    " Workspace unavailable"
                } else {
                    " Reading Git…"
                },
                muted,
            )),
            Some(o) if o.repos.is_empty() => {
                lines.push(Line::styled(" No Git repos yet", muted));
                lines.push(Line::styled(" Tab for workspaces", muted));
            }
            Some(o) => content(&mut lines, o, w as usize),
        }
        let visible = usize::from(h - 3);
        let max = lines.len().saturating_sub(visible);
        self.offset = self.offset.min(max);
        f.render_widget(
            Paragraph::new(lines).scroll((self.offset.min(u16::MAX as usize) as u16, 0)),
            Rect::new(0, 2, w, h - 3),
        );
        let (hint, color) = if offline {
            (" Reconnecting to Rex…", ALERT)
        } else if self.failed {
            (" Git scan failed", ALERT)
        } else if max > 0 {
            (" ↑↓ scroll  Tab views", DIM)
        } else if w < 26 {
            (" Tab views  Esc back", DIM)
        } else {
            (" Tab workspaces  Esc back", DIM)
        };
        text(f, 0, h - 1, w, hint, Style::default().fg(color));
        if max > 0 && w >= 24 {
            text(
                f,
                w - 2,
                h - 1,
                2,
                if self.offset == max {
                    "↑"
                } else if self.offset == 0 {
                    "↓"
                } else {
                    "↕"
                },
                bold(ACCENT),
            );
        }
    }
}

// Preserve the filename and as much of the directory as the panel allows.
pub(super) fn tail(s: &str, limit: usize) -> String {
    if Span::raw(s).width() <= limit {
        return s.to_owned();
    }
    let mut left = limit.saturating_sub(1);
    let mut start = s.len();
    for (i, c) in s.char_indices().rev() {
        let width = Span::raw(c.to_string()).width();
        if width > left {
            break;
        }
        left -= width;
        start = i;
    }
    format!("…{}", &s[start..])
}

fn wrapped(lines: &mut Vec<Line<'static>>, prefix: &str, value: &str, style: Style, w: usize) {
    let mut s = prefix.to_owned();
    for c in clean(value).chars() {
        if Span::raw(&s).width() + Span::raw(c.to_string()).width() >= w {
            lines.push(Line::styled(s, style));
            s = "   ".to_owned();
        }
        s.push(c);
    }
    lines.push(Line::styled(s, style));
}

fn content(lines: &mut Vec<Line<'static>>, overview: &Overview, w: usize) {
    let muted = Style::default().fg(DIM);
    let mut count = 0;
    for group in &overview.repos {
        for (i, tree) in group.iter().enumerate() {
            count += 1;
            if count > 1 {
                lines.push(Line::default());
            }
            let main = i == 0;
            let label = if main { " ◆ " } else { "   ↳ " };
            let mut name = tail(
                &clean(&tree.name),
                w.saturating_sub(if main { 4 } else { 6 }),
            );
            if main && group.len() > 1 {
                let amount = format!(" · {} worktrees", group.len());
                if Span::raw(&name).width() + amount.chars().count() + 4 <= w {
                    name.push_str(&amount);
                }
            }
            lines.push(Line::styled(
                format!("{label}{name}"),
                bold(if main { INK } else { ACCENT }),
            ));
            if !tree.branch.is_empty() {
                let prefix = if tree.branch.starts_with("detached ") {
                    "   "
                } else {
                    "   on "
                };
                wrapped(lines, prefix, &tree.branch, Style::default().fg(ACCENT), w);
            }
            let mut parts = vec![];
            if tree.conflicts > 0 {
                parts.push(plural(tree.conflicts, "conflict"));
            }
            if tree.changed > 0 {
                parts.push(format!("{} changed", tree.changed));
            }
            if tree.new > 0 {
                parts.push(format!("{} new", tree.new));
            }
            let unavailable = tree
                .flags
                .iter()
                .any(|s| matches!(*s, "unavailable" | "missing" | "bare"));
            let color = if tree.conflicts > 0 || unavailable {
                ALERT
            } else if tree.flags.contains(&"updating") {
                DIM
            } else if parts.is_empty() {
                GOOD
            } else {
                BUSY
            };
            if parts.is_empty() && !unavailable && !tree.flags.contains(&"updating") {
                parts.push("clean".to_owned());
            }
            if tree.ahead > 0 {
                parts.push(format!("↑{}", tree.ahead));
            }
            if tree.behind > 0 {
                parts.push(format!("↓{}", tree.behind));
            }
            parts.extend(tree.flags.iter().map(|s| s.to_string()));
            let mut row = String::new();
            for part in parts {
                if !row.is_empty() && row.chars().count() + part.chars().count() + 7 > w {
                    lines.push(Line::styled(
                        format!("   {row}"),
                        Style::default().fg(color),
                    ));
                    row.clear();
                }
                if !row.is_empty() {
                    row.push_str(" · ");
                }
                row.push_str(&part);
            }
            lines.push(Line::styled(
                format!("   {row}"),
                Style::default().fg(color),
            ));
        }
    }
    if overview.recent.is_empty() {
        return;
    }
    lines.push(Line::default());
    lines.push(Line::styled(" RECENT FILES", bold(ACCENT)));
    lines.push(Line::styled(
        format!(" {}", "─".repeat(w - 2)),
        Style::default().fg(LINE),
    ));
    let mut last = "";
    for file in &overview.recent {
        if count > 1 && last != file.checkout {
            lines.push(Line::styled(
                format!(" {}", tail(&clean(&file.checkout), w - 2)),
                bold(INK),
            ));
            last = &file.checkout;
        }
        let age = humanize_age(file.at);
        let room = w.saturating_sub(age.len() + 5);
        let name = tail(&clean(&file.path), room);
        let gap = w.saturating_sub(4 + age.len() + Span::raw(&name).width());
        let color = match file.kind {
            '✓' | '+' | 'A' => GOOD,
            '!' => ALERT,
            _ => BUSY,
        };
        lines.push(Line::from(vec![
            Span::styled(format!(" {} ", file.kind), bold(color)),
            Span::styled(name, Style::default().fg(INK)),
            Span::styled(format!("{}{age}", " ".repeat(gap)), muted),
        ]));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::backend::TestBackend;
    #[test]
    fn narrow_panel_wraps_branches_and_can_scroll_to_recent_activity() {
        let mut checkout = repos::Checkout::default();
        checkout.name = "api".into();
        checkout.branch = "agent/parallel-work/bugfix".into();
        checkout.conflicts = 2;
        let mut view = RepoView {
            data: Some(Overview {
                repos: vec![vec![checkout]],
                recent: vec![repos::Touch {
                    checkout: "api".into(),
                    path: "long/directory/important.rs".into(),
                    kind: 'M',
                    at: state::now_epoch(),
                }],
            }),
            ..Default::default()
        };
        let mut term = Terminal::new(TestBackend::new(24, 8)).unwrap();
        let mut draw = |view: &mut RepoView| {
            term.draw(|f| view.draw(f, "aw-dev", false)).unwrap();
            term.backend()
                .buffer()
                .content()
                .iter()
                .map(|c| c.symbol())
                .collect::<String>()
        };
        let top = draw(&mut view);
        assert!(top.contains("REPOS  1") && top.contains("bugfix") && top.contains("2 conflicts"));
        view.scroll(KeyCode::End, 8);
        assert!(draw(&mut view).contains("important.rs"));
        assert!(Span::raw(tail("长目录/中文.rs", 8)).width() <= 8);
    }
}
