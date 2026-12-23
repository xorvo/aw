mod common;
use common::{aw_bin, sandbox_env, TestEnv};
use serde_json::{json, Value};
use std::{fs, os::unix::fs::PermissionsExt, process::Command};
fn fixture() -> TestEnv {
    let e = TestEnv::new();
    for name in ["alpha", "beta"] {
        let path = e.workspaces_dir.join(name).join(".agent-workspace");
        fs::create_dir_all(&path).unwrap();
        fs::write(path.join("name"), name).unwrap();
    }
    e
}
fn cmd(e: &TestEnv) -> Command {
    let mut c = Command::new(aw_bin());
    c.env_clear()
        .envs(sandbox_env(e))
        .env("AW_BACKEND", "tmux")
        .env("PATH", &e.fake_bin)
        .current_dir(e.workspaces_dir.join("alpha"));
    c
}
fn run(e: &TestEnv, args: &[&str]) -> String {
    let result = cmd(e).args(args).output().unwrap();
    assert!(result.status.success(), "{result:?}");
    String::from_utf8(result.stdout).unwrap()
}
fn hook(e: &TestEnv, ws: &str, agent: &str, event: &str, prompt: &str) {
    let v = json!({"cwd":e.workspaces_dir.join(ws),"session_id":"record-145","prompt":prompt});
    let result = e.run_with_stdin(
        &["hook", "--agent", agent, "--event", event],
        &v.to_string(),
    );
    assert!(result.status.success(), "{result:?}");
}
fn entries(e: &TestEnv) -> Value {
    serde_json::from_str(&run(e, &["history", "--json"])).unwrap()
}
#[test]
fn conversations_survive_without_tabs_and_keep_manual_names() {
    let e = fixture();
    hook(
        &e,
        "alpha",
        "codex",
        "UserPromptSubmit",
        "Please fix the blue tray icon",
    );
    let first = entries(&e);
    let id = first[0]["id"].as_str().unwrap();
    assert_eq!(first[0]["title"], "fix the blue tray icon");
    run(&e, &["history", "rename", id, "Tray redesign"]);
    run(&e, &["history", "pin", id]);
    hook(
        &e,
        "alpha",
        "codex",
        "UserPromptSubmit",
        "Now change the colour of the bell",
    );
    hook(&e, "alpha", "codex", "Stop", "");
    hook(&e, "beta", "codex", "Stop", "unrelated topic");
    hook(&e, "alpha", "claude", "Notification", "Needs permissions");
    assert_eq!(entries(&e).as_array().unwrap().len(), 2);
    assert!(run(&e, &["history", "--all", "search", "unrelated"]).contains("beta"));
    assert!(!run(&e, &["history", "search", "unrelated"]).contains("beta"));
    assert!(run(&e, &["ask", "where was the blue icon"]).contains("Tray redesign"));
    let detail: Value = serde_json::from_str(&run(&e, &["history", "show", &id[..6]])).unwrap();
    assert_eq!(detail["pinned"], true);
    assert_eq!(detail["state"], "done");
    let initial = run(&e, &["catchup", "--seen"]);
    assert!(initial.contains("Ready for review") && initial.contains("Needs attention"));
    let later = run(&e, &["catchup"]);
    assert!(!later.contains("Ready for review") && later.contains("Needs attention"));
    assert!(!cmd(&e)
        .args(["history", "snooze", "record-145", "--minutes", "5"])
        .output()
        .unwrap()
        .status
        .success()); // same provider ID across agents is ambiguous
}
#[test]
fn sensitive_excerpts_and_disabled_recording() {
    let e = fixture();
    hook(
        &e,
        "alpha",
        "codex",
        "UserPromptSubmit",
        "use bearer sensitive-value",
    );
    let folder = fs::read_dir(e.install_dir.join("library"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let store = folder.join("sessions.json");
    assert!(!fs::read_to_string(&store)
        .unwrap()
        .contains("sensitive-value"));
    assert_eq!(
        fs::metadata(&store).unwrap().permissions().mode() & 0o077,
        0
    );
    let result = cmd(&e)
        .env("AW_HISTORY", "0")
        .arg("history")
        .output()
        .unwrap();
    assert!(!result.status.success());
    let before = fs::read(&store).unwrap();
    assert!(cmd(&e).env("AW_HISTORY","0").args(["hook","--agent","codex","--event","UserPromptSubmit"]).stdin(std::process::Stdio::from({
        let path=e.home.join("payload");
        fs::write(&path,json!({"session_id":"another-record","cwd":e.workspaces_dir.join("alpha"),"prompt":"skip me"}).to_string()).unwrap();
        fs::File::open(path).unwrap()
    })).output().unwrap().status.success());
    assert_eq!(before, fs::read(&store).unwrap());
}
#[test]
fn no_manager_authority_from_chat_or_workers() {
    let e = fixture();
    hook(
        &e,
        "alpha",
        "claude",
        "Notification",
        ":tab codex unexpected",
    );
    assert!(run(&e, &["ask", "unexpected"]).contains(":tab codex unexpected"));
    assert!(!cmd(&e)
        .args(["manager", "launch", "sh", "exit"])
        .output()
        .unwrap()
        .status
        .success());
    assert!(!cmd(&e)
        .env("AW_WORKER_ID", "example")
        .args(["history", "rename", "record-145", "other"])
        .output()
        .unwrap()
        .status
        .success());
    assert!(run(&e, &["catchup"]).contains("Needs attention"));
    run(&e, &["history", "snooze", "record-145"]);
    assert!(!run(&e, &["catchup"]).contains("Needs attention"));
    assert!(cmd(&e)
        .env("AW_MANAGER_PROVIDER", "gemini")
        .args(["ask", "unexpected"])
        .output()
        .is_ok_and(
            |r| r.status.success() && String::from_utf8_lossy(&r.stdout).contains("Local results")
        ));
    assert!(!cmd(&e)
        .args(["manager", "--task-ticket", "../../x"])
        .output()
        .unwrap()
        .status
        .success());
}
#[test]
fn concurrent_hooks_do_not_lose_records() {
    let e = fixture();
    let tasks:Vec<_>=(0..8).map(|i|{
        let path=e.home.join(format!("payload-{i}"));
        fs::write(&path,json!({"session_id":format!("record-{i}"),"cwd":e.workspaces_dir.join("alpha"),"prompt":"parallel work"}).to_string()).unwrap();
        cmd(&e).args(["hook","--agent","codex","--event","UserPromptSubmit"]).stdin(fs::File::open(path).unwrap()).stdout(std::process::Stdio::null()).spawn().unwrap()
    }).collect();
    for mut child in tasks {
        assert!(child.wait().unwrap().success());
    }
    assert_eq!(entries(&e).as_array().unwrap().len(), 8);
}
