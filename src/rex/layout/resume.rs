//! Directly launched panels can share macOS login's foreground process group.
//! Report the actual owner to Rex and recover empty login shells on older servers.
use super::{dash, enabled, managed, Paths, Row, Session, BOTTOM, SIDE};
use base64::{engine::general_purpose::STANDARD, Engine};
use sha2::{Digest, Sha256};
use std::io::{IsTerminal, Write};

fn sequence(exe: &str, kind: &str, token: &str, pid: u32, time: u64) -> Option<String> {
    if !matches!(kind, SIDE | BOTTOM)
        || !(22..=64).contains(&token.len())
        || !token
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
    {
        return None;
    }
    let argv = [exe, "_rex-panel", kind]
        .map(|arg| STANDARD.encode(arg))
        .join(",");
    let body = format!("pid={pid}:time={time}:argv={argv}");
    let mac = Sha256::new()
        .chain_update(&body)
        .chain_update(b":")
        .chain_update(token)
        .finalize();
    Some(format!("\x1b]7577;{body}:mac={mac:x}\x1b\\"))
}

pub(super) fn report(kind: &str) {
    let stdout = std::io::stdout();
    if !stdout.is_terminal() {
        return;
    }
    let (Ok(token), Ok(exe)) = (std::env::var("OSC7577_TOKEN"), crate::install::aw_path()) else {
        return;
    };
    if let Some(osc) = exe.to_str().and_then(|path| {
        sequence(
            path,
            kind,
            &token,
            std::process::id(),
            dash::state::now_epoch(),
        )
    }) {
        let mut out = stdout.lock();
        let _ = out.write_all(osc.as_bytes()).and_then(|_| out.flush());
    }
}

/// Consult the server only for cached panels. Never replace a work shell
/// because of a stale cache, a renamed block, or an unrelated session.
pub(crate) fn restored_panel() -> Option<&'static str> {
    let id = super::super::current_pane()?;
    if !enabled() {
        return None;
    }
    let path = dash::state_root().ok()?.join("layout.json");
    let rows: Vec<Row> = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    let saved = rows.iter().find(|r| r.id == id)?;
    let kind = match saved.label.as_str() {
        SIDE => SIDE,
        BOTTOM => BOTTOM,
        _ => return None,
    };
    let live = super::super::query(&[
        "--autostart=false",
        "--timeout",
        "2s",
        "session",
        "inspect",
        &id,
        "--json",
    ])
    .ok()?;
    let session: Session = serde_json::from_value(live.clone()).ok()?;
    if session.session_id != saved.extra.sid
        || session.label != saved.session
        || !managed(&session, &Paths::from_env().ok()?)
    {
        return None;
    }
    for window in live["windows"].as_array()? {
        for layer in window["layers"].as_array()? {
            if layer["kind"] == "tiled"
                && layer["blocks"]
                    .as_array()?
                    .iter()
                    .any(|b| b["block_id"] == id && b["label"] == kind)
            {
                return Some(kind);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_report_the_panel_command_and_never_the_token() {
        let token = "sample-token-1234567890";
        let report = sequence("/Test Path/aw", BOTTOM, token, 321, 1700000000).unwrap();
        assert_eq!(report, "\x1b]7577;pid=321:time=1700000000:argv=L1Rlc3QgUGF0aC9hdw==,X3JleC1wYW5lbA==,YXctYWN0aXZpdHk=:mac=99c1eadc8aa69bf64db398a525c41aacf693aa56dcf1180d9e0cdb5f37ae036d\x1b\\");
        assert!(!report.contains(token));
        assert!(sequence("aw", "shell", token, 1, 1).is_none());
        assert!(sequence("aw", SIDE, "", 1, 1).is_none());
    }
}
