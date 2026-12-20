mod common;
use common::{aw_bin, sandbox_env, TestEnv};
use serde_json::{json, Value};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    process::{Command, Stdio},
};

fn setup() -> TestEnv {
    let env = TestEnv::new();
    for name in ["demo", "other"] {
        let root = env.workspaces_dir.join(name).join(".agent-workspace");
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("name"), name).unwrap();
    }
    fs::write(
        env.install_dir.join("rex-layout.yaml"),
        "enabled: true\noutputs: true\n",
    )
    .unwrap();
    env
}
fn cmd(env: &TestEnv) -> Command {
    let mut cmd = Command::new(aw_bin());
    cmd.env_clear()
        .envs(sandbox_env(env))
        .current_dir(env.workspaces_dir.join("demo"))
        .env("AW_OUTPUT_NOTIFY", "0")
        .env("PATH", format!("{}:/usr/bin:/bin", env.fake_bin.display()))
        .arg("output");
    cmd
}
fn run(env: &TestEnv, args: &[&str]) -> String {
    let result = cmd(env).args(args).output().unwrap();
    assert!(
        result.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    String::from_utf8(result.stdout).unwrap()
}
fn list(env: &TestEnv, filter: &[&str]) -> Vec<Value> {
    let args = [&["list", "--json"][..], filter].concat();
    serde_json::from_str(&run(env, &args)).unwrap()
}
fn destination(env: &TestEnv, item: &Value) -> Value {
    serde_json::from_str(&run(
        env,
        &["open", item["id"].as_str().unwrap(), "--dry-run"],
    ))
    .unwrap()
}
#[test]
fn separate_conversations_reused_panes_and_workspaces() {
    let env = setup();
    for (agent, id, url) in [
        ("codex", "one", "https://github.com/o/r/pull/2"),
        ("claude", "two", "https://x.notion.site/page"),
        (
            "antigravity",
            "three",
            "https://team.atlassian.net/browse/A-11",
        ),
    ] {
        for _ in 0..2 {
            run(
                &env,
                &[
                    "add",
                    "--agent",
                    agent,
                    "--session",
                    id,
                    "--pane",
                    "block:same",
                    url,
                ],
            );
        }
    }
    let all = list(&env, &["--all"]);
    assert_eq!(all.len(), 3);
    assert_eq!(
        all.iter()
            .map(|i| i["kind"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["jira", "notion", "pr"]
    );
    assert_eq!(list(&env, &["--pane", "block:same"]), all[..1]);
    assert_eq!(list(&env, &["--session", "one"]), all[2..]);
    assert!(list(&env, &["--all", "--root", "../other"]).is_empty());
    assert_eq!(destination(&env, &all[2])["web"], all[2]["target"]);
}

#[test]
fn safe_routing_and_removal_never_executes_or_deletes() {
    let env = setup();
    for (file, kind, action) in [
        ("thing.pdf", "pdf", "open"),
        ("my page.html", "html", "open"),
        ("edit.mov", "video", "open"),
        ("song.wav", "audio", "open"),
        ("a.png", "image", "open"),
        ("budget.xlsx", "sheet", "open"),
        ("a.command", "file", "reveal"),
        ("out.zip", "archive", "reveal"),
    ] {
        let path = env.workspaces_dir.join("demo").join(file);
        fs::write(&path, "test").unwrap();
        run(&env, &["add", file]);
        let item = &list(&env, &[])[0];
        assert_eq!(item["kind"], kind);
        assert_eq!(destination(&env, item)[action], item["target"]);
        run(&env, &["remove", item["id"].as_str().unwrap()]);
        assert!(path.exists());
    }
    for target in [
        "file:///etc/passwd",
        "javascript:alert(1)",
        "https://user:secret@example.org",
        "https://example.org/?token=secret",
        "bad://test",
        "missing.pdf",
    ] {
        assert!(!cmd(&env)
            .args(["add", target])
            .output()
            .unwrap()
            .status
            .success());
    }
    run(&env, &["add", "--kind", "html", "a.command"]);
    let item = &list(&env, &[])[0];
    assert!(destination(&env, item)["reveal"].is_string());
    fs::remove_file(env.workspaces_dir.join("demo/a.command")).unwrap();
    assert!(!cmd(&env)
        .args(["open", item["id"].as_str().unwrap(), "--dry-run"])
        .output()
        .unwrap()
        .status
        .success());
}

#[test]
fn branch_report_escapes_markup_and_does_not_switch_branches() {
    let env = setup().with_fake_remote("repo");
    let repo = env.workspaces_dir.join("demo/repo");
    assert!(Command::new("git")
        .args(["clone", "-q"])
        .arg(env.remotes_dir.join("repo.git"))
        .arg(&repo)
        .status()
        .unwrap()
        .success());
    assert!(Command::new("git")
        .current_dir(&repo)
        .args(["branch", "feature/report"])
        .status()
        .unwrap()
        .success());
    run(
        &env,
        &[
            "add",
            "--kind",
            "branch",
            "--repo",
            "repo",
            "--title",
            "<script>alert(1)</script>",
            "feature/report",
        ],
    );
    let item = &list(&env, &[])[0];
    let doc = fs::read_to_string(destination(&env, item)["open"].as_str().unwrap()).unwrap();
    assert!(
        doc.contains("feature/report")
            && doc.contains("&lt;script&gt;")
            && !doc.contains("<script>")
    );
    assert_eq!(
        Command::new("git")
            .current_dir(&repo)
            .args(["branch", "--show-current"])
            .output()
            .unwrap()
            .stdout,
        b"main\n"
    );
    assert!(!cmd(&env)
        .args([
            "add",
            "--kind",
            "branch",
            "--repo",
            "repo",
            "does-not-exist"
        ])
        .output()
        .unwrap()
        .status
        .success());
}

#[test]
fn hooks_only_emit_in_managed_workspaces_and_persist_explicit_records() {
    let env = setup();
    let root = env.workspaces_dir.join("demo");
    // The first synchronous capability probe is enough to detect a leak.
    // Never let this fixture reach the developer's installed Cheers.
    let shim = env.fake_bin.join("cheers");
    fs::write(&shim, "#!/bin/sh\n: > \"$HOME/cheers-called\"\n").unwrap();
    fs::set_permissions(&shim, fs::Permissions::from_mode(0o755)).unwrap();
    let hook = |agent: &str, event: &str, payload: Value| {
        let out = env.run_with_stdin(
            &["hook", "--agent", agent, "--event", event],
            &payload.to_string(),
        );
        assert!(out.status.success(), "{:?}", out);
        String::from_utf8(out.stdout).unwrap()
    };
    for agent in ["codex", "claude"] {
        let data = json!({"session_id":"abc","cwd":root});
        assert!(hook(agent, "SessionStart", data.clone()).is_empty());
        assert!(hook(agent, "UserPromptSubmit", data).contains("aw output add"));
        assert!(hook(
            agent,
            "UserPromptSubmit",
            json!({"session_id":"else","cwd":env.home})
        )
        .is_empty());
    }
    let cfg = json!({"conversationId":"child","rootConversationId":"root","workspacePaths":[root]});
    let msg = hook("antigravity", "SessionStart", cfg);
    assert!(msg.contains("injectSteps") && msg.contains("--session root"));
    hook(
        "codex",
        "Stop",
        json!({"session_id":"abc","cwd":root,"last_assistant_message":"citation https://foo.example/\nAW_OUTPUT bad\nAW_OUTPUT {\"target\":\"https://test.example/demo\",\"title\":\"Demo\"}"}),
    );
    assert_eq!(list(&env, &["--all"]).len(), 1);
    assert_eq!(list(&env, &["--session", "abc"])[0]["title"], "Demo");
    assert!(!env.home.join("cheers-called").exists(), "test hook called Cheers");
}
#[test]
fn antigravity_setup_preserves_other_hooks() {
    let env = setup();
    let cfg = env.home.join(".gemini/config/hooks.json");
    fs::create_dir_all(cfg.parent().unwrap()).unwrap();
    fs::write(&cfg, r#"{"keep":{"enabled":false}}"#).unwrap();
    for _ in 0..2 {
        assert!(env
            .run(&["install", "hooks", "--agent", "antigravity"])
            .status
            .success());
    }
    let obj: Value = serde_json::from_slice(&fs::read(cfg).unwrap()).unwrap();
    assert_eq!(obj["keep"]["enabled"], false);
    assert_eq!(
        obj["aw-outputs"]["SessionStart"].as_array().unwrap().len(),
        1
    );
}
#[test]
fn concurrent_writers_keep_all_records() {
    let env = setup();
    let jobs: Vec<_> = (0..14)
        .map(|i| {
            cmd(&env)
                .args(["add", &format!("https://test.example/{i}")])
                .stdout(Stdio::null())
                .spawn()
                .unwrap()
        })
        .collect();
    for mut job in jobs {
        assert!(job.wait().unwrap().success());
    }
    assert_eq!(list(&env, &["--all"]).len(), 14);
}
#[test]
fn cheers_arguments_are_data_and_duplicates_are_silent() {
    let env = setup();
    let shim = env.fake_bin.join("cheers");
    fs::write(
        &shim,
        r#"#!/bin/sh
if test "$2" = "--help"; then echo --thread; exit; fi
printf '%s\n' "$@" >> "$HOME/banner"
"#,
    )
    .unwrap();
    fs::set_permissions(&shim, fs::Permissions::from_mode(0o755)).unwrap();
    for _ in 0..2 {
        let result = cmd(&env)
            .env("AW_OUTPUT_NOTIFY", "1")
            .env("AW_DASH_NOTIFY", "1")
            .args([
                "add",
                "--title",
                "$(touch should-not-run)",
                "https://example.org/ok",
            ])
            .output()
            .unwrap();
        assert!(result.status.success());
    }
    for _ in 0..50 {
        if env.home.join("banner").exists() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let banner = fs::read_to_string(env.home.join("banner")).unwrap();
    assert_eq!(banner.matches("--id=").count(), 1);
    assert!(
        banner.contains("--thread=aw-")
            && banner.contains("--open=https://example.org/ok")
            && banner.contains("--message=$(touch should-not-run)")
    );
    assert!(!banner.contains("--execute"));
}
