mod common;
use common::{aw_bin, sandbox_env, TestEnv};
use serde_json::{json, Value};
use std::{fs, os::unix::fs::symlink, process::Command};

fn setup() -> TestEnv {
    let e = TestEnv::new();
    for name in ["alpha", "beta"] {
        let root = e.workspaces_dir.join(name);
        fs::create_dir_all(root.join(".agent-workspace")).unwrap();
        fs::create_dir_all(root.join("repo")).unwrap();
        fs::write(root.join(".agent-workspace/name"), name).unwrap();
    }
    e
}

fn cmd(e: &TestEnv) -> Command {
    let mut command = Command::new(aw_bin());
    command
        .env_clear()
        .envs(sandbox_env(e))
        .env("PATH", "/usr/bin:/bin")
        .env("EDITOR", "true")
        .current_dir(e.workspaces_dir.join("alpha/repo"));
    command
}

fn hook(e: &TestEnv, agent: &str, event: &str, data: &Value) -> String {
    let out = e.run_with_stdin(
        &["hook", "--agent", agent, "--event", event],
        &data.to_string(),
    );
    assert!(out.status.success(), "{out:?}");
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn preferences_follow_the_cwd_and_leave_shared_project_links_alone() {
    let e = setup();
    let root = e.workspaces_dir.join("alpha");
    let shared = e.home.join("shared");
    fs::write(&shared, "shared-project").unwrap();
    for file in ["CLAUDE.md", "AGENTS.md"] {
        symlink(&shared, root.join(file)).unwrap();
    }
    assert!(e
        .run(&["instructions", "edit", "--global"])
        .status
        .success());
    assert!(cmd(&e)
        .args(["instructions", "edit"])
        .status()
        .unwrap()
        .success());
    let global = e.install_dir.join("instructions.md");
    let local = root.join(".agent-workspace/instructions.md");
    for f in [&global, &local] {
        assert!(f.is_file());
    }
    fs::write(global, "personal-test").unwrap();
    fs::write(&local, "alpha-test").unwrap();
    let preview = cmd(&e).arg("instructions").output().unwrap();
    let text = String::from_utf8(preview.stdout).unwrap();
    assert!(text.find("aw output add").unwrap() < text.find("personal-test").unwrap());
    assert!(text.find("personal-test").unwrap() < text.find("alpha-test").unwrap());
    assert!(!text.contains("shared-project"));
    assert!(cmd(&e)
        .env("AW_INSTRUCTIONS", "0")
        .arg("instructions")
        .output()
        .unwrap()
        .stdout
        .is_empty());
    assert!(
        String::from_utf8(cmd(&e).arg("context").output().unwrap().stdout)
            .unwrap()
            .contains("alpha")
    );
    assert!(!e.run(&["context"]).status.success());
    for layout in [
        "enabled: false",
        "enabled: true\noutputs: false",
        "enabled: true\noutputs: true",
    ] {
        fs::write(e.install_dir.join("rex-layout.yaml"), layout).unwrap();
        for agent in ["claude", "codex", "opencode", "kimi"] {
            let response = hook(
                &e,
                agent,
                "UserPromptSubmit",
                &json!({"cwd":root.join("repo"),"session_id":"one"}),
            );
            let value: Value = serde_json::from_str(&response).unwrap();
            let s = value["hookSpecificOutput"]["additionalContext"]
                .as_str()
                .unwrap();
            assert!(s.contains("--session one") && s.contains("alpha-test"));
            assert!(!s.contains("aw notify"));
        }
    }
    let s = hook(
        &e,
        "claude",
        "UserPromptSubmit",
        &json!({"cwd":e.workspaces_dir.join("beta"),"session_id":"two"}),
    );
    assert!(s.contains("personal-test") && !s.contains("alpha-test"));
    fs::remove_file(&local).unwrap();
    symlink(&shared, &local).unwrap();
    assert!(!cmd(&e)
        .args(["instructions", "edit"])
        .output()
        .unwrap()
        .status
        .success());
    assert!(
        !String::from_utf8(cmd(&e).arg("instructions").output().unwrap().stdout)
            .unwrap()
            .contains("shared-project")
    );
    for file in ["CLAUDE.md", "AGENTS.md"] {
        assert_eq!(fs::read_link(root.join(file)).unwrap(), shared);
    }
    assert_eq!(fs::read_to_string(shared).unwrap(), "shared-project");
}

#[test]
fn agy_refreshes_only_when_context_changes() {
    let e = setup();
    let data = json!({"rootConversationId":"root","conversationId":"child","workspacePaths":[e.workspaces_dir.join("alpha")]});
    let run = || hook(&e, "antigravity", "PreInvocation", &data);
    assert!(run().contains("--session root"));
    assert!(run().is_empty());
    fs::write(e.install_dir.join("instructions.md"), "changed").unwrap();
    assert!(run().contains("changed"));
    assert!(run().is_empty());
}

#[test]
fn pi_uses_quoted_resume_paths() {
    let e = setup();
    let response = hook(
        &e,
        "pi",
        "before_agent_start",
        &json!({"cwd":e.workspaces_dir.join("alpha"),"session_id":"/tmp/agent's run.jsonl"}),
    );
    assert!(response.contains(r"--session '/tmp/agent'\''s run.jsonl'"));
}

#[test]
fn upgrade_and_doctor_preserve_custom_config() {
    let e = setup();
    let cfg = e.home.join(".gemini/config/hooks.json");
    fs::create_dir_all(cfg.parent().unwrap()).unwrap();
    let mut config = json!({"other":{"disabled":true}});
    for event in ["SessionStart", "Stop"] {
        config["aw-outputs"][event] = json!([{"type":"command","command":format!("aw hook --agent antigravity --event {event}")}]);
    }
    fs::write(&cfg, config.to_string()).unwrap();
    let install = || e.run(&["install", "hooks", "--agent", "antigravity"]);
    assert!(install().status.success());
    let mut updated: Value = serde_json::from_slice(&fs::read(&cfg).unwrap()).unwrap();
    assert!(updated["aw-outputs"]["PreInvocation"][0]["command"].is_string());
    assert_eq!(updated["other"], config["other"]);
    assert!(e.run(&["install", "skill"]).status.success());
    assert!(e.run(&["install", "skill"]).status.success());
    let doctor = String::from_utf8(e.run(&["doctor"]).stdout).unwrap();
    assert!(doctor
        .lines()
        .any(|l| l.starts_with("antigravity") && l.contains("hooks configured")));
    assert!(doctor
        .lines()
        .any(|l| l.starts_with("fallback") && l.contains("installed")));
    updated["aw-outputs"]["Stop"][0]["command"] = json!("my-custom-hook");
    fs::write(&cfg, updated.to_string()).unwrap();
    assert!(!install().status.success());
    assert_eq!(fs::read_to_string(cfg).unwrap(), updated.to_string());
    let skill = e.home.join(".agents/skills/aw-workspace/SKILL.md");
    fs::write(&skill, "custom").unwrap();
    assert!(!e.run(&["install", "skill"]).status.success());
    assert_eq!(fs::read_to_string(skill).unwrap(), "custom");
}
