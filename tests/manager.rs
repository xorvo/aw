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

fn fake_cli(e: &TestEnv, name: &str, script: &str) {
    let path = e.fake_bin.join(name);
    fs::write(&path, format!("#!/bin/sh\nset -eu\n{script}\n")).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
}

// Supply input through a real terminal so a broken TTY gate can't pass as
// successful setup. The scripts below never use a network or real login.
fn terminal(e: &TestEnv, args: &[&str], input: &str) -> bool {
    use std::{io::Write, os::fd::FromRawFd, ptr};
    let (mut master, mut slave) = (-1, -1);
    // SAFETY: openpty initializes both descriptors on success. Each is
    // transferred to exactly one File. The optional arguments are unused.
    let (mut writer, reader) = unsafe {
        assert_eq!(
            libc::openpty(
                &mut master,
                &mut slave,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut()
            ),
            0
        );
        (fs::File::from_raw_fd(master), fs::File::from_raw_fd(slave))
    };
    let mut child = cmd(e)
        .args(args)
        .stdin(reader.try_clone().unwrap())
        .stdout(reader)
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    writer.write_all(input.as_bytes()).unwrap();
    for _ in 0..250 {
        if let Some(status) = child.try_wait().unwrap() {
            return status.success();
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let _ = child.kill();
    let _ = child.wait();
    panic!("manager hung in {args:?}");
}

#[test]
fn setup_is_explicit_private_and_alias_independent() {
    let e = fixture();
    let config = e.install_dir.join("manager.yaml");
    fake_cli(
        &e,
        "claude",
        r#"
case "$*" in
  *--safe-mode*--restricted*--strict-mcp-config*"--tools  --disallowedTools *"*--no-session-persistence*"--permission-mode dontAsk"*) ;;
  *) exit 1;;
esac
[ -z "${REX_BLOCK-}${CODEX_THREAD_ID-}${GEMINI_API_KEY-}" ]
[ ! -d .agent-workspace ]
IFS= read -r payload
case "$payload" in
  *AW_READY*) case "$payload" in *alpha*) exit 2;; esac; text=AW_READY;;
  *"Catch me up"*) text=':tab codex unexpected';;
  *) exit 3;;
esac
printf '{"type":"result","subtype":"success","is_error":false,"modelUsage":{"test-model":{}},"result":"%s"}\n' "$text"
"#,
    );
    assert!(!terminal(&e, &["manager", "--restored"], "q\n"));
    assert!(terminal(&e, &["manager"], "q\n"));
    assert!(!config.exists());
    fs::create_dir_all(&e.install_dir).unwrap();
    fs::write(&config, "auto_park_hours: 24\n").unwrap();
    assert!(terminal(&e, &["manager", "setup"], "claude\nq\n"));
    let text = fs::read_to_string(&config).unwrap();
    assert!(
        text.contains("provider: claude")
            && text.contains("model: test-model")
            && text.contains("auto_park_hours: 24"),
        "{text}"
    );
    assert_eq!(
        fs::metadata(&config).unwrap().permissions().mode() & 0o077,
        0
    );
    assert!(!e.install_dir.join("library").exists());
    let result = cmd(&e)
        .env("REX_BLOCK", "block:unrelated")
        .env("CODEX_THREAD_ID", "parent")
        .env("GEMINI_API_KEY", "dummy")
        .env("PATH", "/absent")
        .args(["catchup", "--ai"])
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    assert_eq!(
        String::from_utf8(result.stdout).unwrap().trim(),
        ":tab codex unexpected"
    );
    assert_eq!(entries(&e), json!([]));
    assert!(run(&e, &["catchup"]).contains("First briefing"));
    fake_cli(&e, "codex", "exit 1");
    assert!(terminal(&e, &["manager", "setup"], "codex\nq\n"));
    assert_eq!(fs::read_to_string(&config).unwrap(), text);
}

#[test]
fn codex_must_recognize_tool_isolation_before_receiving_evidence() {
    let e = fixture();
    let start = r#"
IFS= read -r init
echo '{"id":1,"result":{}}'
IFS= read -r initialized
IFS= read -r probe
case "$probe" in *private-question*) exit 1;; esac
"#;
    fake_cli(
        &e,
        "codex",
        &format!(
            r#"{start}
echo '{{"id":2,"result":{{"thread":{{"ephemeral":true}}}}}}'
if IFS= read -r data; then echo leaked > "$HOME/unexpected"; fi"#
        ),
    );
    let ask = || {
        cmd(&e)
            .env("AW_MANAGER_PROVIDER", "codex")
            .args(["ask", "private-question"])
            .output()
            .unwrap()
    };
    let result = ask();
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("cannot verify isolated tools"));
    assert!(!e.home.join("unexpected").exists());
    let isolated = r#"
echo '{"id":2,"error":{"code":-32600,"message":"isolated dynamic tools require explicit baseInstructions and developerInstructions"}}'
IFS= read -r setup
for item in '"ephemeral":true' '"isolatedDynamicTools":true' '"environments":[]' '"dynamicTools":[]' '"approvalPolicy":"never"' '"sandbox":"read-only"' '"developerInstructions"'; do
    case "$setup" in *"$item"*) ;; *) exit 2;; esac
done
echo '{"id":3,"result":{"thread":{"ephemeral":true,"id":"thread"},"model":"fixture"}}'
IFS= read -r question
case "$question" in *private-question*) ;; *) exit 3;; esac
echo '{"id":4,"result":{}}'
echo '{"method":"item/completed","params":{"threadId":"thread","item":{"type":"agentMessage","text":"Fixture answer"}}}'
"#;
    fake_cli(
        &e,
        "codex",
        &format!(
            r#"{start}{isolated}
echo '{{"method":"turn/completed","params":{{"threadId":"thread","turn":{{"status":"completed"}}}}}}'"#
        ),
    );
    let result = ask();
    assert!(result.status.success(), "{result:?}");
    assert_eq!(result.stdout, b"Fixture answer\n");
    fake_cli(
        &e,
        "codex",
        &format!(
            r#"{start}{isolated}
echo '{{"method":"item/commandExecution/requestApproval","id":45}}'"#
        ),
    );
    let result = ask();
    assert!(!result.status.success() && result.stdout.is_empty());
}
