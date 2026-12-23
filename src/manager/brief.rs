use super::*;
use serde_json::Value;
pub(super) struct Snapshot {
    pub name: String,
    pub book: Book,
    pub jobs: Vec<worker::Worker>,
    pub outputs: Vec<crate::output::Item>,
}
pub(super) fn age(t: u64) -> String {
    let s = now().saturating_sub(t);
    if t == 0 {
        "unknown".into()
    } else if s < 60 {
        format!("{s}s")
    } else if s < 3600 {
        format!("{}m", s / 60)
    } else if s < 86400 {
        format!("{}h", s / 3600)
    } else {
        format!("{}d", s / 86400)
    }
}
pub(super) fn snapshot(root: &Path) -> Result<Snapshot> {
    let n = name(root)?;
    let outputs = crate::output::Store::workspace(n)?.read()?;
    library::import(root, &outputs)?;
    let mut book = read(root)?;
    let live = if crate::mux::use_rex() {
        rex::organize::inspect(n).ok()
    } else {
        None
    };
    let jobs = worker::list(root)?;

    for e in book.entries.values_mut() {
        if let Some(job) = jobs.iter().find(|w| w.id == e.worker && w.code.is_none()) {
            e.live = "background".into();
            e.state = job.status.clone();
        } else if let Some(l) = &live {
            l.annotate(e);
        } else {
            e.live = if e.archived { "archived" } else { "unknown" }.into();
        }
        e.outputs = outputs
            .iter()
            .filter(|o| o.agent == e.agent && o.session == e.session)
            .take(10)
            .map(|o| clip(&o.title, 90))
            .collect();
    }
    Ok(Snapshot {
        name: n.into(),
        book,
        jobs,
        outputs,
    })
}
fn terms(q: &str) -> Vec<String> {
    let lower = q.to_lowercase();
    lower
        .split(|c: char| !c.is_alphanumeric())
        .filter(|x| {
            !x.is_empty()
                && !matches!(
                    *x,
                    "i" | "a"
                        | "is"
                        | "and"
                        | "for"
                        | "can"
                        | "you"
                        | "we"
                        | "that"
                        | "about"
                        | "the"
                        | "this"
                        | "on"
                        | "of"
                        | "to"
                        | "my"
                        | "me"
                        | "what"
                        | "which"
                        | "how"
                        | "why"
                        | "did"
                        | "do"
                        | "in"
                        | "again"
                        | "are"
                        | "where"
                        | "with"
                        | "was"
                        | "session"
                        | "sessions"
                        | "conversation"
                        | "find"
                        | "search"
                        | "please"
                        | "it"
                        | "when"
                        | "happened"
                        | "tell"
                        | "show"
                        | "reopen"
                        | "resume"
                        | "working"
                        | "work"
                        | "last"
                        | "from"
                        | "have"
                )
        })
        .map(String::from)
        .collect()
}
impl Snapshot {
    pub fn matches(&self, q: &str) -> Vec<&Entry> {
        let terms = terms(q);
        let mut sorted: Vec<_> = self
            .book
            .entries
            .values()
            .filter_map(|e| {
                let text = e.text().to_lowercase();
                let score = terms.iter().filter(|t| text.contains(t.as_str())).count();
                (terms.is_empty() || score > 0)
                    .then_some((std::cmp::Reverse((score, e.pinned, e.updated)), e))
            })
            .collect();
        sorted.sort_by_key(|t| t.0);
        sorted.into_iter().map(|(_, e)| e).collect()
    }
    pub fn detail(&self, e: &Entry) -> Value {
        json!({"workspace":self.name,"id":e.id,"agent":e.agent,"session":e.session,"title":e.title,"summary":e.summary,"state":e.state,"location":e.live,"cwd":e.cwd,"updated":e.updated,"pinned":e.pinned,"snoozed_until":e.snoozed,"outputs":e.outputs,"worker":e.worker,
            "events":self.book.events.iter().rev().filter(|(_,id,_)|id==&e.id).take(12).collect::<Vec<_>>()})
    }
    pub fn brief(&self) -> String {
        let mut groups: [Vec<String>; 5] = Default::default();
        let since = self.book.seen;
        for e in self.matches("") {
            if e.archived || e.snoozed > now() || self.jobs.iter().any(|w| w.id == e.worker) {
                continue;
            }
            let section = match e.state.as_str() {
                "waiting" if e.live != "saved" => 0,
                "working" | "opening" if e.live != "saved" => 2,
                "done" if e.updated > since => 1,
                _ if e.updated > since => 3,
                _ => 5,
            };
            if section < 5 {
                let mut msg = e.label();
                if !e.summary.is_empty() && e.summary != e.title {
                    msg.push_str(&format!("\n     {}", clip(&e.summary, 128)));
                }
                groups[section].push(msg);
            }
            if e.live == "open"
                && !e.pinned
                && matches!(e.state.as_str(), "done" | "idle")
                && now().saturating_sub(e.updated) >= 14400
                && !self
                    .jobs
                    .iter()
                    .any(|w| w.code.is_none() && w.parent_session == e.session)
            {
                groups[4].push(format!("{} · :park {}", e.title, e.id));
            }
        }
        for w in &self.jobs {
            let section = match w.status.as_str() {
                "waiting" => 0,
                "working" => 2,
                "error" if w.finished.unwrap_or_default() > since => 0,
                _ if w.finished.unwrap_or_default() > since => 1,
                _ => continue,
            };
            groups[section].push(format!(
                "{}  {} · {} · {}",
                w.id,
                clip(&w.title, 80),
                w.program,
                w.status
            ));
        }
        for o in self.outputs.iter().filter(|o| o.at > since) {
            groups[1].push(format!(
                "↗ {} · {} · {}",
                clip(&o.title, 90),
                o.kind,
                age(o.at)
            ));
        }
        let mut lines = vec![if since > 0 {
            format!("Since review · {} ago", age(since))
        } else {
            "First briefing · recent work".into()
        }];
        for (label, g) in [
            "Needs attention",
            "Ready for review",
            "In progress",
            "Recent conversations",
            "Consider parking",
        ]
        .iter()
        .zip(groups)
        {
            if g.is_empty() {
                continue;
            }
            let count = g.len();
            lines.push(format!("\n{label}  {count}"));
            lines.extend(g.into_iter().take(10).map(|line| format!("  {line}")));
            if count > 10 {
                lines.push(format!("  + {} more · see Library", count - 10));
            }
        }
        if lines.len() == 1 {
            lines.push("No new activity. Search the library for earlier work.".into());
        }
        lines.join("\n")
    }
    pub fn answer(&self, q: &str) -> String {
        let key = q.to_lowercase();
        if key.contains("remember") || key.contains("notes") {
            return if self.book.notes.is_empty() {
                "No workspace notes yet. Use :note followed by a decision.".into()
            } else {
                self.book.notes.join("\n")
            };
        }
        if [
            "attention",
            "waiting",
            "blocked",
            "blocker",
            "focus",
            "catch up",
            "catchup",
            "priorit",
            "in progress",
            "summary",
            "brief",
            "unfinished",
        ]
        .iter()
        .any(|term| key.contains(term))
        {
            return self.brief();
        }
        if key.contains("background") || key.contains("worker") {
            return if self.jobs.is_empty() {
                "No recent workers.".into()
            } else {
                self.jobs
                    .iter()
                    .map(|w| format!("{} · {} · {}", w.id, w.title, w.status))
                    .collect::<Vec<_>>()
                    .join("\n")
            };
        }
        let mut rows = self.matches(q);
        if key.contains("parked") {
            rows = self.matches("");
            rows.retain(|e| e.live == "parked");
        }
        if key.contains("pinned") {
            rows = self.matches("");
            rows.retain(|e| e.pinned);
        }
        let keywords = terms(q);
        let mut parts: Vec<_> = self
            .book
            .notes
            .iter()
            .filter(|note| keywords.iter().any(|k| note.to_lowercase().contains(k)))
            .map(|note| format!("Note · {note}"))
            .collect();
        for e in rows.into_iter().take(6) {
            let mut msg = e.label();
            if !e.summary.is_empty() {
                msg.push_str(&format!("\n  {}", e.summary));
            }
            if !e.outputs.is_empty() {
                msg.push_str(&format!("\n  ↗ {}", e.outputs.join(" · ")));
            }
            parts.push(msg);
        }
        if parts.is_empty() {
            "I couldn't match a saved conversation. Try a project keyword, or ask what needs attention.".into()
        } else {
            format!(
                "{}\n\nUse :resume ID to open a conversation.",
                parts.join("\n\n")
            )
        }
    }
}
