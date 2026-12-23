mod common;

use common::{aw_bin, sandbox_env, TestEnv};
use serde_json::{json, Value};
use std::fs;
use std::os::unix::fs::{symlink, MetadataExt};
use std::process::{Command, Output};

const OPEN: &[&str] = &["_shell-start", "alpha", "--no-tmux"];
const INSTALL: &[&str] = &["install", "all"];
const SKILL: &str = ".agents/skills/aw-workspace/SKILL.md";
const AGY: &str = ".gemini/config/hooks.json";
const REX: &str = ".config/rex/init.lua";

fn fixture() -> TestEnv {
    let e = TestEnv::new();
    fs::create_dir_all(e.workspaces_dir.join("alpha/.agent-workspace")).unwrap();
    symlink(aw_bin(), e.fake_bin.join("aw")).unwrap();
    e
}

fn cmd(e: &TestEnv) -> Command {
    let mut c = Command::new(aw_bin());
    c.env_clear()
        .envs(sandbox_env(e))
        .env("PATH", &e.fake_bin)
        .env("AW_BACKEND", "rex")
        .env("SHELL", "/bin/zsh")
        .current_dir(&e.home);
    c
}

fn run(e: &TestEnv, args: &[&str]) -> Output {
    let output = cmd(e).args(args).output().unwrap();
    assert!(output.status.success(), "{output:?}");
    output
}

fn agy(e: &TestEnv) {
    symlink("/bin/echo", e.fake_bin.join("agy")).unwrap();
}

fn check_hooks(e: &TestEnv) {
    let data: Value = serde_json::from_slice(&fs::read(e.home.join(AGY)).unwrap()).unwrap();
    for event in ["PreInvocation", "SessionStart", "Stop"] {
        let hooks = data["aw-outputs"][event].as_array().unwrap();
        assert_eq!(hooks.len(), 1);
        assert_eq!(
            hooks[0]["command"],
            format!(
                "'{}/aw' hook --agent antigravity --event {event}",
                e.fake_bin.display()
            )
        );
    }
}

#[test]
fn shell_open_detects_new_agent_and_never_emits_install_output() {
    let e = fixture();
    run(&e, INSTALL);
    assert!(!e.home.join(AGY).exists());
    let before = run(&e, OPEN);
    agy(&e);
    let after = run(&e, OPEN);
    assert!(after.stderr.is_empty(), "{after:?}");
    assert_eq!(before.stdout, after.stdout);
    check_hooks(&e);
    let files = [
        e.home.join(AGY),
        e.home.join(SKILL),
        e.home.join(REX),
        e.install_dir.join("integrations.json"),
    ];
    let stats = || {
        files
            .each_ref()
            .map(|path| fs::metadata(path).unwrap().ino())
    };
    let ids = stats();
    run(&e, OPEN);
    run(&e, INSTALL);
    assert_eq!(ids, stats());
}

#[test]
fn pre_receipt_upgrade_repairs_hooks_and_rex_while_leaving_other_settings() {
    let e = fixture();
    run(&e, INSTALL);
    fs::remove_file(e.install_dir.join("integrations.json")).unwrap();
    fs::remove_file(e.home.join(SKILL)).unwrap();
    let rex = e.home.join(REX);
    let latest = fs::read_to_string(&rex).unwrap();
    let start = latest.find("  rex.bind(\"ctrl+b>escape").unwrap();
    let end = latest.find("  popup(\"a\",").unwrap();
    let mut old = latest.clone();
    old.replace_range(start..end, "");
    fs::write(&rex, format!("-- mine\n{old}-- end\n")).unwrap();
    let cfg = e.home.join(AGY);
    fs::create_dir_all(cfg.parent().unwrap()).unwrap();
    let mut old = json!({"other":{"enabled":false}});
    for event in ["SessionStart", "Stop"] {
        old["aw-outputs"][event] = json!([{"type":"command","command":format!("aw hook --agent antigravity --event {event}")}]);
    }
    fs::write(&cfg, old.to_string()).unwrap();
    agy(&e);
    run(&e, OPEN);
    check_hooks(&e);
    let new: Value = serde_json::from_slice(&fs::read(cfg).unwrap()).unwrap();
    assert_eq!(new["other"], old["other"]);
    assert!(e.home.join(SKILL).exists());
    assert_eq!(
        fs::read_to_string(rex).unwrap(),
        format!("-- mine\n{latest}-- end\n")
    );
    assert!(e.install_dir.join("integrations.json").is_file());
}

#[test]
fn upgrade_and_full_install_keep_custom_bindings() {
    let e = fixture();
    run(&e, INSTALL);
    let path = e.install_dir.join("integrations.json");
    let mut old: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    old["version"] = json!("1.0.0");
    fs::write(&path, old.to_string()).unwrap();
    let rex = e.home.join(REX);
    let text = fs::read_to_string(&rex)
        .unwrap()
        .replace("ctrl+b>escape", "ctrl+a>escape");
    fs::write(&rex, &text).unwrap();
    fs::remove_file(e.home.join(SKILL)).unwrap();
    run(&e, &["_maintain"]);
    assert!(e.home.join(SKILL).exists());
    assert_eq!(fs::read_to_string(&rex).unwrap(), text);
    run(&e, INSTALL);
    assert_eq!(fs::read_to_string(&rex).unwrap(), text);
    assert!(fs::read_to_string(path)
        .unwrap()
        .contains(env!("CARGO_PKG_VERSION")));
}

#[test]
fn maintenance_requires_setup_and_honors_opt_out() {
    let e = fixture();
    agy(&e);
    run(&e, OPEN);
    assert!(!e.home.join(AGY).exists());
    assert!(!e.home.join(SKILL).exists());
    run(&e, &["install", "shell"]);
    run(&e, OPEN);
    assert!(!e.home.join(AGY).exists());
    fs::remove_file(e.fake_bin.join("agy")).unwrap();
    run(&e, INSTALL);
    agy(&e);
    for (key, value) in [("AW_AUTO_INSTALL", "0"), ("AW_WORKER_ID", "worker")] {
        assert!(cmd(&e)
            .env(key, value)
            .args(OPEN)
            .output()
            .unwrap()
            .status
            .success());
        assert!(!e.home.join(AGY).exists());
    }
    run(&e, &["doctor"]);
    assert!(!e.home.join(AGY).exists());
    let out = cmd(&e)
        .env("SHELL", "/usr/bin/true")
        .args(["open", "alpha", "--no-tmux"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    check_hooks(&e);
}

#[test]
fn independent_failures_are_reported_and_can_be_retried() {
    let e = fixture();
    run(&e, INSTALL);
    let cases = [
        (".claude/settings.json", "{broken"),
        (".codex/config.toml", "[features]\nhooks = false\n"),
        (".pi/agent/extensions/aw-dash/index.ts", "// customized\n"),
        (SKILL, "my own skill"),
    ];
    for (file, text) in cases {
        fs::write(e.home.join(file), text).unwrap();
    }
    agy(&e);
    let out = run(&e, OPEN);
    assert!(String::from_utf8_lossy(&out.stderr).contains("incomplete setup"));
    check_hooks(&e);
    let manual = cmd(&e).args(INSTALL).output().unwrap();
    assert!(!manual.status.success());
    for (file, text) in cases {
        assert_eq!(fs::read_to_string(e.home.join(file)).unwrap(), text);
        fs::remove_file(e.home.join(file)).unwrap();
    }
    assert!(run(&e, OPEN).stderr.is_empty());
    assert!(e.home.join(SKILL).exists());
}

#[test]
fn parallel_workspace_opens_preserve_disabled_and_custom_hooks() {
    let e = fixture();
    run(&e, INSTALL);
    let path = e.home.join(AGY);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let custom = r#"{"aw-outputs":{"enabled":false,"SessionStart":[{"command":"wrapper"}]}}"#;
    fs::write(&path, custom).unwrap();
    agy(&e);
    run(&e, OPEN);
    assert_eq!(fs::read_to_string(&path).unwrap(), custom);
    fs::remove_file(&path).unwrap();
    let children: Vec<_> = (0..6)
        .map(|_| {
            cmd(&e)
                .args(OPEN)
                .stdout(std::process::Stdio::null())
                .spawn()
                .unwrap()
        })
        .collect();
    for mut child in children {
        assert!(child.wait().unwrap().success());
    }
    check_hooks(&e);
}

#[test]
fn create_repairs_a_partial_provider_and_doctor_is_read_only() {
    let e = fixture();
    run(&e, INSTALL);
    agy(&e);
    let path = e.home.join(AGY);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let partial = json!({"aw-outputs":{"Stop":[{"type":"command","command":"aw hook --agent antigravity --event Stop"}]}});
    fs::write(&path, partial.to_string()).unwrap();
    let doctor = String::from_utf8(run(&e, &["doctor"]).stdout).unwrap();
    assert!(
        doctor.contains("update pending") && doctor.contains("missing or invalid SessionStart")
    );
    assert!(doctor.contains("aw install all") && !doctor.contains("aw install hooks"));
    assert_eq!(fs::read_to_string(&path).unwrap(), partial.to_string());
    fs::create_dir_all(e.install_dir.join("base/default")).unwrap();
    run(&e, &["create", "another"]);
    check_hooks(&e);
    let doctor = String::from_utf8(run(&e, &["doctor"]).stdout).unwrap();
    assert!(doctor
        .lines()
        .any(|l| l.starts_with("antigravity") && l.contains("hooks configured")));
}

#[test]
fn custom_hook_wrapper_and_malformed_data_are_never_replaced() {
    let e = fixture();
    run(&e, INSTALL);
    let path = e.home.join(".claude/settings.json");
    for custom in [
        r#"{"hooks":{"SessionStart":[{"hooks":[{"type":"command","command":"env CUSTOM=1 aw hook --agent claude --event SessionStart"}]}]}}"#,
        r#"{"hooks":{"PreToolUse":{}}}"#,
        r#"{"disableAllHooks":true}"#,
    ] {
        fs::write(&path, custom).unwrap();
        let result = cmd(&e).args(INSTALL).output().unwrap();
        assert!(!result.status.success());
        assert_eq!(fs::read_to_string(&path).unwrap(), custom);
    }
}

#[test]
fn stock_250_manager_binding_gets_a_config_check_before_opening_rex() {
    let e = fixture();
    run(&e, INSTALL);
    let path = e.home.join(REX);
    let expected = fs::read_to_string(&path).unwrap();
    let mut old = expected.clone();
    let start = old.find("    local ready = rex.exec(").unwrap();
    let end = start + old[start..].find("    rex.session.new_layer{").unwrap();
    old.replace_range(start..end, "");
    fs::write(&path, old).unwrap();
    fs::remove_file(e.install_dir.join("integrations.json")).unwrap();
    run(&e, OPEN);
    assert_eq!(fs::read_to_string(path).unwrap(), expected);
}
