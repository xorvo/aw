mod common;

use common::{aw_bin, sandbox_env, TestEnv};
use serde_json::json;
use std::{fs, os::unix::fs::PermissionsExt, process::Command};

#[test]
fn only_the_requested_live_conversation_can_be_focused() {
    let env = TestEnv::new();
    for (name, body) in [
        (
            "rex",
            r#"case "$1" in
api) echo '{"results":[{"status":"resolved","target":{"session_id":"session:1","window_id":"window:2","block_id":"block:3"}}]}' ;;
ls) echo '{"sessions":[{"session_id":"session:1","label":"aw-demo"}]}' ;;
client) echo '{"clients":[{"client_id":"client:4","info":{"kind":"app"}}]}' ;;
focus|-C) echo "$*" >> "$HOME/actions" ;;
*) exit 1 ;;
esac"#,
        ),
        ("cheers", r#"printf '%s\n' "$@""#),
        ("open", "exit 0"),
    ] {
        let bin = env.fake_bin.join(name);
        fs::write(&bin, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(bin, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let path = env.state_dir.join("rex/panes");
    fs::create_dir_all(&path).unwrap();
    let record = path.join("block:3.json");
    let stamp = |id: &str| {
        fs::write(&record,json!({
        "schema_version":1,"pane_id":"block:3","agent":"codex","session":"aw-demo",
        "workspace":"demo","agent_pid":null,"last_activity":0,"last_prompt":"","last_event":"Stop",
        "status":"idle","session_id":id,"cwd":"/tmp"
    }).to_string()).unwrap()
    };
    stamp("first");
    let args = [
        "notify",
        "--session",
        "first",
        "--pane",
        "block:3",
        "--attention",
        "hello $(uname)",
    ];
    assert!(!env.run(&args).status.success());
    // Opt in only with a PATH containing the test doubles.
    let sent = Command::new(aw_bin())
        .env_clear()
        .envs(sandbox_env(&env))
        .env("PATH", &env.fake_bin)
        .env("AW_DASH_NOTIFY", "1")
        .current_dir(&env.home)
        .args(args)
        .output()
        .unwrap();
    assert!(sent.status.success(), "{sent:?}");
    let text = String::from_utf8(sent.stdout).unwrap();
    assert!(text.contains("--attention\n") && text.contains("--message=hello $(uname)"));
    let argv: Vec<String> = serde_json::from_str(
        text.lines()
            .find_map(|l| l.strip_prefix("--on-click="))
            .unwrap(),
    )
    .unwrap();
    assert_eq!(argv[1..], ["focus", "block:3", "--session", "first"]);
    let other = env.workspaces_dir.join("other/.agent-workspace");
    fs::create_dir_all(&other).unwrap();
    fs::write(other.join("name"), "other").unwrap();
    let wrong = Command::new(aw_bin())
        .env_clear()
        .envs(sandbox_env(&env))
        .env("PATH", &env.fake_bin)
        .current_dir(other)
        .args(args)
        .output()
        .unwrap();
    assert!(
        String::from_utf8_lossy(&wrong.stderr).contains("sender workspace"),
        "{wrong:?}"
    );
    let focus = argv[1..].iter().map(String::as_str).collect::<Vec<_>>();
    let log = env.home.join("actions");
    stamp("second");
    assert!(!env.run(&focus).status.success());
    assert!(!log.exists());
    stamp("first");
    let out = env.run(&focus);
    assert!(out.status.success(), "{out:?}");
    assert_eq!(fs::read_to_string(log).unwrap(),"focus -s session:1 block:3\n-C client:4 do session.select session_id=session:1 window_id=window:2\n");
}
