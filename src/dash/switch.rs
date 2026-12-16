//! `aw switch --json` supplies recent jump targets to the Hammerspoon menu.

use anyhow::Result;
use serde::Serialize;

use super::render::{humanize_age, shown_label};
use super::state::{now_epoch, PaneState, Snapshot, Status};

const WINDOW_SECS: u64 = 86_400;

fn stale(p: &PaneState, now: u64) -> bool {
    // A live Rex task can remain working or blocked for days without a heartbeat.
    if p.native_activity && matches!(p.status, Status::Working | Status::Waiting) {
        return false;
    }
    p.last_activity == 0 || now.saturating_sub(p.last_activity) >= WINDOW_SECS
}

/// Offer one lead per group. The dashboard still shows the helpers.
fn active_panes(entries: &[PaneState], now: u64) -> Vec<&PaneState> {
    let mut out: Vec<_> = entries
        .iter()
        .filter(|p| !p.parked && p.agent_known && p.is_lead() && !stale(p, now))
        .collect();
    out.sort_by_key(|p| (std::cmp::Reverse(p.last_activity), &p.pane_id));
    out
}

/// Explicit menu fields keep the JSON stable when dashboard state changes.
#[derive(Serialize)]
struct Entry<'a> {
    pane_id: &'a str,
    session: &'a str,
    workspace: &'a str,
    agent: &'a str,
    name: &'a str,
    status: Status,
    last_activity: u64,
    age_secs: u64,
    age: String,
    shown: &'static str,
    spawned: usize,
}

pub fn cmd_json() -> Result<()> {
    let snap = Snapshot::load()?;
    let now = now_epoch();
    let rows: Vec<_> = active_panes(&snap.entries, now)
        .into_iter()
        .map(|p| Entry {
            pane_id: &p.pane_id,
            session: &p.session,
            workspace: &p.workspace,
            agent: &p.agent,
            name: if p.label.is_empty() {
                &p.agent
            } else {
                &p.label
            },
            status: p.status,
            last_activity: p.last_activity,
            age_secs: now.saturating_sub(p.last_activity),
            age: humanize_age(p.last_activity),
            shown: shown_label(p.shown(now)),
            spawned: p.spawned,
        })
        .collect();
    println!("{}", serde_json::to_string_pretty(&rows)?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dash::render::Shown;

    fn now() -> u64 {
        1_800_000_000
    }

    fn pane(id: &str, ws: &str, agent: &str, age_secs: u64, status: Status) -> PaneState {
        let mut pane = PaneState::new(id, agent);
        pane.workspace = ws.into();
        pane.last_activity = now() - age_secs;
        pane.status = status;
        pane
    }

    #[test]
    fn active_panes_keeps_recent_sorted_newest_first() {
        let entries = vec![
            pane("%1", "alpha", "claude", 7200, Status::Idle),
            pane("%2", "beta", "codex", 60, Status::Working),
            pane("%3", "gamma", "claude", 90_000, Status::Idle), // > 24h
        ];
        let out = active_panes(&entries, now());
        let ids: Vec<&str> = out.iter().map(|p| p.pane_id.as_str()).collect();
        assert_eq!(ids, vec!["%2", "%1"], "stale pane must drop out");
    }

    #[test]
    fn active_panes_drops_parked_shells_and_panes_that_never_reported() {
        let mut parked = pane("%1", "alpha", "claude", 60, Status::Idle);
        parked.parked = true;
        // No hook has ever fired here, so there is no activity to go on.
        let mut silent = pane("%2", "beta", "claude", 0, Status::Idle);
        silent.last_activity = 0;
        // A plain shell: no agent, so nothing to jump to.
        let mut shell = pane("%4", "delta", "zsh", 0, Status::Idle);
        shell.last_activity = 0;
        shell.agent_known = false; // label-derived, not a real agent
        let fresh = pane("%3", "gamma", "claude", 60, Status::Idle);
        let entries = [parked, silent, shell, fresh];
        let out = active_panes(&entries, now());
        let ids: Vec<&str> = out.iter().map(|p| p.pane_id.as_str()).collect();
        assert_eq!(ids, vec!["%3"], "only the pane with real recent activity");
    }

    #[test]
    fn spawned_panes_are_hidden_and_counted_on_their_lead() {
        // Grouping comes from the tmux window, so seed that and let
        // `assign_group_leads` derive both the lead and its count.
        let mut all: Vec<PaneState> = ["%35", "%44", "%45", "%46"]
            .iter()
            .map(|id| {
                let mut p = pane(id, "video-editing", "claude", 60, Status::Working);
                p.window_id = "@27".into();
                p
            })
            .collect();
        all[0].status = Status::Waiting;
        crate::dash::state::assign_group_leads(&mut all);

        let listed = active_panes(&all, now());
        assert_eq!(listed.len(), 1, "only the lead is a jump target");
        assert_eq!(listed[0].pane_id, "%35");
        assert_eq!(listed[0].spawned, 3, "the lead carries the count");
        assert!(
            all[1..].iter().all(|k| k.spawned == 0),
            "a helper counts nothing"
        );
    }

    #[test]
    fn a_stalled_lead_is_still_offered() {
        // Stalled is not a reason to hide a session — it is a reason to look.
        let mut p = pane("%44", "video-editing", "claude", 60, Status::Working);
        p.lead_pane = "%44".into();
        p.last_activity = now() - crate::dash::render::STALE_WORKING_AFTER - 60;
        let entries = [p];
        let out = active_panes(&entries, now());
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].shown(now()), Shown::Stalled);
    }

    /// A restored session has no activity until somebody types in it, and is
    /// deliberately not offered until then. Asked for explicitly: rare, and
    /// cheaper to lose than to special-case.
    #[test]
    fn a_pane_that_never_reported_activity_is_not_offered() {
        let mut silent = pane("%17", "video-editing", "claude", 0, Status::Idle);
        silent.last_activity = 0;
        assert!(active_panes(&[silent], now()).is_empty());
    }

    #[test]
    fn stale_counts_unknown_age_as_outside_the_window() {
        let n = now();
        let mut never = pane("%1", "a", "claude", 0, Status::Idle);
        never.last_activity = 0;
        assert!(
            stale(&never, n),
            "no recorded activity is out of the window"
        );
        let old = pane("%2", "a", "claude", WINDOW_SECS + 60, Status::Idle);
        assert!(stale(&old, n));
        let recent = pane("%3", "a", "claude", 60, Status::Idle);
        assert!(!stale(&recent, n));
    }

    #[test]
    fn active_panes_breaks_ties_on_pane_id() {
        let a = pane("%9", "alpha", "claude", 60, Status::Idle);
        let b = pane("%2", "beta", "claude", 60, Status::Idle);
        let entries = [a, b];
        let out = active_panes(&entries, now());
        let ids: Vec<&str> = out.iter().map(|p| p.pane_id.as_str()).collect();
        assert_eq!(ids, vec!["%2", "%9"]);
    }
}
