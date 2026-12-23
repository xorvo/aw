//! Two projections of the same Rex sessions, with stable selection by ID.
mod outputs;
mod repo_view;
mod workers;
use super::Row;
use crate::dash::{
    render::{humanize_age, shown_label},
    state::{self, PaneState},
};
use anyhow::Result;
use crossterm::{
    cursor::{Hide, Show},
    event::{
        self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEventKind, MouseButton,
        MouseEventKind,
    },
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use ratatui::{
    backend::CrosstermBackend,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Paragraph},
    Frame, Terminal,
};
use std::{
    collections::HashMap,
    io::{stdout, Stdout},
    time::{Duration, Instant},
};

type Screen = Terminal<CrosstermBackend<Stdout>>;
const ACCENT: Color = Color::Rgb(102, 218, 209);
const DIM: Color = Color::Rgb(141, 158, 181);
const INK: Color = Color::Rgb(226, 235, 245);
const SELECT: Color = Color::Rgb(31, 54, 69);
const LINE: Color = Color::Rgb(60, 78, 98);
const BUSY: Color = Color::Rgb(255, 195, 99);
const ALERT: Color = Color::Rgb(255, 132, 120);
const GOOD: Color = Color::Rgb(125, 215, 148);

pub(super) fn run(f: impl FnOnce(&mut Screen) -> Result<()>) -> Result<()> {
    let mut terminal = Terminal::new(CrosstermBackend::new(stdout()))?;
    enable_raw_mode()?;
    let result = (|| {
        execute!(
            terminal.backend_mut(),
            EnterAlternateScreen,
            EnableMouseCapture,
            Hide
        )?;
        f(&mut terminal)
    })();
    disable_raw_mode().ok();
    execute!(
        terminal.backend_mut(),
        DisableMouseCapture,
        LeaveAlternateScreen,
        Show
    )
    .ok();
    result
}

fn clean(s: &str) -> String {
    s.chars()
        .take(300)
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .trim()
        .to_owned()
}

#[derive(Default)]
struct Item {
    id: String,
    name: String,
    preview: String,
    program: String,
    status: String,
    detail: String,
    updated: u64,
    current: bool,
    number: usize,
    percent: Option<u8>,
}

impl Item {
    fn pane(row: &Row, win: &str) -> Self {
        let hook = state::pane_state_path(&row.id)
            .ok()
            .and_then(|p| PaneState::read(&p).ok());
        let mut updated = row.native().map(|(_, at)| at).unwrap_or_default();
        let mut status = match row.extra.state.as_str() {
            "blocked" => "waiting",
            "working" => "working",
            "error" => "error",
            "done" => "done",
            "idle" => "idle",
            _ if matches!(
                row.command.as_str(),
                "zsh" | "bash" | "fish" | "sh" | "login"
            ) =>
            {
                "shell"
            }
            _ => "open",
        };
        let mut detail = clean(&row.extra.message);
        let mut program = if row.agent().is_empty() {
            &row.command
        } else {
            row.agent()
        };
        let mut percent = row.extra.progress;
        if let Some(h) = &hook {
            if h.last_activity > updated && status != "shell" {
                updated = h.last_activity;
                status = shown_label(h.shown(state::now_epoch()));
                program = &h.agent;
                detail = clean(&h.last_prompt);
                percent = None;
            }
        }
        if detail.is_empty() {
            detail = clean(&row.cwd);
            if let Some(home) = dirs::home_dir() {
                if let Ok(relative) = std::path::Path::new(&detail).strip_prefix(home) {
                    detail = format!("~/{}", relative.display());
                }
            }
        }
        Self {
            id: row.id.clone(),
            name: clean(&row.name()),
            program: clean(if program == "antigravity" {
                "agy"
            } else {
                program
            }),
            preview: String::new(),
            status: status.into(),
            detail,
            updated,
            current: row.window == win,
            number: row.extra.index.max(1),
            percent,
        }
    }
    fn color(&self) -> Color {
        match self.status.as_str() {
            "waiting" | "error" | "stalled" => ALERT,
            "working" => BUSY,
            "done" => GOOD,
            _ => DIM,
        }
    }
}

// A tick represents an observed program state, never simulated activity.
// Grey dots mark quiet periods. Unknown history stays blank.
#[derive(Default)]
struct History {
    samples: std::collections::VecDeque<(u64, Color)>,
}
impl History {
    fn record(&mut self, now: u64, color: Color) {
        let t = now / 3;
        if let Some((last, c)) = self.samples.back_mut() {
            if *last == t {
                if color == ALERT || *c == DIM || (*c != ALERT && color == BUSY) {
                    *c = color;
                }
                return;
            }
        }
        self.samples.push_back((t, color));
        while self.samples.len() > 20 {
            self.samples.pop_front();
        }
    }
    fn line(&self, now: u64) -> Line<'static> {
        let mut spans = vec![];
        for i in (0..20).rev() {
            let t = (now / 3).saturating_sub(i);
            let color = self.samples.iter().find(|(b, _)| *b == t).map(|(_, c)| *c);
            let ch = match color {
                Some(BUSY) => "▆",
                Some(ALERT) => "█",
                Some(GOOD) => "▂",
                Some(_) => "·",
                None => " ",
            };
            spans.push(Span::styled(ch, Style::default().fg(color.unwrap_or(DIM))));
        }
        Line::from(spans)
    }
}

pub(super) struct App {
    side: bool,
    repos: repo_view::RepoView,
    outputs: outputs::Outputs,
    items: Vec<Item>,
    workspace: String,
    cursor: usize,
    home: String,
    history: HashMap<String, History>,
    focus: bool,
    offset: usize,
    notice: Option<(Instant, String)>,
    pub offline: bool,
    tick: usize,
    workers: workers::View,
    manager: String,
}
impl App {
    pub fn new(side: bool) -> Self {
        Self {
            side,
            repos: Default::default(),
            outputs: Default::default(),
            items: vec![],
            workspace: String::new(),
            cursor: 0,
            home: String::new(),
            history: HashMap::new(),
            focus: false,
            offset: 0,
            notice: None,
            offline: false,
            tick: 0,
            workers: Default::default(),
            manager: String::new(),
        }
    }

    pub fn update(&mut self, rows: &[Row], me: &Row, enabled: bool) {
        self.offline = false;
        self.repos.active = me.extra.active;
        self.workspace = clean(me.session.strip_prefix("aw-").unwrap_or(&me.session));
        let old = self.items.get(self.cursor).map(|p| p.id.clone());
        let work: Vec<_> = rows.iter().filter(|r| !r.ui()).collect();
        if let Some(r) = work
            .iter()
            .find(|r| r.window == me.window && r.extra.focused)
            .or_else(|| {
                work.iter()
                    .find(|r| r.window == me.window && r.id == self.home)
            })
            .or_else(|| work.iter().find(|r| r.window == me.window))
        {
            self.home = r.id.clone();
        }
        if self.side {
            if enabled != self.outputs.enabled {
                self.outputs.enabled = enabled;
                self.outputs.visible = enabled;
                self.repos.hidden = false;
            }
            if enabled {
                self.outputs
                    .update(&self.workspace, &self.home, me.extra.focused);
            }
        }
        self.items.clear();
        if self.side {
            for r in &work {
                if self.items.iter().any(|i| i.id == r.extra.sid) {
                    continue;
                }
                let group: Vec<_> = work.iter().filter(|p| p.extra.sid == r.extra.sid).collect();
                let tabs = group
                    .iter()
                    .map(|p| &p.window)
                    .collect::<std::collections::HashSet<_>>()
                    .len();
                let panes: Vec<_> = group.iter().map(|p| Item::pane(p, &me.window)).collect();
                let waiting = panes.iter().filter(|i| i.color() == ALERT).count();
                let busy = panes.iter().filter(|i| i.color() == BUSY).count();
                let (status, summary) = if waiting > 0 {
                    ("waiting", format!("{waiting} waiting"))
                } else if busy > 0 {
                    ("working", format!("{busy} working"))
                } else {
                    ("idle", plural(group.len(), "pane"))
                };
                self.items.push(Item {
                    id: r.extra.sid.clone(),
                    name: clean(r.session.strip_prefix("aw-").unwrap_or(&r.session)),
                    current: r.extra.sid == me.extra.sid,
                    preview: group
                        .iter()
                        .filter(|p| p.extra.active)
                        .max_by_key(|p| p.extra.focused)
                        .map(|p| clean(&p.name()))
                        .unwrap_or_default(),
                    status: status.into(),
                    detail: format!("{} · {summary}", plural(tabs, "tab")),
                    updated: panes.iter().map(|i| i.updated).max().unwrap_or(0),
                    ..Item::default()
                });
            }
        } else {
            for r in work.into_iter().filter(|r| r.extra.sid == me.extra.sid) {
                let item = Item::pane(r, &me.window);
                self.history
                    .entry(item.id.clone())
                    .or_default()
                    .record(state::now_epoch(), item.color());
                self.items.push(item);
            }
            self.workers.update(&mut self.items, me, &self.workspace);
            self.manager=crate::manager::indicator(&self.workspace);
            self.history
                .retain(|id, _| self.items.iter().any(|i| i.id == *id));
        }
        self.cursor = if self.focus {
            self.items.iter().position(|i| Some(&i.id) == old.as_ref())
        } else {
            None
        }
        .or_else(|| self.items.iter().position(|i| i.id == self.home))
        .or_else(|| self.items.iter().position(|i| i.current))
        .unwrap_or(0);
        self.focus = me.extra.focused;
    }

    fn jump(&mut self, back: bool) {
        if !back && self.worker_key(KeyCode::Enter) {
            return;
        }
        let Some(item) = self.items.get(self.cursor) else {
            return;
        };
        let result = if back || (self.side && item.current) {
            super::super::focus(&self.home)
        } else if self.side {
            super::super::select_session(&item.id, None)
        } else {
            super::super::focus(&item.id)
        };
        if let Err(e) = result {
            let msg = format!("{e:#}");
            self.notice = Some((
                Instant::now(),
                if msg.contains("Remote Control") {
                    "Enable Rex Remote Control".to_owned()
                } else {
                    clean(&msg)
                },
            ));
        } else {
            self.focus = false;
            self.notice = None;
            if self.side && !back && !item.current {
                // Return to the work pane when revisiting the session we left.
                let _ = super::super::focus(&self.home);
            }
        }
    }

    // Reserve rows for headings and hints only when the split has room.
    fn geometry(&self, height: u16) -> (u16, u16, usize) {
        if self.side {
            (2, 1, if height >= 12 { 3 } else { 2 })
        } else if height < 4 {
            (0, 0, 1)
        } else if height < 7 {
            (1, 0, 1)
        } else {
            (2, 1, 1)
        }
    }

    pub fn tick(&mut self, term: &mut Screen) -> Result<()> {
        self.tick = self.tick.wrapping_add(1);
        if self.side && !self.outputs.visible {
            self.repos.refresh(&self.workspace);
        }
        term.draw(|f| self.draw(f))?;
        if !event::poll(Duration::from_millis(250))? {
            return Ok(());
        }
        let n = self.items.len();
        if n == 0 {
            let _ = event::read()?;
            return Ok(());
        }
        if self.workers.peek.is_some() {
            let key = match event::read()? {
                Event::Key(k) if k.kind != KeyEventKind::Release => k.code,
                Event::Mouse(m) if m.kind == MouseEventKind::ScrollUp => KeyCode::Up,
                Event::Mouse(m) if m.kind == MouseEventKind::ScrollDown => KeyCode::Down,
                _ => return Ok(()),
            };
            self.worker_key(key);
            return Ok(());
        }
        let height = term.size()?.height;
        let (top, footer, step) = self.geometry(height);
        let key = match event::read()? {
            Event::Key(k) if k.kind != KeyEventKind::Release => k.code,
            Event::Mouse(m) => match m.kind {
                MouseEventKind::ScrollDown => KeyCode::Down,
                MouseEventKind::ScrollUp => KeyCode::Up,
                MouseEventKind::Down(MouseButton::Left) if self.outputs.visible => {
                    self.outputs.click(m.row, height, &self.workspace);
                    return Ok(());
                }
                MouseEventKind::Down(MouseButton::Left)
                    if (!self.side || self.repos.hidden)
                        && m.row >= top
                        && m.row + footer < height =>
                {
                    let i = self.offset + (m.row - top) as usize / step;
                    if i < n {
                        self.cursor = i;
                        self.jump(false);
                    }
                    return Ok(());
                }
                _ => return Ok(()),
            },
            _ => return Ok(()),
        };
        if self.side && key == KeyCode::Tab {
            if self.outputs.visible {
                self.outputs.visible = false;
                self.repos.hidden = false;
            } else if self.repos.hidden {
                self.outputs.visible = self.outputs.enabled;
                self.repos.hidden = false;
            } else {
                self.repos.hidden = true;
            }
            return Ok(());
        }
        if self.outputs.visible {
            if matches!(key, KeyCode::Esc | KeyCode::Char('q')) {
                self.jump(true);
            } else {
                self.outputs.key(key, &self.workspace);
            }
            return Ok(());
        }
        if self.side && !self.repos.hidden {
            if matches!(key, KeyCode::Esc | KeyCode::Char('q')) {
                self.jump(true);
            } else {
                self.repos.scroll(key, height);
            }
            return Ok(());
        }
        self.focus = true;
        if key != KeyCode::Enter && self.worker_key(key) {
            return Ok(());
        }
        match key {
            KeyCode::Down | KeyCode::Char('j') => self.cursor = (self.cursor + 1) % n,
            KeyCode::Up | KeyCode::Char('k') => self.cursor = (self.cursor + n - 1) % n,
            KeyCode::Enter => self.jump(false),
            KeyCode::Esc | KeyCode::Char('q') => self.jump(true),
            KeyCode::Char(c @ '1'..='9') => {
                let i = (c as usize) - ('1' as usize);
                if i < n {
                    self.cursor = i;
                    self.jump(false);
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn draw(&mut self, f: &mut Frame) {
        let area = f.area();
        let (w, h) = (area.width, area.height);
        if h == 0 || w < 8 || (self.side && h < 3) {
            return;
        }
        if self.outputs.visible {
            self.outputs.draw(f, &self.workspace, self.offline);
            return;
        }
        if self.side && !self.repos.hidden {
            self.repos.draw(f, &self.workspace, self.offline);
            return;
        }
        if self.workers.draw(f, w, h) {
            return;
        }
        let (top, footer, step) = self.geometry(h);
        let muted = Style::default().fg(DIM);
        let accent = bold(ACCENT);
        let now = state::now_epoch();
        let n = self.items.len();
        let title = if self.side {
            format!(" WORKSPACES  {n}")
        } else {
            format!(
                " {}   /   {} ",
                self.workspace,
                plural(
                    self.items.iter().filter(|i| i.number > 0).count(),
                    "session"
                )
            )
        };
        if top > 0 {
            text(f, 0, 0, w, &title, accent);
            let x=title.chars().count() as u16+2;
            let reserve=if w<76 {0} else if footer==0 && !self.workers.jobs.is_empty(){40}else{26};
            let width=w.saturating_sub(reserve).saturating_sub(x);
            if !self.side && width>=10 {
                let busy=self.manager.contains('·');
                let label=if busy && width<23 { "✦ Manager ●" }else{&self.manager};
                text(f,x,0,width,label, if busy{bold(BUSY)}else{muted});
            }
        }
        if top > 0 && !self.side && !self.workers.jobs.is_empty() && footer == 0 && w >= 76 {
            text(
                f,
                w - 39,
                0,
                39,
                " Tab workers  ↵ peek  z zoom  x dismiss",
                muted,
            );
        } else if top > 0 && !self.side && w >= 76 {
            let busy = self
                .items
                .iter()
                .filter(|r| r.number > 0 && r.color() == BUSY)
                .count()
                + self
                    .workers
                    .jobs
                    .iter()
                    .filter(|w| w.status == "working")
                    .count();
            let wait = self
                .items
                .iter()
                .filter(|r| r.number > 0 && r.color() == ALERT)
                .count()
                + self
                    .workers
                    .jobs
                    .iter()
                    .filter(|w| w.status == "waiting")
                    .count();
            let summary = format!("{busy} working   {wait} waiting ");
            text(
                f,
                w.saturating_sub(summary.len() as u16),
                0,
                w,
                &summary,
                if wait > 0 { bold(ALERT) } else { muted },
            );
        }
        let columns = Columns::new(w);
        if self.side {
            text(
                f,
                1,
                1,
                w,
                &"─".repeat(w.saturating_sub(2) as usize),
                Style::default().fg(LINE),
            );
        } else if top == 2 {
            columns.header(f, muted);
        }
        let visible = ((h - top - footer) as usize / step).max(1);
        self.offset = self
            .offset
            .min(self.cursor)
            .max((self.cursor + 1).saturating_sub(visible))
            .min(n.saturating_sub(visible));
        for (i, p) in self
            .items
            .iter()
            .enumerate()
            .skip(self.offset)
            .take(visible)
        {
            let y = top + ((i - self.offset) * step) as u16;
            let selected = i == self.cursor;
            if selected {
                f.render_widget(
                    Block::default().style(Style::default().bg(SELECT)),
                    Rect::new(0, y, w, (step as u16).min(h - y)),
                );
            }
            let name_style = if selected {
                bold(INK)
            } else {
                Style::default().fg(INK)
            };
            text(
                f,
                0,
                y,
                1,
                if selected {
                    "▌"
                } else if p.current {
                    "•"
                } else {
                    " "
                },
                accent,
            );
            text(
                f,
                1,
                y,
                3,
                &format!("{:>2}", i + 1),
                if p.current { accent } else { muted },
            );
            if self.side {
                text(f, 4, y, w.saturating_sub(5), &p.name, name_style);
                text(
                    f,
                    4,
                    y + 1,
                    w.saturating_sub(5),
                    &p.detail,
                    Style::default().fg(p.color()),
                );
                if step == 3 && !p.preview.is_empty() {
                    text(
                        f,
                        4,
                        y + 2,
                        w.saturating_sub(5),
                        &format!("↳ {}", p.preview),
                        muted,
                    );
                }
            } else {
                let c = &columns;
                text(f, 4, y, c.name - 5, &p.name, name_style);
                if c.tab && p.number > 0 {
                    text(f, c.name, y, 6, &format!("#{}", p.number), muted);
                }
                if c.tool {
                    text(f, c.program, y, 10, &p.program, muted);
                }
                let icon = match p.status.as_str() {
                    "working" => ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"][self.tick % 10],
                    "done" => "✓",
                    "waiting" | "error" | "stalled" => "!",
                    _ => "○",
                };
                let status = if let Some(pc) = p.percent {
                    format!("{icon} {pc}%")
                } else {
                    format!("{icon} {}", p.status)
                };
                text(f, c.status, y, 11, &status, Style::default().fg(p.color()));
                if c.age {
                    text(f, c.status + 12, y, 6, &humanize_age(p.updated), muted);
                }
                if c.recent {
                    if let Some(series) = self.history.get(&p.id) {
                        f.render_widget(
                            Paragraph::new(series.line(now)),
                            Rect::new(c.status + 19, y, 20, 1),
                        );
                    }
                }
                if c.detail < w {
                    text(f, c.detail, y, w - c.detail, &p.detail, muted);
                }
            }
        }
        if footer == 0 {
            return;
        }
        let notice = self
            .notice
            .as_ref()
            .filter(|(at, _)| at.elapsed() < Duration::from_secs(5));
        let (hint, color) = if self.offline {
            (" Reconnecting to Rex…", ALERT)
        } else if let Some((_, msg)) = notice {
            (msg.as_str(), ALERT)
        } else if self.side && self.outputs.enabled {
            (" ↑↓  ↵ open  Tab outputs", DIM)
        } else if self.side && w < 28 {
            (" ↑↓  ↵  Tab repos", DIM)
        } else if self.side {
            (" ↑↓ move  ↵ open  Tab repos", DIM)
        } else if !self.workers.jobs.is_empty() {
            (
                " ↑↓ move   Tab workers   ↵ peek   x dismiss   esc back",
                DIM,
            )
        } else {
            (" ↑↓ move   ↵ focus   1–9 jump   esc back", DIM)
        };
        text(f, 0, h - 1, w, hint, Style::default().fg(color));
        if columns.recent && !self.side && w >= 108 {
            let x = w - 54;
            for (dx, label, c) in [
                (0, "· quiet", DIM),
                (10, "▂ done", GOOD),
                (19, "▆ working", BUSY),
                (31, "█ waiting", ALERT),
            ] {
                text(f, x + dx, h - 1, 10, label, Style::default().fg(c));
            }
        }
        if n > visible && w > 53 {
            text(
                f,
                w - 12,
                h - 1,
                12,
                &format!("{}–{}/{}", self.offset + 1, self.offset + visible, n),
                muted,
            );
        }
    }
}

fn plural(n: usize, s: &str) -> String {
    format!("{n} {s}{}", if n == 1 { "" } else { "s" })
}
fn bold(c: Color) -> Style {
    Style::default().fg(c).add_modifier(Modifier::BOLD)
}
fn text(f: &mut Frame, x: u16, y: u16, width: u16, s: &str, style: Style) {
    let area = f.area();
    if x < area.width && y < area.height {
        f.render_widget(
            Paragraph::new(s).style(style),
            Rect::new(x, y, width.min(area.width - x), 1),
        );
    }
}

struct Columns {
    name: u16,
    program: u16,
    status: u16,
    detail: u16,
    tab: bool,
    tool: bool,
    age: bool,
    recent: bool,
}
impl Columns {
    fn new(w: u16) -> Self {
        let (tab, tool, age, recent) = (w >= 58, w >= 46, w >= 36, w >= 92);
        let fixed = 12 + 6 * tab as u16 + 11 * tool as u16 + 7 * age as u16 + 22 * recent as u16;
        // Reserve enough space for a workspace path once the history fits.
        let name = if recent && w >= fixed + 52 {
            (w - fixed - 28).clamp(30, 40)
        } else {
            w.saturating_sub(fixed).clamp(8, 40)
        };
        let program = name + 6 * tab as u16;
        let status = program + 11 * tool as u16;
        Self {
            name,
            program,
            status,
            detail: if name + fixed + 16 <= w {
                name + fixed
            } else {
                w
            },
            tab,
            tool,
            age,
            recent,
        }
    }
    fn header(&self, f: &mut Frame, style: Style) {
        text(f, 4, 1, self.name - 5, "SESSION", style);
        if self.tab {
            text(f, self.name, 1, 5, "TAB", style);
        }
        if self.tool {
            text(f, self.program, 1, 10, "PROGRAM", style);
        }
        text(f, self.status, 1, 10, "STATE", style);
        if self.age {
            text(f, self.status + 12, 1, 6, "AGE", style);
        }
        if self.recent {
            text(f, self.status + 19, 1, 20, "LAST 60s", style);
        }
        text(f, self.detail, 1, 24, "TASK / DIRECTORY", style);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::backend::TestBackend;

    fn row(id: &str, session: &str, window: &str, label: &str) -> Row {
        let mut row = Row {
            id: format!("block:{id}"),
            session: format!("aw-{session}"),
            window: window.into(),
            label: label.into(),
            ..Row::default()
        };
        row.extra.sid = format!("session:{session}");
        row.extra.root = row.id.clone();
        row
    }

    fn render(app: &mut App, w: u16, h: u16) -> String {
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| app.draw(f)).unwrap();
        term.backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect()
    }

    #[test]
    fn sidebar_groups_tabs_and_activity_stays_in_current_workspace() {
        let mut rows = vec![
            row("a", "aw-dev", "one", "shell"),
            row("b", "aw-dev", "two", "helper"),
            row("c", "aw-dev", "two", "shell"),
            row("d", "other", "three", "private"),
            row("e", "aw-dev", "two", super::super::SIDE),
            row("f", "aw-dev", "two", super::super::BOTTOM),
            row("g", "aw-dev", "two", "aw-popup"),
        ];
        rows[0].extra.state = "blocked".into();
        rows[0].extra.updated = "2026-12-15T20:44:02.37448+08:00".into();
        rows[0].extra.app = "codex".into();
        rows[0].title = "Check build | aw-dev".into();
        rows[2].extra.focused = true;
        let mut side = App::new(true);
        side.update(&rows, &rows[4], false);
        side.repos.hidden = true;
        let s = render(&mut side, 33, 12);
        assert!(s.contains("WORKSPACES  2"));
        assert!(s.contains("aw-dev") && s.contains("2 tabs · 1 waiting") && s.contains("other"));
        let mut bottom = App::new(false);
        bottom.update(&rows, &rows[5], false);
        assert_eq!(bottom.home, rows[2].id);
        assert_eq!(bottom.cursor, 2);
        let s = render(&mut bottom, 130, 10);
        assert!(s.contains("3 sessions") && s.contains("Check build") && s.contains("codex"));
        assert!(s.contains("! waiting") && s.contains("LAST 60s"));
        assert!(!s.contains("private") && !s.contains("aw-popup"));
        for w in [8, 16, 32, 60, 80] {
            for h in [2, 3, 4, 8] {
                render(&mut side, w, h);
                render(&mut bottom, w, h);
            }
        }
    }

    #[test]
    fn workspace_workers_expand_without_double_counting_or_creating_sessions() {
        let mut panel = App::new(false);
        panel.items.push(Item {
            id: "block:primary".into(),
            name: "Main".into(),
            number: 1,
            status: "idle".into(),
            ..Default::default()
        });
        panel.workers.jobs.push(crate::worker::Worker {
            id: "firstexample".into(),
            root: "/tmp".into(),
            title: "Review token cache".into(),
            program: "agy".into(),
            started: state::now_epoch(),
            finished: None,
            code: None,
            status: "waiting".into(),
            parent_agent: String::new(),
            parent_session: String::new(),
            parent_pane: String::new(),
            sid: "session:a".into(),
            block: "block:w".into(),
        });
        panel.workers.group_rows(&mut panel.items);
        let collapsed = render(&mut panel, 120, 9);
        assert!(collapsed.contains("1 session") && collapsed.contains("1 waiting"));
        assert!(!collapsed.contains("Review token cache"));
        assert!(panel.worker_key(KeyCode::Tab));
        let expanded = render(&mut panel, 120, 9);
        assert!(expanded.contains("Review token cache") && expanded.contains("1 waiting"));
        assert!(!expanded.contains("2 waiting"));
        panel.cursor = 2;
        assert!(panel.worker_key(KeyCode::Tab));
        assert_eq!(panel.items.len(), 2);
        assert!(panel.cursor < panel.items.len());
        for width in [8, 40, 80] {
            render(&mut panel, width, 3);
        }
    }

    #[test]
    fn history_keeps_alerts_and_leaves_unobserved_time_blank() {
        let mut history = History::default();
        history.record(90, BUSY);
        history.record(91, ALERT);
        history.record(92, DIM);
        history.record(96, GOOD);
        assert_eq!(history.line(96).to_string().trim(), "█ ▂");
        assert_eq!(history.line(156).to_string().trim(), "");
    }
}
