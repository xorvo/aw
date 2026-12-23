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
    assert!(run(&e, &["history", "search", "blue icon"]).contains("Tray redesign"));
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
    assert!(run(&e, &["history", "search", "unexpected"]).contains(":tab codex unexpected"));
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

#[test]
fn unconfigured_manager_has_no_entry_point_or_side_effects() {
    let e = fixture();
    for args in [
        &["ask", "what needs attention?"][..],
        &["manager"],
        &["manager", "check"],
        &["manager", "--pin"],
        &["manager", "launch", "codex", "task"],
        &["manager", "launch", "--background", "agy", "task"],
    ] {
        let out = cmd(&e).args(args).output().unwrap();
        assert!(!out.status.success(), "{args:?}");
        assert!(out.stdout.is_empty());
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("AW Manager disabled"),
            "{out:?}"
        );
    }
    let status = run(&e, &["manager", "status"]);
    assert!(status.contains("disabled") && !status.contains("✦"));
    assert!(!e.install_dir.join("library").exists());
    run(&e, &["manager", "--unpin"]);
    assert!(run(&e, &["catchup"]).contains("First briefing"));
}
#[test]
fn incomplete_or_legacy_settings_do_not_enable_chat() {
    let e = fixture();
    for (provider, model) in [
        ("local", "test"),
        ("unsupported", "test"),
        ("ollama", ""),
        ("ollama", "wrong name"),
        ("ollama", "test:cloud"),
        ("gemini", "test"),
    ] {
        let out = cmd(&e)
            .env("AW_MANAGER_PROVIDER", provider)
            .env("AW_MANAGER_MODEL", model)
            .args(["ask", "how many agents are running?"])
            .output()
            .unwrap();
        assert!(!out.status.success() && out.stdout.is_empty(), "{out:?}");
    }
    fs::create_dir_all(&e.install_dir).unwrap();
    let path = e.install_dir.join("manager.yaml");
    fs::write(&path, "provider: ollama\nmodel: [").unwrap();
    assert!(!cmd(&e)
        .args(["manager", "check"])
        .output()
        .unwrap()
        .status
        .success());
    fs::write(&path, "provider: ollama\nmodel: test:latest\n").unwrap();
    run(&e, &["manager", "check"]);
    assert!(run(&e, &["manager", "status"]).contains("ollama · test:latest"));
    assert!(cmd(&e)
        .env("AW_MANAGER_PROVIDER", "gemini")
        .env("GEMINI_API_KEY", "dummy")
        .args(["manager", "check"])
        .output()
        .unwrap()
        .status
        .success());
    assert!(!e.install_dir.join("library").exists());
}

#[test]
fn provider_errors_never_produce_or_record_a_search_answer() {
    let e = fixture();
    hook(
        &e,
        "alpha",
        "claude",
        "Notification",
        "Unrelated conversation",
    );
    let folder = fs::read_dir(e.install_dir.join("library"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let store = folder.join("sessions.json");
    let before = fs::read(&store).unwrap();
    // The invalid HTTP header forces request construction to fail before any network I/O.
    let out = cmd(&e)
        .env("AW_MANAGER_PROVIDER", "gemini")
        .env("AW_MANAGER_MODEL", "test")
        .env("GEMINI_API_KEY", "invalid\nheader")
        .args(["ask", "what needs attention?"])
        .output()
        .unwrap();
    assert!(!out.status.success() && out.stdout.is_empty());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("manager provider unavailable"), "{err}");
    assert!(!err.contains("Unrelated conversation"));
    assert_eq!(before, fs::read(&store).unwrap());
}
