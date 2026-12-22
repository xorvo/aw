use super::*;
use crate::dash::render::{icon_set, IconSet};
use crate::output::{self, Item, Store};
use std::path::Path;

#[derive(Default)]
pub(super) struct Outputs {
    pub visible: bool,
    pub enabled: bool,
    store: Option<Store>,
    items: Vec<Item>,
    all: bool,
    total: usize,
    home: String,
    identity: Option<(String, String)>,
    cursor: usize,
    offset: usize,
    notice: Option<(Instant, String)>,
    failed: bool,
}

impl Outputs {
    pub fn update(&mut self, workspace: &str, home: &str, focused: bool) {
        let Ok(store) = Store::workspace(workspace) else {
            self.failed = true;
            return;
        };
        let Ok(items) = store.read() else {
            self.failed = true;
            return;
        };
        self.failed = false;
        self.store = Some(store);
        let identity = output::identity_for(home, &items);
        if self.home != home || identity != self.identity {
            self.all = false;
            self.home = home.to_owned();
            self.identity = identity;
            self.cursor = 0;
            self.offset = 0;
            self.notice = None;
        }
        let old = self.items.get(self.cursor).map(|x| x.id.clone());
        self.total = items.len();
        self.items = items
            .into_iter()
            .filter(|i| self.all || output::belongs(i, home, self.identity.as_ref()))
            .collect();
        self.cursor = if focused {
            self.items
                .iter()
                .position(|x| Some(&x.id) == old.as_ref())
                .unwrap_or(0)
        } else {
            0
        };
    }
    fn step(h: u16) -> usize {
        if h >= 13 {
            5
        } else if h >= 8 {
            3
        } else {
            1
        }
    }
    fn open(&mut self) {
        if let (Some(store), Some(item)) = (&self.store, self.items.get(self.cursor)) {
            let message = match store.open(item, false) {
                Ok(()) => "Opened".into(),
                Err(err) => clean(&err.to_string()),
            };
            self.notice = Some((Instant::now(), message));
        }
    }
    pub fn click(&mut self, row: u16, h: u16, workspace: &str) {
        if row == 1 {
            self.key(KeyCode::Char('w'), workspace);
            return;
        }
        if row < 3 || row + 2 >= h {
            return;
        }
        let step = Self::step(h);
        let i = (row - 3) as usize / step;
        if i < (h.saturating_sub(5) as usize / step).max(1) && i + self.offset < self.items.len() {
            self.cursor = i + self.offset;
            self.open();
        }
    }
    pub fn key(&mut self, key: KeyCode, workspace: &str) {
        let n = self.items.len();
        self.notice = None;
        match key {
            KeyCode::Char('w') => {
                self.all = !self.all;
                let home = self.home.clone();
                self.update(workspace, &home, false);
            }
            KeyCode::Down | KeyCode::Char('j') if n > 0 => self.cursor = (self.cursor + 1) % n,
            KeyCode::Up | KeyCode::Char('k') if n > 0 => self.cursor = (self.cursor + n - 1) % n,
            KeyCode::Home => self.cursor = 0,
            KeyCode::End => self.cursor = n.saturating_sub(1),
            KeyCode::Enter => self.open(),
            KeyCode::Char(c @ '1'..='9') if (c as usize - '1' as usize) < n => {
                self.cursor = c as usize - '1' as usize;
                self.open();
            }
            _ => {}
        }
    }

    pub fn draw(&mut self, f: &mut Frame, workspace: &str, offline: bool) {
        let (w, h) = (f.area().width, f.area().height);
        let muted = Style::default().fg(DIM);
        let accent = bold(ACCENT);
        let n = self.items.len();
        text(f, 0, 0, w, " OUTPUTS", accent);
        if w >= 18 {
            let label = super::repo_view::tail(workspace, w as usize - 11);
            text(
                f,
                w.saturating_sub(1 + Span::raw(&label).width() as u16),
                0,
                w,
                &label,
                muted,
            );
        }
        let scope = if self.all { "Workspace" } else { "Session" };
        let tabs = if w < 24 {
            format!(" {scope} {n}")
        } else {
            format!(" {scope}  {n} / {}", self.total)
        };
        text(f, 0, 1, w, &tabs, bold(INK));
        if w >= 24 {
            text(f, w - 7, 1, 7, "w view", muted);
        }
        text(
            f,
            1,
            2,
            w,
            &"─".repeat(w.saturating_sub(2) as usize),
            Style::default().fg(LINE),
        );
        let step = Self::step(h);
        let shown = (h.saturating_sub(5) as usize / step).max(1);
        self.offset = self
            .offset
            .min(self.cursor)
            .max((self.cursor + 1).saturating_sub(shown))
            .min(n.saturating_sub(shown));
        if n == 0 && h >= 7 {
            text(f, 1, 4, w, "No outputs yet", bold(INK));
            if self.total > 0 {
                text(f, 1, 5, w, "w  Show workspace", accent);
            } else {
                text(f, 1, 5, w, "Publish a file or URL", muted);
                text(f, 1, 6, w, "aw output add <target>", accent);
            }
        }
        let icons = icon_set();
        for (i, p) in self.items.iter().enumerate().skip(self.offset).take(shown) {
            let y = 3 + ((i - self.offset) * step) as u16;
            if y >= h.saturating_sub(2) {
                break;
            }
            let selected = i == self.cursor;
            if selected {
                f.render_widget(
                    Block::default().style(Style::default().bg(SELECT)),
                    Rect::new(0, y, w, if step == 5 { 4 } else { step as u16 }),
                );
                text(f, 0, y, 1, "▌", accent);
            }
            let (glyph, color) = badge(&p.kind, &p.target);
            let icon = icons == IconSet::NerdFont;
            if step == 1 {
                let x = if icon {
                    text(f, 1, y, 1, glyph, bold(color));
                    3
                } else {
                    1
                };
                text(f, x, y, w - x, &clean(&p.title), bold(INK));
                continue;
            }
            let age = humanize_age(p.at);
            let age_x = w.saturating_sub(Span::raw(&age).width() as u16 + 1);
            let number = format!("{:>2}", i + 1);
            let mut x = 1 + number.len() as u16 + 2;
            text(
                f,
                1,
                y,
                age_x.saturating_sub(2),
                &number,
                if selected { accent } else { muted },
            );
            if icon && x < age_x.saturating_sub(1) {
                text(f, x, y, 1, glyph, bold(color));
                x += 2;
            }
            text(
                f,
                x,
                y,
                age_x.saturating_sub(x + 1),
                &p.kind.to_ascii_uppercase(),
                bold(color),
            );
            text(f, age_x, y, w, &age, muted);
            let title = clean(&p.title);
            let width = w.saturating_sub(4);
            f.render_widget(
                Paragraph::new(title)
                    .style(bold(INK))
                    .wrap(ratatui::widgets::Wrap { trim: true }),
                Rect::new(2, y + 1, width, if step == 5 { 2 } else { 1 }),
            );
            let detail = if let Some(worker) = &p.worker {
                format!("{} · worker {}",p.agent,worker)
            } else if self.all {
                format!(
                    "{} · {}",
                    p.agent,
                    p.session.chars().take(8).collect::<String>()
                )
            } else if let Some(repo) = &p.repo {
                format!(
                    "{} / {}",
                    repo.file_name().unwrap_or_default().to_string_lossy(),
                    p.target
                )
            } else if let Ok(url) = url::Url::parse(&p.target) {
                url.host_str().unwrap_or_default().to_owned()
            } else {
                Path::new(&p.target)
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_string()
            };
            text(
                f,
                2,
                y + if step == 5 { 3 } else { 2 },
                width,
                &super::repo_view::tail(&clean(&detail), width as usize),
                muted,
            );
        }
        let hint = if offline {
            " Reconnecting to Rex…"
        } else if self.failed {
            " Cannot read outputs"
        } else if let Some((_, msg)) = self
            .notice
            .as_ref()
            .filter(|(t, _)| t.elapsed() < Duration::from_secs(5))
        {
            msg
        } else if w < 26 {
            " ↑↓  ↵ open  Esc"
        } else {
            " ↑↓ move  ↵ open  Esc back"
        };
        text(f, 0, h - 2, w, hint, muted);
        text(
            f,
            0,
            h - 1,
            w,
            if w < 20 {
                " Tab   w scope"
            } else {
                " Tab repos   w scope"
            },
            accent,
        );
    }
}

// Single-cell Nerd Font glyphs. Refine broad kinds for display only, leaving
// the stored kind, click destination and agent-supplied title unchanged.
fn badge(kind: &str, target: &str) -> (&'static str, Color) {
    const BLUE: Color = Color::Rgb(130, 190, 255);
    const LILAC: Color = Color::Rgb(197, 168, 247);
    const PINK: Color = Color::Rgb(247, 159, 199);
    const ORANGE: Color = Color::Rgb(255, 166, 113);
    match kind {
        "branch" => ("\u{e725}", GOOD),
        "repo" => ("\u{ea62}", GOOD),
        "pr" => ("\u{ea64}", LILAC),
        "commit" => ("\u{e729}", GOOD),
        "release" => ("\u{f02b}", GOOD),
        "jira" => ("\u{e75c}", BLUE),
        "issue" => ("\u{eb0c}", BUSY),
        "ticket" => ("\u{f145}", BUSY),
        "notion" => ("\u{e848}", INK),
        "design" | "figma" => ("\u{e7da}", PINK),
        "preview" => ("\u{eaae}", ACCENT),
        "html" => ("\u{e736}", ORANGE),
        "pdf" => ("\u{f1c1}", ALERT),
        "sheet" => ("\u{f1c3}", GOOD),
        "slides" => ("\u{f1c4}", ORANGE),
        "image" => ("\u{f1c5}", PINK),
        "video" => ("\u{f03d}", LILAC),
        "audio" => ("\u{f001}", ACCENT),
        "model" => ("\u{f1b2}", BLUE),
        "archive" => ("\u{f1c6}", BUSY),
        "folder" => ("\u{f07b}", BUSY),
        "link" => {
            let Ok(url) = url::Url::parse(target) else {
                return ("\u{f0c1}", BLUE);
            };
            match url.host_str() {
                Some("github.com") if url.path().contains("/releases/tag/") => ("\u{f02b}", GOOD),
                Some("github.com") => ("\u{f09b}", INK),
                Some("gitlab.com") => ("\u{e7eb}", ORANGE),
                _ => ("\u{f0c1}", BLUE),
            }
        }
        _ => {
            let path = if target.starts_with('/') {
                target
            } else {
                target.split(['?', '#']).next().unwrap_or(target)
            };
            let ext = Path::new(path)
                .extension()
                .and_then(|s| s.to_str())
                .unwrap_or_default();
            match ext.to_ascii_lowercase().as_str() {
                "md" | "mdx" | "markdown" => ("\u{eb1d}", BLUE),
                "doc" | "docx" => ("\u{f1c2}", BLUE),
                "json" | "jsonl" => ("\u{eb0f}", BUSY),
                "yaml" | "yml" | "toml" => ("\u{e615}", DIM),
                "rs" => ("\u{e7a8}", ORANGE),
                "py" => ("\u{e73c}", BLUE),
                "js" | "jsx" => ("\u{e74e}", BUSY),
                "ts" | "tsx" => ("\u{e8ca}", BLUE),
                "swift" => ("\u{e755}", ORANGE),
                "sh" | "zsh" | "bash" => ("\u{f120}", GOOD),
                _ if kind == "data" => ("\u{eace}", ACCENT),
                _ if kind == "document" || kind == "report" => ("\u{f15c}", BLUE),
                _ => ("\u{f016}", ACCENT),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::backend::TestBackend;
    use serde_json::json;

    #[test]
    fn badges_refine_kinds_without_confusing_urls_or_branches_with_files() {
        assert_eq!(
            badge("document", "/work/a#b.MD"),
            badge("document", "https://example.org/a.md?q=1")
        );
        assert_ne!(badge("document", "a.md"), badge("document", "a.docx"));
        assert_eq!(badge("branch", "feature/test.rs"), badge("branch", "main"));
        assert_ne!(
            badge("link", "https://github.com/a/b/releases/tag/v1"),
            badge("link", "https://github.com/a/b/blob/main/a")
        );
        assert_eq!(
            badge("link", "https://github.com.example.com"),
            badge("link", "https://example.com")
        );
        assert_ne!(badge("pr", ""), badge("repo", ""));
    }

    #[test]
    fn narrow_and_compact_rows_keep_the_selection_and_title() {
        let mut panel = Outputs {
            items: vec![serde_json::from_value(json!({
                "id":"1", "kind":"pdf", "title":"Summary", "target":"/tmp/summary.pdf",
                "session":"abc", "agent":"codex", "pane":"test", "at":0
            }))
            .unwrap()],
            total: 1,
            ..Default::default()
        };
        for (w, h) in [(28, 20), (16, 10), (12, 6)] {
            let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
            term.draw(|f| panel.draw(f, "project", false)).unwrap();
            let rows = term
                .backend()
                .buffer()
                .content()
                .chunks(w as usize)
                .map(|r| r.iter().map(|c| c.symbol()).collect::<String>())
                .collect::<Vec<_>>();
            assert!(rows[3].starts_with('▌'));
            assert_eq!(
                rows[3].contains('\u{f1c1}'),
                icon_set() == IconSet::NerdFont
            );
            if h >= 8 {
                assert!(
                    rows[3].contains("1  ") && rows[3].contains("PDF") && rows[3].ends_with("— ")
                );
                assert!(rows[4].contains("Summary"));
            } else {
                assert!(rows[3].contains("Summary"));
            }
        }
    }
}
