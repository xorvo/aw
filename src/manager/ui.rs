//! Ratatui manager, shared by the overlay, a pinned tab and ordinary terminals.
//! Only user input in the command line is parsed as an action.
use super::*;
use crossterm::{
    event::{
        self, DisableBracketedPaste, EnableBracketedPaste, Event, KeyCode, KeyEventKind,
        KeyModifiers,
    },
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use ratatui::{
    backend::CrosstermBackend,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Paragraph, Wrap},
    Frame, Terminal,
};
use std::{
    io::stdout,
    sync::mpsc,
    time::{Duration, Instant},
};

const TEAL: Color = Color::Rgb(80, 187, 173);
const MUTED: Color = Color::Rgb(136, 150, 172);
const BLUE: Color = Color::Rgb(104, 159, 234);
const GOLD: Color = Color::Rgb(226, 160, 75);
fn bold(c: Color) -> Style {
    Style::default().fg(c).add_modifier(Modifier::BOLD)
}
const HELP: &str = "Tab  Briefing / Library / Chat     ↑↓  Scroll or select     Esc  Back
Ctrl+G  Ask Manager for a prioritized catch-up with your input empty
Library: type to filter, Enter to resume, Ctrl+P to pin, Ctrl+K to park
:seen                  Mark the briefing reviewed
:note TEXT             Remember a workspace decision
:rename ID TITLE       Set a lasting conversation name
:pin ID   :unpin ID    Protect a conversation from parking
:park ID   :resume ID  Put away or bring back a conversation
:snooze ID             Defer for one hour
:archive ID            File a closed conversation
:tab codex TASK        Delegate to a new tab (codex, claude, agy)
:bg agy TASK           Delegate to an interactive background worker
:pin-manager           Keep Manager in the first tab
:unpin-manager         Stop reopening it
Controls run only when you enter them. Questions never trigger actions.";

struct App {
    snap: brief::Snapshot,
    tab: usize,
    input: String,
    notice: String,
    scroll: u16,
    selected: usize,
    pending: Option<mpsc::Receiver<Result<String>>>,
    question: String,
    help: bool,
    loaded: u64,
    agent: advisor::Agent,
    provider: String,
}
impl App {
    fn new(root: &Path, agent: advisor::Agent) -> Result<Self> {
        let loaded = now();
        Ok(Self {
            snap: snapshot(root)?,
            tab: 0,
            input: String::new(),
            notice: String::new(),
            scroll: 0,
            selected: 0,
            pending: None,
            question: String::new(),
            help: false,
            loaded,
            provider: agent.label(),
            agent,
        })
    }
    fn check_agent(&self) -> Result<()> {
        ensure!(
            self.agent == advisor::configured()?,
            "Manager configuration changed. Reopen AW Manager"
        );
        Ok(())
    }
    fn refresh(&mut self, root: &Path) -> Result<()> {
        let loaded = now();
        let key = (self.tab == 1)
            .then(|| {
                self.snap
                    .matches(&self.input)
                    .get(self.selected)
                    .map(|e| e.id.clone())
            })
            .flatten();
        self.snap = snapshot(root)?;
        if let Some(id) = key {
            self.selected = self
                .snap
                .matches(&self.input)
                .iter()
                .position(|e| e.id == id)
                .unwrap_or(0);
        }
        self.loaded = loaded;
        Ok(())
    }
    fn draw(&self, f: &mut Frame) {
        let a = f.area();
        let (w, h) = (a.width, a.height);
        if h < 8 || w < 32 {
            f.render_widget(Paragraph::new("Enlarge the manager · Esc to exit"), a);
            return;
        }
        let row = |y| Rect::new(2, y, w - 4, 1);
        let state = if self.pending.is_some() {
            "● Thinking"
        } else {
            &self.provider
        };
        f.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled("✦  Manager  ", bold(TEAL)),
                Span::styled(format!("{}    ", self.snap.name), bold(BLUE)),
                Span::styled(
                    state,
                    Style::default().fg(if self.pending.is_some() { GOLD } else { MUTED }),
                ),
            ])),
            row(0),
        );
        let tabs = ["Briefing", "Library", "Chat"]
            .iter()
            .enumerate()
            .map(|(i, t)| {
                Span::styled(
                    format!(" {t}  "),
                    if i == self.tab {
                        Style::default()
                            .bg(TEAL)
                            .fg(Color::Black)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(MUTED)
                    },
                )
            })
            .collect::<Vec<_>>();
        f.render_widget(Paragraph::new(Line::from(tabs)), row(2));
        let body = Rect::new(2, 4, w - 4, h - 7);
        if self.help {
            f.render_widget(
                Paragraph::new(HELP)
                    .wrap(Wrap { trim: false })
                    .scroll((self.scroll, 0)),
                body,
            );
        } else if self.tab == 1 {
            let rows = self.snap.matches(&self.input);
            if rows.is_empty() {
                f.render_widget(Paragraph::new("No matching conversations yet."), body);
            }
            let visible = usize::from(body.height.saturating_sub(3)).max(1);
            let start = (self.selected + 1).saturating_sub(visible);
            for (i, e) in rows.iter().enumerate().skip(start).take(visible) {
                let style = if i == self.selected {
                    Style::default().bg(Color::Rgb(43, 67, 81)).fg(Color::White)
                } else {
                    Style::default()
                };
                f.render_widget(
                    Paragraph::new(format!(
                        " {}  {}  {}",
                        if i == self.selected { "›" } else { " " },
                        e.label(),
                        e.state
                    ))
                    .style(style),
                    row(body.y + (i - start) as u16),
                );
            }
            if let Some(e) = rows.get(self.selected).filter(|_| body.height >= 4) {
                f.render_widget(
                    Paragraph::new(clip(&e.summary, 200))
                        .style(Style::default().fg(MUTED))
                        .wrap(Wrap { trim: true }),
                    Rect::new(body.x, h - 5, body.width, 2),
                );
            }
        } else {
            let mut lines = vec![];
            if self.tab == 0 {
                for l in self.snap.brief().lines() {
                    let style = if l == "Needs attention" || l.starts_with("Needs attention ") {
                        bold(GOLD)
                    } else if l.starts_with("  ") {
                        Style::default()
                    } else {
                        bold(TEAL)
                    };
                    lines.push(Line::styled(l.to_string(), style));
                }
            } else {
                if self.snap.book.agent_chat.is_empty() && self.pending.is_none() {
                    lines.push(Line::styled(
                        "Ask what needs attention, or find a conversation by topic.",
                        bold(TEAL),
                    ));
                }
                for (q, a) in &self.snap.book.agent_chat {
                    lines.push(Line::styled(format!("You   {q}"), bold(BLUE)));
                    lines.push(Line::styled("Manager", bold(TEAL)));
                    lines.extend(a.lines().map(|s| Line::raw(s.to_string())));
                    lines.push(Line::raw(""));
                }
                if self.pending.is_some() {
                    lines.push(Line::styled(format!("You   {}", self.question), bold(BLUE)));
                    lines.push(Line::styled("Manager   Thinking…", bold(GOLD)));
                }
                if !self.snap.book.notes.is_empty() && self.snap.book.agent_chat.is_empty() {
                    for note in &self.snap.book.notes {
                        lines.push(Line::raw(format!("• {note}")));
                    }
                }
            }
            let height: usize = lines
                .iter()
                .map(|l| l.width().max(1).div_ceil(body.width as usize))
                .sum();
            let bottom = height
                .saturating_sub(body.height as usize)
                .min(u16::MAX as usize) as u16;
            let first = if self.tab == 2 {
                bottom.saturating_sub(self.scroll)
            } else {
                self.scroll.min(bottom)
            };
            f.render_widget(
                Paragraph::new(lines)
                    .wrap(Wrap { trim: false })
                    .scroll((first, 0)),
                body,
            );
        }
        let prompt = if self.tab == 1 { "Find  " } else { "› " };
        let mut tail = self.input.as_str();
        while Span::raw(tail).width() + prompt.len() + 1 > usize::from(w - 4) {
            tail = &tail[tail.chars().next().unwrap().len_utf8()..];
        }
        let line = if tail.is_empty() && self.tab != 1 {
            Line::from(vec![
                Span::styled(prompt, bold(TEAL)),
                Span::styled("Ask a question or type :help", Style::default().fg(MUTED)),
            ])
        } else {
            Line::from(vec![Span::styled(prompt, bold(TEAL)), Span::raw(tail)])
        };
        f.render_widget(Paragraph::new(line), row(h - 2));
        f.set_cursor_position((
            2 + Span::raw(prompt).width() as u16 + Span::raw(tail).width() as u16,
            h - 2,
        ));
        let help = if !self.notice.is_empty() {
            self.notice.as_str()
        } else if self.tab == 1 {
            "↑↓ select   ↵ resume   ^P pin   ^K park   Tab chat   Esc back"
        } else {
            "^G catch up   Tab switch   ↑↓ scroll   :seen reviewed   :help   Esc close"
        };
        f.render_widget(
            Paragraph::new(help).style(Style::default().fg(if self.notice.is_empty() {
                MUTED
            } else {
                GOLD
            })),
            row(h - 1),
        );
    }
    fn submit(&mut self, root: &Path) -> Result<()> {
        if self.tab == 1 {
            let rows = self.snap.matches(&self.input);
            let e = rows.get(self.selected).context("select a conversation")?;
            self.notice = resume_in(root, &e.id)?;
            return Ok(());
        }
        ensure!(
            self.pending.is_none() || self.input.trim_start().starts_with(':'),
            "already thinking"
        );
        let raw = std::mem::take(&mut self.input);
        let q = raw.trim();
        if q.is_empty() {
            return Ok(());
        }
        if let Some(action) = q.strip_prefix(':') {
            let (cmd, args) = action.split_once(' ').unwrap_or((action, ""));
            let (id, value) = args.trim().split_once(' ').unwrap_or((args.trim(), ""));
            self.notice = match cmd {
                "help" => {
                    self.help = true;
                    self.scroll = 0;
                    String::new()
                }
                "seen" => {
                    mark(root, self.loaded)?;
                    "Briefing reviewed".into()
                }
                "note" => {
                    ensure!(!args.trim().is_empty(), "enter a note");
                    edit(root, |b| {
                        b.notes.push(clip(args, 320));
                        b.notes.drain(..b.notes.len().saturating_sub(48));
                        Ok(())
                    })?;
                    "Saved workspace note".into()
                }
                "pin-manager" => {
                    pin(root, true)?;
                    "Manager pinned".into()
                }
                "unpin-manager" => {
                    edit(root, |b| {
                        b.manager_tab.clear();
                        Ok(())
                    })?;
                    "Manager unpinned".into()
                }
                "tab" | "bg" => launch(root, id, value, cmd == "bg")?,
                "resume" => resume_in(root, id)?,
                "snooze" => change(root, cmd, id, "60")?,
                "pin" | "unpin" | "archive" | "rename" | "park" => change(root, cmd, id, value)?,
                _ => bail!("unknown command · :help"),
            };
            self.refresh(root)?;
        } else {
            self.tab = 2;
            self.scroll = 0;
            let (tx, rx) = mpsc::channel();
            self.pending = Some(rx);
            let root = root.to_owned();
            let q = q.to_owned();
            self.question.clone_from(&q);
            let agent = self.agent.clone();
            std::thread::spawn(move || {
                let _ = tx.send(advisor::answer(&root, &q, &agent));
            });
        }
        Ok(())
    }
    fn key(&mut self, root: &Path, key: event::KeyEvent) -> Result<bool> {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        self.notice.clear();
        match key.code {
            KeyCode::Char('g') if ctrl && self.input.is_empty() && self.tab != 1 && !self.help => {
                self.check_agent()?;
                ensure!(self.pending.is_none(), "already thinking");
                self.input = CATCHUP.into();
                self.submit(root)?;
            }
            KeyCode::Char('c') if ctrl => return Ok(false),
            KeyCode::Esc if self.help => {
                self.help = false;
                self.scroll = 0;
            }
            KeyCode::Esc if !self.input.is_empty() => self.input.clear(),
            KeyCode::Esc if self.tab != 0 => {
                self.tab = 0;
                self.scroll = 0;
            }
            KeyCode::Esc => return Ok(false),
            KeyCode::Tab | KeyCode::BackTab => {
                self.tab = (self.tab + if key.code == KeyCode::Tab { 1 } else { 2 }) % 3;
                self.input.clear();
                self.help = false;
                self.scroll = 0;
                self.selected = 0;
            }
            KeyCode::Up | KeyCode::Down if self.tab == 1 && !self.help => {
                self.selected = if key.code == KeyCode::Up {
                    self.selected.saturating_sub(1)
                } else {
                    (self.selected + 1).min(self.snap.matches(&self.input).len().saturating_sub(1))
                };
            }
            KeyCode::Up | KeyCode::Down | KeyCode::PageUp | KeyCode::PageDown => {
                let delta = if matches!(key.code, KeyCode::Up | KeyCode::Down) {
                    1
                } else {
                    8
                };
                if matches!(key.code, KeyCode::Up | KeyCode::PageUp)
                    == (self.tab == 2 && !self.help)
                {
                    self.scroll = self.scroll.saturating_add(delta);
                } else {
                    self.scroll = self.scroll.saturating_sub(delta);
                }
            }
            KeyCode::Char(c @ ('p' | 'k')) if ctrl && self.tab == 1 => {
                let rows = self.snap.matches(&self.input);
                let e = rows.get(self.selected).context("select a conversation")?;
                let cmd = if c == 'k' {
                    "park"
                } else if e.pinned {
                    "unpin"
                } else {
                    "pin"
                };
                self.notice = change(root, cmd, &e.id, "")?;
                self.refresh(root)?;
            }
            KeyCode::Enter => {
                self.help = false;
                self.submit(root)?;
            }
            KeyCode::Backspace => {
                self.input.pop();
                self.selected = 0;
            }
            KeyCode::Char(c) if !ctrl && self.input.len() < 4096 => {
                self.input.push(c);
                self.selected = 0;
            }
            _ => {}
        }
        Ok(true)
    }
}
struct Restore;
impl Drop for Restore {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
        let _ = execute!(
            stdout(),
            DisableBracketedPaste,
            LeaveAlternateScreen,
            crossterm::cursor::Show
        );
    }
}
pub(super) fn run(root: &Path, agent: advisor::Agent) -> Result<()> {
    let mut app = App::new(root, agent)?;
    enable_raw_mode()?;
    let _restore = Restore;
    execute!(stdout(), EnterAlternateScreen, EnableBracketedPaste)?;
    let mut term = Terminal::new(CrosstermBackend::new(stdout()))?;
    let mut tick = Instant::now();
    loop {
        if let Some(result) = app.pending.as_ref().and_then(|rx| rx.try_recv().ok()) {
            app.pending = None;
            if let Err(e) = result {
                app.notice = clip(&format!("Question failed · {e}"), 160);
                if app.tab == 2 && app.input.is_empty() {
                    app.input = std::mem::take(&mut app.question);
                }
            }
            app.question.clear();
            app.refresh(root)?;
        }
        if tick.elapsed() > Duration::from_secs(6) {
            app.check_agent()?;
            if let Err(e) = app.refresh(root) {
                app.notice = clip(&e.to_string(), 160);
            }
            tick = Instant::now();
        }
        term.draw(|f| app.draw(f))?;
        if !event::poll(Duration::from_millis(200))? {
            continue;
        }
        match event::read()? {
            Event::Key(k) if k.kind != KeyEventKind::Release => {
                if k.code == KeyCode::Enter {
                    app.check_agent()?;
                }
                match app.key(root, k) {
                    Ok(false) => break,
                    Ok(true) => {}
                    Err(e) => app.notice = clip(&e.to_string(), 160),
                }
            }
            Event::Paste(text) => {
                app.input
                    .push_str(&clip(&text, 4096usize.saturating_sub(app.input.len())));
                app.selected = 0;
            }
            _ => {}
        }
    }
    Ok(())
}
