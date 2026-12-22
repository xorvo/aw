//! Real child processes, private workspace and state. No Rex server required.
mod common;
use common::{aw_bin, sandbox_env, TestEnv};
use serde_json::{json, Value};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    process::{Command, Output},
    time::{Duration, Instant},
};

fn setup() -> TestEnv {
    let env = TestEnv::new();
    for name in ["demo", "other"] {
        let dir = env.workspaces_dir.join(name).join(".agent-workspace");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("name"), name).unwrap();
    }
    // Never talk to the host's Rex.
    let rex = env.fake_bin.join("rex");
    fs::write(&rex, "#!/bin/sh\nexit 1\n").unwrap();
    fs::set_permissions(rex, fs::Permissions::from_mode(0o755)).unwrap();
    env
}

fn cmd(e: &TestEnv) -> Command {
    let mut c = Command::new(aw_bin());
    c.current_dir(e.workspaces_dir.join("demo"))
        .env_clear()
        .envs(sandbox_env(e))
        .env(
            "PATH",
            format!(
                "{}:{}:/usr/bin:/bin",
                e.fake_bin.display(),
                aw_bin().parent().unwrap().display()
            ),
        )
        .env("AW_BACKEND", "rex")
        .env("REX_BLOCK", "block:unverified")
        .env("REX_TEST", "test")
        .env("CODEX_HOME", e.home.join(".codex"))
        .env("CODEX_THREAD_ID", "parent");
    c
}
fn run(e: &TestEnv, args: &[&str]) -> Output {
    cmd(e).arg("worker").args(args).output().unwrap()
}
fn ok(e: &TestEnv, args: &[&str]) -> String {
    let out = run(e, args);
    assert!(out.status.success(), "{args:?}: {out:?}");
    String::from_utf8(out.stdout).unwrap().trim().into()
}
fn job(e: &TestEnv, script: &str) -> String {
    ok(
        e,
        &["run", "--title", "Example", "--", "/bin/sh", "-ec", script],
    )
}
fn jobs(e: &TestEnv) -> Vec<Value> {
    serde_json::from_str(&ok(e, &["list", "--json"])).unwrap()
}
fn wait_until(test: impl Fn() -> bool) {
    let start = Instant::now();
    while !test() {
        assert!(start.elapsed() < Duration::from_secs(8));
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn isolated_child_and_parent_output_identity() {
    let e = setup();
    let id = job(
        &e,
        r#"
        test -n "$AW_WORKER_ID" && test "$AW_PARENT_SESSION" = parent
        test -n "$CODEX_HOME"
        test -z "$REX_BLOCK$REX_TEST$CODEX_THREAD_ID"
        echo done > result
        echo '{"session_id":"worker-thread"}' | REX_BLOCK=block:unverified aw hook --agent claude --event Stop
        aw output add --agent claude --session worker-thread result
        echo from-stderr >&2
        printf '\033[31mexample\n'
        exit 17
    "#,
    );
    let result = run(&e, &["wait", &id, "--json"]);
    assert_eq!(result.status.code(), Some(17), "{result:?}");
    let out = ok(&e, &["peek", &id]);
    assert!(out.contains("from-stderr") && out.contains("example") && !out.contains('\x1b'));
    let list = cmd(&e)
        .args(["output", "list", "--all", "--json"])
        .output()
        .unwrap();
    let items: Value = serde_json::from_slice(&list.stdout).unwrap();
    assert_eq!(items[0]["session"], "parent");
    assert_eq!(items[0]["agent"], "codex");
    assert_eq!(items[0]["worker"], id);
    assert_eq!(items[0]["pane"], "");
    assert!(!e.state_dir.join("rex/panes/block:unverified.json").exists());
    let path = e.state_dir.join("workers").join(&id);
    assert!(!path.join("launch").exists());
    assert_eq!(path.metadata().unwrap().permissions().mode() & 0o077, 0);
    assert!(!cmd(&e)
        .current_dir(e.workspaces_dir.join("other"))
        .args(["worker", "peek", &id])
        .status()
        .unwrap()
        .success());
    assert!(!run(&e, &["dismiss", "../demo"]).status.success());
    ok(&e, &["dismiss", &id]);
    assert!(jobs(&e).is_empty());
}

#[test]
fn approval_stop_and_dismiss_have_distinct_semantics() {
    let e = setup();
    let id = job(
        &e,
        r#"
        echo '{"session_id":"child"}'|aw hook --agent claude --event Stop
        echo '{"session_id":"child"}'|aw hook --agent claude --event Notification
        echo waiting
        sleep 20
    "#,
    );
    wait_until(|| jobs(&e)[0]["status"] == "waiting");
    assert!(!run(&e, &["dismiss", &id]).status.success());
    assert!(!run(&e, &["attach", &id]).status.success());
    ok(&e, &["stop", &id]);
    wait_until(|| jobs(&e)[0]["status"] == "stopped");
    assert!(ok(&e, &["peek", &id]).contains("waiting"));
    ok(&e, &["dismiss", &id]);
}

#[test]
fn bounded_history_corrupt_records_and_expiry() {
    let e = setup();
    let id = job(&e, "head -c 250000 /dev/zero; echo tail-marker");
    ok(&e, &["wait", &id]);
    let dir = e.state_dir.join("workers").join(&id);
    assert!(dir.join("log").metadata().unwrap().len() <= 128 * 1024);
    assert_eq!(ok(&e, &["peek", &id]), "tail-marker");
    let bad = e.state_dir.join("workers/invalidcache");
    fs::create_dir(&bad).unwrap();
    fs::write(bad.join("worker.json"), "bad").unwrap();
    let mut j = jobs(&e).pop().unwrap();
    j["finished"] = json!(1);
    fs::write(dir.join("worker.json"), j.to_string()).unwrap();
    assert!(jobs(&e).is_empty());
    assert!(!dir.exists());
    assert!(bad.exists());
}

#[test]
fn launch_error_and_parallel_jobs() {
    let e = setup();
    let id = ok(&e, &["run", "--", "/missing/aw-fixture"]);
    assert_eq!(run(&e, &["wait", &id]).status.code(), Some(127));
    assert!(ok(&e, &["peek", &id]).contains("Could not run"));
    std::thread::scope(|scope| {
        for _ in 0..5 {
            scope.spawn(|| {
                let id = job(&e, "echo \"$AW_WORKER_ID\"");
                ok(&e, &["wait", &id]);
                assert_eq!(ok(&e, &["peek", &id]), id);
            });
        }
    });
    assert_eq!(jobs(&e).len(), 6);
    assert!(!run(&e, &["run", "--interactive", "--", "echo", "test"])
        .status
        .success());
}

#[test]
fn detached_and_attached_workers_ignore_unrelated_blocks() {
    let e = setup();
    let rex = e.fake_bin.join("rex");
    fs::write(&rex,r#"#!/bin/sh
echo "$@" >> "$HOME/calls"
case "$1" in
ls) echo '{"sessions":[{"label":"aw-demo","session_id":"session:s"}]}' ;;
do) echo '{"block:worker":"blocked"}' ;;
api)
    case "$*" in
    *block.method*) echo '{"last_exit":null}' ;;
    *session.new_block*) echo '{"block_id":"block:worker"}' ;;
    *target.resolve*) echo '{"results":[{"status":"resolved","target":{"session_id":"session:s","window_id":"window:w","block_id":"block:unverified"}}]}' ;;
    *session.list_blocks*)
        placed=detached
        if test -f "$HOME/placed"; then placed=placed; fi
        echo '{"blocks":[{"block_id":"block:worker","placement":"'$placed'"}]}' ;;
    *session.move_block*) touch "$HOME/placed"; echo '{}' ;;
    *session.detach_block*) unlink "$HOME/placed"; echo '{}' ;;
    *session.view*) echo '{"windows":[{"window_id":"window:w","focused_block_id":"block:worker"}],"active_window_id":"window:w"}' ;;
    *) exit 2 ;;
    esac ;;
focus|zoom) exit 0 ;;
*) exit 1 ;;
esac
"#).unwrap();
    let id = ok(
        &e,
        &["run", "--interactive", "--", "echo", "private-prompt"],
    );
    assert_eq!(jobs(&e)[0]["status"], "waiting");
    let log = || fs::read_to_string(e.home.join("calls")).unwrap();
    assert!(!log().contains("private-prompt") && !log().contains("session.new_window"));
    ok(&e, &["attach", &id]);
    assert!(e.home.join("placed").exists());
    assert!(cmd(&e)
        .args(["_worker-return", "block:other"])
        .status()
        .unwrap()
        .success());
    assert!(e.home.join("placed").exists());
    assert!(cmd(&e)
        .args(["_worker-return", "block:worker"])
        .status()
        .unwrap()
        .success());
    assert!(!e.home.join("placed").exists());
    assert!(log().contains("focus -s session:s block:unverified"));
    assert!(log().contains("zoom -s session:s -b block:worker --on"));
    // A persisted worker exit file does not authorize touching a shell
    // restored by Rex with the same block ID.
    fs::write(e.state_dir.join("workers").join(&id).join("exit"), "0").unwrap();
    assert!(!run(&e, &["stop", &id]).status.success());
    assert!(!run(&e, &["peek", &id]).status.success());
    assert!(!log().contains("block.close") && !log().contains("capture --"));
}
