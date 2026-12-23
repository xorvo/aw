//! Only touch default labels or labels we still own. Full IDs survive focus changes.
use super::{atomic, Row};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    path::Path,
};

#[derive(Serialize, Deserialize, Clone, PartialEq)]
struct Label {
    original: String,
    applied: String,
}
type Labels = BTreeMap<String, Label>;

pub(super) fn sync(dir: &Path, rows: &mut [Row], enabled: bool) -> Result<()> {
    let path = dir.join("names.json");
    let mut labels: Labels = match fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes)?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Labels::new(),
        Err(e) => return Err(e.into()),
    };
    let before = labels.clone();
    apply(rows, enabled, &mut labels, |kind, sid, id, title| {
        super::super::run(&[
            kind,
            "rename",
            "-s",
            sid,
            "--timeout",
            "2s",
            "--",
            id,
            title,
        ])
        .is_ok()
    });
    if enabled && before != labels {
        for r in rows.iter().filter(|r| !r.extra.agent_title.is_empty()
            && labels.get(&r.id) != before.get(&r.id) && labels.contains_key(&r.id)) {
            if let (Some(workspace), Some(title)) = (r.session.strip_prefix("aw-"), r.conversation()) {
                let _ = crate::manager::remember_title(&r.id, workspace, r.agent(), r.extra.pid, &title);
            }
        }
    }
    if before != labels {
        atomic(&path, &serde_json::to_vec(&labels)?)?;
    }
    Ok(())
}

fn apply(
    rows: &mut [Row],
    enabled: bool,
    labels: &mut Labels,
    mut rename: impl FnMut(&str, &str, &str, &str) -> bool,
) {
    let mut seen = HashSet::new();
    let mut update =
        |kind: &str, sid: &str, id: &str, current: &str, default: bool, desired: Option<&str>| {
            if !seen.insert(id.to_owned()) {
                return None;
            }
            if labels.get(id).is_some_and(|l| l.applied != current) {
                labels.remove(id);
                return None;
            }
            if !default && !labels.contains_key(id) {
                return None;
            }
            let original = labels
                .get(id)
                .map_or(current, |l| l.original.as_str())
                .to_owned();
            let next = desired.unwrap_or(&original);
            if next == current || !rename(kind, sid, id, next) {
                return None;
            }
            let next = next.to_owned();
            if desired.is_some() {
                labels.insert(
                    id.into(),
                    Label {
                        original,
                        applied: next.clone(),
                    },
                );
            } else {
                labels.remove(id);
            }
            Some(next)
        };
    let work = |r: &Row| !r.ui() && !r.extra.root.is_empty();
    let mut tabs = BTreeMap::new();
    for i in 0..rows.len() {
        let r = &rows[i];
        if !work(r) {
            continue;
        }
        let sid = &r.extra.sid;
        let title = if enabled { r.conversation().or_else(|| {
            if r.agent().is_empty(){return None;}
            crate::manager::fallback_title(&r.id, r.session.strip_prefix("aw-")?)
        }) } else { None };
        let single = !r.extra.other
            && !rows
                .iter()
                .any(|p| p.window == r.window && p.id != r.id && work(p));
        let default = r.tab.is_empty()
            || r.window
                .get(r.window.len().saturating_sub(8)..)
                .is_some_and(|suffix| r.tab == format!("Window {suffix}"));
        if let Some(new) = update(
            "window",
            sid,
            &r.window,
            &r.tab,
            default,
            title.as_deref().filter(|_| single),
        ) {
            tabs.insert(r.window.clone(), new);
        }
        if let Some(new) = update(
            "block",
            sid,
            &r.id,
            &r.label,
            matches!(r.label.as_str(), "" | "shell"),
            title.as_deref(),
        ) {
            rows[i].label = new;
        }
    }
    for row in rows {
        if let Some(tab) = tabs.get(&row.window) {
            row.tab.clone_from(tab);
        }
    }
    labels.retain(|id, _| seen.contains(id));
}

#[cfg(test)]
mod tests {
    use super::*;
    fn row() -> Row {
        let mut r = Row {
            window: "window:12345678".into(),
            tab: "Window 12345678".into(),
            label: "shell".into(),
            id: "block:b".into(),
            command: "agy".into(),
            ..Default::default()
        };
        r.extra.root = "split:a".into();
        r.extra.agent_title = "River".into();
        r
    }
    #[test]
    fn follows_the_conversation_and_releases_split_tabs_and_shells() {
        let mut rows = vec![
            row(),
            Row {
                label: "aw-activity".into(),
                ..row()
            },
        ];
        let mut labels = Labels::new();
        let mut tick = |rows: &mut [Row]| apply(rows, true, &mut labels, |_, _, _, _| true);
        tick(&mut rows);
        assert_eq!(rows[0].label, "River");
        assert_eq!(rows[1].tab, "River");
        rows[0].extra.agent_title = "Harbor".into();
        rows.push(Row {
            id: "block:c".into(),
            command: "zsh".into(),
            ..row()
        });
        tick(&mut rows);
        assert_eq!(rows[0].name(), "Harbor");
        assert_eq!(rows[0].tab, "Window 12345678");
        rows.pop();
        tick(&mut rows);
        assert_eq!(rows[0].tab, "Harbor");
        rows[0].command = "zsh".into();
        tick(&mut rows);
        assert_eq!(rows[0].label, "shell");
        assert_eq!(rows[0].tab, "Window 12345678");
        assert!(labels.is_empty());
    }
    #[test]
    fn manual_names_survive_restart_and_changes() {
        let mut rows = [row()];
        let mut labels = Labels::new();
        apply(&mut rows, true, &mut labels, |_, _, _, _| true);
        let mut saved = serde_json::from_slice(&serde_json::to_vec(&labels).unwrap()).unwrap();
        rows[0].label = "User".into();
        rows[0].extra.agent_title = "Changed".into();
        apply(&mut rows, true, &mut saved, |kind, _, _, _| {
            assert_eq!(kind, "window");
            true
        });
        assert_eq!(rows[0].tab, "Changed");
        assert_eq!(rows[0].name(), "User");
        rows[0].tab = "Window Research".into();
        apply(&mut rows, false, &mut saved, |_, _, _, _| panic!());
        assert!(saved.is_empty());
    }
    #[test]
    fn ignore_spinner_status_text_and_reserved_labels() {
        let mut r = row();
        r.extra.agent_title.clear();
        r.extra.message = "completion".into();
        assert_eq!(r.conversation(), None);
        r.command = "codex".into();
        r.title = "⠋ Search | repo".into();
        assert_eq!(r.conversation().unwrap(), "Search");
        r.extra.agent_title = "aw-activity".into();
        assert!(r.conversation().is_none());
        let mut labels = Labels::new();
        apply(&mut [row()], true, &mut labels, |_, _, _, _| false);
        assert!(labels.is_empty());
    }
}
