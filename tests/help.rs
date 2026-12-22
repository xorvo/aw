//! `-h` / `--help` print usage and exit 0, and the usage names every public
//! subcommand.

mod common;

use common::{capture, TestEnv};

fn run_help(arg: &str) -> (i32, String) {
    let env = TestEnv::new();
    let cap = capture(&env, &env.run(&[arg]));
    (cap.exit, cap.stdout)
}

#[test]
fn help() {
    let (exit, stdout) = run_help("--help");
    assert_eq!(exit, 0);
    insta::assert_snapshot!("help", stdout);
}

#[test]
fn help_dash_h() {
    let (exit, _) = run_help("-h");
    assert_eq!(exit, 0);
}

#[test]
fn help_mentions_all_public_subcommands() {
    let (_, help) = run_help("--help");
    for cmd in [
        "worker", "context", "instructions", "doctor", "backend", "layout", "output", "focus", "init", "create", "list", "start", "delete", "config", "edit-config",
        "edit-base", "sync", "reset", "open-home", "migrate", "resurrect", "snapshot",
        "switch", "dash", "hook", "shell-init", "completions", "install",
        "self",
    ] {
        assert!(help.contains(cmd), "help missing '{}':\n{}", cmd, help);
    }
}

#[test]
fn switch_is_json_only_and_points_interactive_users_to_dash() {
    let env = TestEnv::new();
    let plain = capture(&env, &env.run(&["switch"]));
    assert_eq!(plain.exit, 2);
    assert!(plain.stderr.contains("--json"), "{}", plain.stderr);
    let help = capture(&env, &env.run(&["switch", "--help"]));
    assert_eq!(help.exit, 0);
    assert!(help.stdout.contains("aw dash"));
}
