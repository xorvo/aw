//! Real isolated tmux, real aw hooks and a stateful Rex stand-in.
//! No provider, desktop application or default server is contacted.
mod common;

use common::{aw_bin, ok, sandbox_env, sandbox_tmux, TestEnv};
use serde_json::{json, Value};
use std::{
    fs,
    io::Write,
    os::unix::fs::PermissionsExt,
    process::{Command, Stdio},
};

struct Source(TestEnv);

impl Drop for Source {
    fn drop(&mut self) {
        let _ = sandbox_tmux(&self.0).arg("kill-server").output();
    }
}

fn tmux(env: &TestEnv, args: &[&str]) -> String {
    let out = sandbox_tmux(env)
        .args(["-f", "/dev/null"])
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    String::from_utf8(out.stdout).unwrap()
}

fn fixture() -> Source {
    let env = TestEnv::new();
    let rex = env.fake_bin.join("rex");
    fs::write(&rex, r#"#!/bin/sh
set -eu
cd "$HOME"
case "$1" in
  ls)
    test ! -f offline || exit 2
    if test -f 1; then
      echo '{"sessions":[{"label":"aw-demo","session_id":"session:d"}]}'
    else
      echo '{"sessions":[]}'
    fi ;;
  whoami) echo '{"pid":42}' ;;
  new|split|run)
    test -s "$AW_STATE_DIR/rex/migration.json" || exit 3
    case "$1" in
      new) test "$2" = aw-demo && test ! -f 1 || exit 4; n=1 ;;
      split) test "$3" = block:1 && test ! -f 2 || exit 5; n=2 ;;
      run) test "$3" = session:d && test ! -f 3 || exit 6; n=3 ;;
    esac
    test ! -f fail-$n || exit 7
    printf '%s\n' "$@" > "$n"
    echo "$1" >> launches
    case "$n" in
      1) echo '{"session_id":"session:d","initial_windows":[{"window_id":"window:a","block_ids":["block:1"]}]}' ;;
      2) echo '{"block_ids":["block:2"]}' ;;
      3) echo '{"window_id":"window:b","block_ids":["block:3"]}' ;;
    esac ;;
  api)
    case "$4" in
      *block:1*) n=1; w=a ;;
      *block:2*) n=2; w=a ;;
      *block:3*) n=3; w=b ;;
      *) exit 8 ;;
    esac
    printf '{"results":[{"status":"resolved","target":{"session_id":"session:d","window_id":"window:%s","block_id":"block:%s"}}]}\n' "$w" "$n" ;;
  do)
    rows=''
    count=0
    for n in 1 2 3; do
      test -f "$n" || continue
      w=a; if test "$n" = 3; then w=b; fi
      cmd=codex; if test "$n" = 2; then cmd=claude; fi
      if test -f shell; then cmd=sh; fi
      row=$(printf '{"id":"block:%s","session":"aw-demo","window":"window:%s","command":"%s","title":"","cwd":"/tmp","label":"shell","tab":""}' "$n" "$w" "$cmd")
      rows="${rows:+$rows,}$row"
      count=$((count+1))
    done
    printf '{"count":%s,"panes":[%s]}\n' "$count" "$rows" ;;
  *) exit 9 ;;
esac
"#).unwrap();
    fs::set_permissions(rex, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(env.install_dir.join("backend"), "tmux\n").unwrap();
    let dir = env.workspaces_dir.join("demo/repo A");
    fs::create_dir_all(&dir).unwrap();
    let cwd = dir.to_str().unwrap();
    tmux(
        &env,
        &["new-session", "-d", "-s", "aw-demo", "-c", cwd, "sleep 120"],
    );
    let source = Source(env);
    // A detached server can reply before the child has switched to -c.
    // Wait for the real cwd before comparing consecutive inventories.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let actual = tmux(&source.0, &["display-message", "-p", "-t", "%0", "#{pane_current_path}"]);
        if fs::canonicalize(actual.trim()).ok() == Some(dir.canonicalize().unwrap()) {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "unexpected cwd: {actual}");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    stamp(&source.0, "%0", "codex", "first");
    source
}

fn stamp(env: &TestEnv, id: &str, agent: &str, sid: &str) {
    for (opt, value) in [("@aw_agent", agent), ("@aw_session_id", sid)] {
        tmux(env, &["set-option", "-p", "-t", id, opt, value]);
    }
}

fn hook(env: &TestEnv, id: &str, agent: &str, sid: &str, event: &str) {
    let mut cmd = Command::new(aw_bin());
    cmd.env_clear()
        .envs(sandbox_env(env))
        .env(
            "PATH",
            format!(
                "{}:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin",
                env.fake_bin.display()
            ),
        )
        .env(
            if id.starts_with('%') {
                "TMUX_PANE"
            } else {
                "REX_BLOCK"
            },
            id,
        )
        .args(["hook", "--agent", agent, "--event", event])
        .stdin(Stdio::piped());
    let mut child = cmd.spawn().unwrap();
    write!(child.stdin.take().unwrap(), "{}", json!({"session_id":sid})).unwrap();
    assert!(child.wait().unwrap().success());
}

fn backend(env: &TestEnv) -> String {
    fs::read_to_string(env.install_dir.join("backend")).unwrap()
}

fn blocked(env: &TestEnv, reason: &str) {
    let out = env.run(&["migrate", "--timeout", "0"]);
    assert!(!out.status.success(), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains(reason),
        "{out:?}"
    );
    assert_eq!(backend(env), "tmux\n");
    assert!(tmux(env, &["list-sessions"]).contains("aw-demo"));
}

fn json_file(env: &TestEnv, file: &str) -> Value {
    serde_json::from_slice(&fs::read(env.state_dir.join(file)).unwrap()).unwrap()
}

#[test]
fn dry_run_and_preflight_are_non_destructive() {
    let source = fixture();
    let env = &source.0;
    tmux(env, &["new-session", "-d", "-s", "personal", "sleep 120"]);
    tmux(env, &["split-window", "-d", "-t", "aw-demo", "sleep 120"]);
    tmux(env, &["set-option", "-p", "-t", "%2", "@aw-sidebar", "1"]);
    let plan = ok(env, env.run(&["migrate", "--dry-run"]));
    assert!(plan.stdout.contains("resume codex (first)"));
    assert!(!plan.stdout.contains("personal") && !plan.stdout.contains("%2"));
    assert!(!env.state_dir.join("rex").exists());
    assert_eq!(backend(env), "tmux\n");
    fs::write(env.home.join("offline"), "").unwrap();
    blocked(env, "open Rex");
    fs::remove_file(env.home.join("offline")).unwrap();
    fs::write(env.home.join("1"), "").unwrap();
    blocked(env, "already exists");
    assert!(!env.home.join("launches").exists());
    assert!(!env.state_dir.join("rex/migration.json").exists());
}

#[test]
fn never_guesses_ids_or_silently_skips_busy_or_untracked_agents() {
    let source = fixture();
    let env = &source.0;
    stamp(env, "%0", "codex", "");
    blocked(env, "missing codex conversation ID");
    stamp(env, "%0", "", "");
    blocked(env, "untracked program");
    stamp(env, "%0", "codex", "first");
    hook(env, "%0", "codex", "first", "UserPromptSubmit");
    blocked(env, "busy");
    hook(env, "%0", "codex", "first", "Stop");
    stamp(env, "%0", "codex", "another");
    blocked(env, "conflicting");
    stamp(env, "%0", "codex", "first");
    for cmd in ["codex resume --last", ""] {
        fs::write(
            &env.config_path,
            format!("agent_config:\n  resume_commands:\n    codex: '{cmd}'\n"),
        )
        .unwrap();
        blocked(env, "resume command");
    }
    fs::write(&env.config_path, "").unwrap();
    tmux(env, &["split-window", "-d", "sleep 120"]);
    stamp(env, "%1", "codex", "first");
    blocked(env, "duplicate");
    assert!(!env.home.join("launches").exists());
}

#[test]
fn failed_launch_resumes_only_missing_blocks_and_verifies_exact_ids_before_cutover() {
    let source = fixture();
    let env = &source.0;
    let cwd = env.workspaces_dir.join("demo/repo A");
    let dir = cwd.to_str().unwrap();
    tmux(env, &["split-window", "-d", "-c", dir, "sleep 120"]);
    stamp(env, "%1", "claude", "second");
    tmux(env, &["new-window", "-d", "-c", dir, "sleep 120"]);
    stamp(env, "%2", "codex", "third's");
    hook(env, "%0", "codex", "first", "SessionStart");
    let old = fs::read(env.state_dir.join("sessions.json")).unwrap();
    for marker in ["pinned/demo", "parked/%1"] {
        let path = env.state_dir.join(marker);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "").unwrap();
    }
    fs::create_dir_all(env.state_dir.join("rex")).unwrap();
    fs::write(
        env.state_dir.join("rex/sessions.json"),
        r#"{"sessions":{"aw-other":{"workspace":"other","cwd":"/tmp","last_activity":9}}}"#,
    )
    .unwrap();
    fs::write(env.home.join("fail-2"), "").unwrap();
    blocked(env, "creating aw-demo %1");
    let partial = json_file(env, "rex/migration.json");
    assert_eq!(partial["targets"]["%0"]["block"], "block:1");
    assert_eq!(
        partial["source"]["aw-demo"]["panes"]["%2"]["session_id"],
        "third's"
    );
    fs::remove_file(env.home.join("fail-2")).unwrap();
    blocked(env, "waiting for exact");
    for (n, expected) in [
        ("1", "codex resume 'first'"),
        ("2", "claude --resume 'second'"),
        ("3", r#"codex resume 'third'\''s'"#),
    ] {
        let launch = fs::read_to_string(env.home.join(n)).unwrap();
        assert!(
            launch.contains(expected) && launch.contains("repo A"),
            "{launch}"
        );
        assert!(launch.contains("AGENT_WORKSPACE_NAME=demo"));
    }
    hook(env, "block:1", "codex", "first", "SessionStart");
    hook(env, "block:2", "claude", "second", "SessionStart");
    hook(env, "block:3", "codex", "wrong", "SessionStart");
    blocked(env, "different agent");
    hook(env, "block:3", "codex", "third's", "SessionStart");
    fs::write(env.home.join("shell"), "").unwrap();
    blocked(env, "still running");
    fs::remove_file(env.home.join("shell")).unwrap();
    ok(env, env.run(&["migrate"]));
    assert_eq!(backend(env), "rex\n");
    assert_eq!(fs::read(env.state_dir.join("sessions.json")).unwrap(), old);
    let dest = json_file(env, "rex/sessions.json");
    assert_eq!(dest["sessions"]["aw-other"]["last_activity"], 9);
    let panes = &dest["sessions"]["aw-demo"]["panes"];
    assert_eq!(panes.as_object().unwrap().len(), 3);
    assert_eq!(panes["block:3"]["session_id"], "third's");
    assert_eq!(panes["block:1"]["window_id"], panes["block:2"]["window_id"]);
    assert_ne!(panes["block:1"]["window_id"], panes["block:3"]["window_id"]);
    assert!(env.state_dir.join("rex/pinned/demo").exists());
    assert!(env.state_dir.join("rex/parked/block:2").exists());
    assert_eq!(
        tmux(env, &["list-panes", "-a", "-F", "#{pane_id}"])
            .lines()
            .count(),
        3
    );
    hook(env, "%0", "codex", "first", "Stop");
    assert_eq!(json_file(env, "panes/%0.json")["last_event"], "Stop");
    ok(env, env.run(&["backend", "tmux"]));
    assert!(ok(env, env.run(&["migrate"]))
        .stdout
        .contains("Already migrated"));
    assert_eq!(backend(env), "tmux\n");
    assert_eq!(
        fs::read_to_string(env.home.join("launches")).unwrap(),
        "new\nsplit\nrun\n"
    );
}

#[test]
fn changed_source_or_lost_rex_reply_never_duplicates_a_launch() {
    let source = fixture();
    let env = &source.0;
    blocked(env, "waiting for exact");
    stamp(env, "%0", "codex", "changed");
    blocked(env, "inventory changed");
    stamp(env, "%0", "codex", "first");
    fs::write(env.home.join("2"), "").unwrap();
    blocked(env, "unexpected or missing");
    assert_eq!(
        fs::read_to_string(env.home.join("launches")).unwrap(),
        "new\n"
    );
}

#[test]
fn stale_manifest_and_corrupt_state_cannot_supply_a_conversation() {
    let source = fixture();
    let env = &source.0;
    stamp(env, "%0", "", "");
    let file = env.state_dir.join("sessions.json");
    fs::write(&file, r#"{"sessions":{"aw-demo":{"workspace":"demo","cwd":"/tmp","server_pid":0,"last_activity":1,"panes":{"%0":{"agent":"codex","cwd":"/tmp","session_id":"stale","last_activity":1}}}}}"#).unwrap();
    blocked(env, "untracked");
    fs::write(&file, "{").unwrap();
    blocked(env, "invalid data");
    assert!(!env.home.join("launches").exists());
}

#[test]
fn parallel_session_start_events_keep_every_recovery_record() {
    let source = fixture();
    let env = &source.0;
    for _ in 1..8 {
        tmux(env, &["new-window", "-d", "sleep 120"]);
    }
    std::thread::scope(|scope| {
        for n in 0..8 {
            scope.spawn(move || {
                hook(
                    env,
                    &format!("%{n}"),
                    "codex",
                    &format!("thread-{n}"),
                    "SessionStart",
                );
            });
        }
    });
    let saved = json_file(env, "sessions.json");
    let panes = &saved["sessions"]["aw-demo"]["panes"];
    for n in 0..8 {
        assert_eq!(panes[format!("%{n}")]["session_id"], format!("thread-{n}"));
    }
}

#[test]
fn lock_and_existing_recovery_data_block_unsafe_launches() {
    let source = fixture();
    let env = &source.0;
    let root = env.state_dir.join("rex");
    fs::create_dir_all(&root).unwrap();
    let guard = fs::File::create(root.join("migration.lock")).unwrap();
    guard.lock().unwrap();
    blocked(env, "already running");
    drop(guard);
    fs::write(&env.config_path, "agent_config: malformed").unwrap();
    blocked(env, "invalid agent_config");
    fs::write(&env.config_path, "").unwrap();
    let old = r#"{"sessions":{"aw-other":{"workspace":"other","cwd":"/tmp","server_pid":42,"last_activity":1,"panes":{"block:z":{"agent":"codex","cwd":"/tmp","session_id":"first","last_activity":1}}}}}"#;
    fs::write(root.join("sessions.json"), old).unwrap();
    blocked(env, "already tracks");
    assert_eq!(fs::read_to_string(root.join("sessions.json")).unwrap(), old);
    assert!(!env.home.join("launches").exists());
}

#[test]
fn pi_requires_a_saved_session_file_and_clears_ids_on_new_sessions() {
    let source = fixture();
    let env = &source.0;
    let path = env.home.join("pi session.jsonl");
    let sid = path.to_str().unwrap();
    hook(env, "%0", "pi", sid, "session_start");
    blocked(env, "Pi session file unavailable");
    fs::write(&path, "{}\n").unwrap();
    ok(env, env.run(&["migrate", "--dry-run"]));
    hook(env, "%0", "pi", "", "session_start");
    blocked(env, "missing pi conversation ID");
}

#[test]
fn no_server_does_not_attempt_recovery_or_change_the_default() {
    let source = fixture();
    let env = &source.0;
    tmux(env, &["kill-server"]);
    let out = env.run(&["migrate"]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("cannot reach tmux"));
    assert_eq!(backend(env), "tmux\n");
    assert!(!env.home.join("launches").exists());
}
