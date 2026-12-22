//! Exercise the real aw binary against a fake Rex CLI. No developer sessions
//! or app settings should be needed, even on a machine with Rex installed.
mod common;

use common::{aw_bin, ok, sandbox_env, TestEnv};
use std::{fs, os::unix::fs::PermissionsExt, process::Command};

fn fixture() -> TestEnv {
    let env = TestEnv::new();
    let meta = env.workspaces_dir.join("demo/.agent-workspace");
    fs::create_dir_all(&meta).unwrap();
    for (file, text) in [("base", "default"), ("name", "demo"), ("created", "today")] {
        fs::write(meta.join(file), text).unwrap();
    }
    let rex = env.fake_bin.join("rex");
    fs::write(&rex, r#"#!/bin/sh
echo "$1 $2" >> "$HOME/calls"
case "$1 $2" in
  "ls --json")
    if test -f "$HOME/offline"; then exit 1; fi
    if test -f "$HOME/dup"; then
      echo '{"sessions":[{"session_id":"session:a","label":"aw-demo"},{"session_id":"session:b","label":"aw-demo"}]}'
    elif test -f "$HOME/live"; then
      echo '{"sessions":[{"session_id":"session:a","label":"aw-demo"}]}'
    else echo '{"sessions":[]}'; fi ;;
  "new aw-demo")
    test "$3" = -c && test "$4" = "$AW_WORKSPACES_DIR/demo" || exit 4
    touch "$HOME/live"
    echo '{"session_id":"session:a"}' ;;
  "run -s")
    test "$3" = session:a && test "$4" = --focus=false || exit 6
    echo "$@" >> "$HOME/launches"
    echo '{"block_ids":["block:fresh"],"window_id":"window:fresh"}' ;;
  "client ls") echo '{"clients":[{"client_id":"client:c","info":{"kind":"app"}}]}' ;;
  "-C client:c") test "$4" = session.select && test "$5" = session_id=session:a ;;
  "whoami --json") echo '{"pid":123}' ;;
  "api call") echo '{"results":[{"status":"resolved","target":{"session_id":"session:a","window_id":"window:w","block_id":"block:b"}}]}' ;;
  "focus -s") test "$3" = session:a && test "$4" = block:b ;;
  "do -s")
    test "$3" = session:a || exit 5
    test ! -f "$HOME/partial" || exit 1
    if test -f "$HOME/panes"; then cat "$HOME/panes"; exit; fi
    echo '{"count":3,"panes":[
      {"id":"block:aa","session":"aw-demo","window":"window:w","tab":"tab","label":"shell","command":"sh","cwd":"/tmp","title":""},
      {"id":"block:b","session":"aw-demo","window":"window:w","tab":"tab","label":"shell","command":"codex","cwd":"/tmp","title":""},
      {"id":"block:a","session":"aw-demo","window":"window:w","tab":"tab","label":"aw-sidebar","command":"aw","cwd":"/tmp","title":""}]}'
    ;;
  *) exit 3 ;;
esac
"#).unwrap();
    fs::set_permissions(rex, fs::Permissions::from_mode(0o755)).unwrap();
    env
}

fn inside(env: &TestEnv, args: &[&str]) -> String {
    let output = Command::new(aw_bin())
        .env_clear()
        .envs(sandbox_env(env))
        .env("PATH", format!("{}:/bin:/usr/bin", env.fake_bin.display()))
        .env("REX_BLOCK", "block:b")
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{:?}", output);
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn rex_start_reuses_session_and_keeps_shell_stdout_clean() {
    let env = fixture();
    ok(&env, env.run(&["backend", "rex"]));
    let plain = ok(&env, env.run(&["_shell-start", "demo", "--no-tmux"]));
    assert!(plain.stdout.contains("AGENT_WORKSPACE_NAME"));
    for _ in 0..2 {
        let out = ok(&env, env.run(&["_shell-start", "demo"]));
        assert!(out.stdout.is_empty());
    }
    let calls = fs::read_to_string(env.home.join("calls")).unwrap();
    assert_eq!(calls.matches("new aw-demo").count(), 1);
    assert_eq!(calls.matches("-C client:c").count(), 2);
    assert!(ok(&env, env.run(&["list"])).stdout.contains('●'));
    fs::write(env.home.join("dup"), "").unwrap();
    assert!(!env.run(&["start", "demo"]).status.success());
    let old = env.state_dir.join("sessions.json");
    assert!(!old.exists());
    assert!(env.state_dir.join("rex/sessions.json").exists());
    ok(&env, env.run(&["backend", "tmux"]));
    assert!(ok(&env, env.run(&["backend"]))
        .stdout
        .contains("active: tmux"));
}

#[test]
fn rex_hooks_group_helpers_and_skip_ui_in_snapshot_and_switcher() {
    let env = fixture();
    fs::write(env.home.join("live"), "").unwrap();
    inside(
        &env,
        &[
            "hook",
            "--agent",
            "codex",
            "--event",
            "UserPromptSubmit",
            "--prompt",
            "hello",
        ],
    );
    let rows: serde_json::Value = serde_json::from_str(&inside(&env, &["dash", "json"])).unwrap();
    assert_eq!(rows.as_array().unwrap().len(), 2);
    assert_eq!(rows[0]["workspace"], "demo");
    assert!(rows
        .as_array()
        .unwrap()
        .iter()
        .any(|r| r["last_prompt"] == "hello"));
    let cards: serde_json::Value =
        serde_json::from_str(&inside(&env, &["switch", "--json"])).unwrap();
    assert_eq!(cards[0]["pane_id"], "block:b");
    assert_eq!(cards[0]["spawned"], 1);
    inside(&env, &["focus", "block:b"]);
    inside(&env, &["dash", "park"]);
    assert_eq!(inside(&env, &["switch", "--json"]).trim(), "[]");
    inside(&env, &["snapshot"]);
    let file = env.state_dir.join("rex/sessions.json");
    let saved = fs::read_to_string(&file).unwrap();
    assert!(saved.contains("window:w") && !saved.contains("\"block:a\""));
    fs::write(env.home.join("partial"), "").unwrap();
    ok(&env, env.run(&["backend", "rex"]));
    assert!(!env.run(&["snapshot"]).status.success());
    fs::write(env.home.join("offline"), "").unwrap();
    assert!(!env.run(&["resurrect"]).status.success());
    assert_eq!(saved, fs::read_to_string(file).unwrap());
}

#[test]
fn rex_shortcuts_are_reversible() {
    let env = fixture();
    let path = env.home.join(".config/rex/init.lua");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let custom = r#"rex.bind("ctrl+b>ctrl+space", "client.tab.next")"#;
    fs::write(&path, format!("{custom}\n-- >>> aw rex bindings >>>\npopup(\"space\", \"switch\")\n-- <<< aw rex bindings <<<\n")).unwrap();
    for _ in 0..2 {
        ok(&env, env.run(&["install", "rex-bindings"]));
    }
    let lua = fs::read_to_string(&path).unwrap();
    assert_eq!(lua.matches(">>> aw rex bindings").count(), 1);
    assert_eq!(lua.matches("resume.trust.aw_panels").count(), 1);
    assert!(lua.contains(r#"{ aw, "_rex-panel", { "aw-workspaces", "aw-activity" } }"#));
    assert!(lua.contains("ctrl+b>escape") && lua.contains("_worker-return"));
    assert!(lua.contains("aw-popup") && !lua.contains("@AW@"));
    assert!(lua.contains(r#"popup("a", "dash")"#));
    assert!(lua.contains(r#"popup("/", "dash", "--filter")"#));
    assert!(!lua.contains(r#"popup("space""#));
    ok(&env, env.run(&["install", "rex-bindings", "--uninstall"]));
    assert_eq!(fs::read_to_string(path).unwrap().trim(), custom);
}

#[test]
fn layout_is_opt_in_and_runs_on_future_workspace_opens() {
    let env = fixture();
    assert!(inside(&env, &["layout"]).contains("layout off"));
    let config = env.install_dir.join("rex-layout.yaml");
    assert!(inside(&env, &["layout"]).ends_with("outputs\n"));
    fs::write(&config, "enabled: true\n").unwrap();
    assert!(inside(&env, &["layout"]).ends_with("outputs\n"));
    fs::write(&config, "enabled: false\noutputs: false\n").unwrap();
    assert!(inside(&env, &["layout"]).ends_with("repos\n"));
    assert!(inside(&env, &["layout", "on"]).contains("layout on"));
    assert!(inside(&env, &["_shell-start", "demo"]).is_empty());
    let snapshot = env.state_dir.join("rex/layout.json");
    let panes: Vec<serde_json::Value> =
        serde_json::from_slice(&fs::read(&snapshot).unwrap()).unwrap();
    assert_eq!(panes.len(), 3);
    assert!(inside(&env, &["layout", "off"]).contains("layout off"));
    fs::remove_file(&snapshot).unwrap();
    inside(&env, &["_shell-start", "demo"]);
    assert!(!snapshot.exists());
}

fn set_panes(env: &TestEnv, panes: serde_json::Value) {
    let count = panes.as_array().unwrap().len();
    let listing = serde_json::json!({"count":count, "panes":panes});
    fs::write(env.home.join("panes"), listing.to_string()).unwrap();
    fs::write(env.home.join("live"), "").unwrap();
}

fn terminal(id: &str, command: &str) -> serde_json::Value {
    serde_json::json!({
        "id":id, "session":"aw-demo", "sid":"session:a", "window":"window:w",
        "tab":"tab", "label":"shell", "command":command, "cwd":"/tmp", "title":""
    })
}

#[test]
fn native_working_status_does_not_need_a_heartbeat() {
    let env = fixture();
    let mut agent = terminal("block:b", "codex");
    agent["state"] = "working".into();
    agent["updated"] = "2020-01-01T00:00:00Z".into();
    set_panes(&env, serde_json::json!([agent]));
    let line = inside(&env, &["dash", "status-line"]);
    assert!(!line.contains("stalled"), "{line}");
    let cards: serde_json::Value =
        serde_json::from_str(&inside(&env, &["switch", "--json"])).unwrap();
    assert_eq!(cards[0]["shown"], "working");
    assert!(cards[0]["age_secs"].as_u64().unwrap() > 86400);
}

fn saved_codex(env: &TestEnv, pid: u32, sid: &str) -> std::path::PathBuf {
    let dir = env.state_dir.join("rex");
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join("sessions.json");
    let manifest = serde_json::json!({"sessions":{"aw-demo":{
        "workspace":"demo", "cwd":"/tmp", "server_pid":pid, "last_activity":100,
        "panes":{"block:old":{"agent":"codex", "cwd":"/tmp", "window_id":"window:w",
                 "session_id":sid,"last_activity":100}}
    }}});
    fs::write(&file, manifest.to_string()).unwrap();
    file
}

#[test]
fn rex_restored_a_shell_recovers_exact_codex_once_in_a_background_tab() {
    let env = fixture();
    set_panes(&env, serde_json::json!([terminal("block:b", "zsh")]));
    let file = saved_codex(&env, 42, "saved-thread");
    let before = fs::read(&file).unwrap();
    let plan = inside(&env, &["resurrect", "--dry-run"]);
    assert!(plan.contains("codex resume 'saved-thread'"), "{plan}");
    assert_eq!(fs::read(&file).unwrap(), before);
    assert!(!env.home.join("launches").exists());
    // Opening the workspace or snapshotting the shell must not discard recovery data.
    inside(&env, &["_shell-start", "demo"]);
    inside(&env, &["snapshot"]);
    inside(&env, &["resurrect"]);
    inside(&env, &["resurrect"]);
    let launches = fs::read_to_string(env.home.join("launches")).unwrap();
    assert_eq!(launches.matches("codex resume 'saved-thread'").count(), 1);
    let m: serde_json::Value = serde_json::from_slice(&fs::read(file).unwrap()).unwrap();
    let panes = &m["sessions"]["aw-demo"]["panes"];
    assert_eq!(panes["block:fresh"]["session_id"], "saved-thread");
    assert!(panes.get("block:b").is_some());
    assert!(panes.get("block:old").is_none());
}

#[test]
fn rex_partial_recovery_skips_ambiguous_or_live_conversations() {
    let env = fixture();
    for (pid, sid, cmd) in [
        (123, "saved", "zsh"),
        (42, "", "zsh"),
        (42, "saved", "codex"),
        (42, "saved", "vim"),
    ] {
        saved_codex(&env, pid, sid);
        set_panes(&env, serde_json::json!([terminal("block:b", cmd)]));
        assert!(inside(&env, &["resurrect", "--dry-run"]).contains("Nothing to resurrect"));
    }
    saved_codex(&env, 42, "saved");
    set_panes(
        &env,
        serde_json::json!([terminal("block:b", "zsh"), terminal("block:c", "codex")]),
    );
    assert!(inside(&env, &["resurrect", "--dry-run"]).contains("Nothing to resurrect"));
}

#[test]
fn rex_install_all_sets_up_hammerspoon_and_preserves_custom_hotkeys() {
    let env = fixture();
    for name in ["Rex.app", "Hammerspoon.app"] {
        fs::create_dir_all(env.home.join("Applications").join(name)).unwrap();
    }
    inside(&env, &["install", "all"]);
    assert!(env.home.join(".config/rex/init.lua").is_file());
    let hs = env.home.join(".hammerspoon");
    let lua = fs::read_to_string(hs.join("aw.lua")).unwrap();
    assert!(lua.contains("switch --json"));
    assert!(lua.contains("AW_BACKEND_HINT=rex"));
    assert!(lua.contains(" focus "));
    let init = hs.join("init.lua");
    let original = fs::read_to_string(&init).unwrap();
    let custom = original.replace("\"cmd\", \"alt\"", "\"cmd\", \"alt\", \"shift\"");
    assert_ne!(custom, original);
    fs::write(&init, &custom).unwrap();
    inside(&env, &["install", "all"]);
    assert_eq!(fs::read_to_string(init).unwrap(), custom);
}

#[test]
fn recovery_checks_the_saved_directory_and_respects_disabled_resume() {
    let env = fixture();
    let file = saved_codex(&env, 42, "saved");
    let mut shell = terminal("block:b", "zsh");
    shell["cwd"] = "/other".into();
    set_panes(&env, serde_json::json!([shell]));
    assert!(inside(&env, &["resurrect", "--dry-run"]).contains("Nothing to resurrect"));
    set_panes(&env, serde_json::json!([terminal("block:b", "zsh")]));
    let before = fs::read(&file).unwrap();
    for cmd in ["", "codex resume --last"] {
        fs::write(
            &env.config_path,
            format!("agent_config:\n  resume_commands:\n    codex: '{cmd}'\n"),
        )
        .unwrap();
        assert!(inside(&env, &["resurrect", "--dry-run"]).contains("Nothing to resurrect"));
    }
    assert_eq!(fs::read(file).unwrap(), before);
}

#[test]
fn new_hook_preserves_the_repository_and_clears_already_resumed_threads() {
    let env = fixture();
    let file = saved_codex(&env, 42, "saved");
    set_panes(&env, serde_json::json!([terminal("block:b", "zsh")]));
    let mut child = Command::new(aw_bin())
        .env_clear()
        .envs(sandbox_env(&env))
        .env("PATH", format!("{}:/bin:/usr/bin", env.fake_bin.display()))
        .env("REX_BLOCK", "block:b")
        .env("AGENT_WORKSPACE", env.workspaces_dir.join("demo"))
        .args(["hook", "--agent", "codex", "--event", "SessionStart"])
        .stdin(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    use std::io::Write;
    child
        .stdin
        .take()
        .unwrap()
        .write_all(br#"{"session_id":"saved","cwd":"/tmp/repo"}"#)
        .unwrap();
    assert!(child.wait().unwrap().success());
    let m: serde_json::Value = serde_json::from_slice(&fs::read(file).unwrap()).unwrap();
    assert_eq!(
        m["sessions"]["aw-demo"]["panes"]["block:b"]["cwd"],
        "/tmp/repo"
    );
    assert!(inside(&env, &["resurrect", "--dry-run"]).contains("Nothing to resurrect"));
}

#[test]
fn shared_server_never_stamps_another_workspace() {
    use std::io::Write;
    let env = fixture();
    fs::write(env.home.join("live"), "").unwrap();
    let other = env.workspaces_dir.join("other");
    fs::create_dir_all(other.join(".agent-workspace")).unwrap();
    fs::write(other.join(".agent-workspace/name"), "other").unwrap();
    let mut child = Command::new(aw_bin())
        .env_clear().envs(sandbox_env(&env))
        .env("PATH", format!("{}:/bin:/usr/bin", env.fake_bin.display()))
        .env("REX_BLOCK", "block:b")
        .args(["hook", "--agent", "codex", "--event", "UserPromptSubmit"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn().unwrap();
    write!(child.stdin.take().unwrap(), "{}", serde_json::json!({"session_id":"correct","cwd":other})).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    let body = String::from_utf8(out.stdout).unwrap();
    assert!(body.contains("--session correct"));
    assert!(!body.contains("--pane") && !body.contains("aw notify"));
    assert!(!env.state_dir.join("rex/panes/block:b.json").exists());
}

#[test]
fn hammerspoon_can_list_and_focus_from_outside_rex_in_auto_mode() {
    let env = fixture();
    fs::write(env.home.join("live"), "").unwrap();
    inside(
        &env,
        &["hook", "--agent", "codex", "--event", "UserPromptSubmit"],
    );
    let launch = |args: &[&str]| {
        let output = Command::new(aw_bin())
            .env_clear()
            .envs(sandbox_env(&env))
            .env("PATH", format!("{}:/bin:/usr/bin", env.fake_bin.display()))
            .env("AW_BACKEND_HINT", "rex")
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    let entries: serde_json::Value = serde_json::from_str(&launch(&["switch", "--json"])).unwrap();
    let row = &entries[0];
    assert_eq!(row["pane_id"], "block:b");
    assert_eq!(row["workspace"], "demo");
    assert_eq!(row["session"], "aw-demo");
    assert_eq!(row["agent"], "codex");
    assert_eq!(row["shown"], "working");
    assert_eq!(row["spawned"], 1);
    assert!(row["name"].is_string() && row["age"].is_string());
    launch(&["focus", "block:b"]);
    let calls = fs::read_to_string(env.home.join("calls")).unwrap();
    assert!(calls.contains("focus -s") && calls.contains("-C client:c"));
    ok(&env, env.run(&["backend", "tmux"]));
    assert!(launch(&["backend"]).contains("active: tmux"));
}

#[test]
fn restored_panel_needs_matching_live_and_cached_identity() {
    let env = fixture();
    let dir = env.state_dir.join("rex");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("layout.json"), r#"[{
        "id":"block:b","session":"aw-demo","sid":"session:a","window":"window:w",
        "label":"aw-workspaces","tab":"","title":"","cwd":"","command":""
    }]"#).unwrap();
    let config = env.install_dir.join("rex-layout.yaml");
    fs::write(&config, "enabled: true\n").unwrap();
    fs::write(env.fake_bin.join("rex"), r#"#!/bin/sh
test "$*" = "--autostart=false --timeout 2s session inspect block:b --json" || exit 4
cat "$HOME/view"
"#).unwrap();
    let view = |session, label| {
        let value = serde_json::json!({
            "label":"aw-demo","session_id":session,"windows":[{"layers":[{
                "kind":"tiled","blocks":[{"block_id":"block:b","label":label}]
            }]}]
        });
        fs::write(env.home.join("view"), value.to_string()).unwrap();
    };
    let init = |shell| inside(&env, &["shell-init", shell]);
    view("session:a", "aw-workspaces");
    for shell in ["bash","zsh","fish"] {
        assert!(init(shell).contains("command aw _rex-panel aw-workspaces"));
    }
    view("session:b", "aw-workspaces");
    assert!(!init("zsh").contains("_rex-panel"));
    view("session:a", "shell");
    assert!(!init("zsh").contains("_rex-panel"));
    view("session:a", "aw-workspaces");
    fs::write(&config, "enabled: false\n").unwrap();
    assert!(!init("zsh").contains("_rex-panel"));
}
