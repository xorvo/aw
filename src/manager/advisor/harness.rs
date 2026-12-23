//! Short-lived manager processes. The workspace, Rex and the agent's usual
//! tools are deliberately absent. Only the CLI itself handles authentication.
use super::{Agent, Provider, GUIDE};
use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Value};
use std::{
    env,
    io::{BufRead, BufReader, Read, Write},
    os::unix::process::CommandExt,
    process::{ChildStdin, ChildStdout, Command, Stdio},
    sync::mpsc,
    time::Duration,
};

pub(super) struct Reply {
    pub text: String,
    pub model: Option<String>,
}

pub(super) fn run(agent: &Agent, input: Value) -> Result<Reply> {
    let dir = tempfile::Builder::new().prefix("aw-manager-").tempdir()?;
    let mut cmd = Command::new(agent.bin.as_ref().context("missing manager executable")?);
    cmd.current_dir(dir.path())
        .env_clear()
        .process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    for key in ["HOME", "PATH", "TMPDIR", "USER", "LANG", "LC_ALL"] {
        if let Some(v) = env::var_os(key) {
            cmd.env(key, v);
        }
    }
    let model = agent.model.clone();
    match agent.provider {
        Provider::Codex => {
            cmd.args([
                "app-server",
                "--stdio",
                "--disable",
                "hooks",
                "--disable",
                "plugins",
                "--disable",
                "apps",
                "--disable",
                "shell_tool",
                "-c",
                "web_search=\"disabled\"",
            ]);
        }
        Provider::Claude => {
            cmd.args([
                "-p",
                "--safe-mode",
                "--restricted",
                "--strict-mcp-config",
                "--tools",
                "",
                "--disallowedTools",
                "*",
                "--disable-slash-commands",
                "--no-session-persistence",
                "--permission-mode",
                "dontAsk",
                "--output-format",
                "json",
                "--system-prompt",
                GUIDE,
            ]);
            if !model.is_empty() {
                cmd.args(["--model", &model]);
            }
        }
        _ => bail!("not a CLI manager"),
    }
    let mut child = cmd.spawn().context("cannot start manager CLI")?;
    let stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let provider = agent.provider;
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut pipe = Pipe {
            stdin,
            stdout: BufReader::new(stdout.take(4 * 1024 * 1024)),
        };
        let result = match provider {
            Provider::Codex => codex(&mut pipe, input, &model),
            _ => claude(pipe, input),
        };
        let _ = tx.send(result);
    });
    // Bound both writes and reads. Codex's server normally waits for more
    // requests after turn/completed. Reap it even on a malformed response.
    let result = rx.recv_timeout(Duration::from_secs(75));
    // Closing stdin ordinarily shuts the server down. Give it time to
    // release its state before terminating a stalled process group.
    if matches!(result, Ok(Ok(_))) {
        for _ in 0..25 {
            if let Some(status) = child.try_wait()? {
                ensure!(status.success(), "manager CLI exited unsuccessfully");
                return result.context("manager disconnected")?;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    // SAFETY: process_group(0) made this unreaped child its own group leader.
    unsafe {
        libc::kill(-(child.id() as i32), libc::SIGKILL);
    }
    child.wait()?;
    result.context("manager timed out or disconnected")?
}

struct Pipe {
    stdin: ChildStdin,
    stdout: BufReader<std::io::Take<ChildStdout>>,
}
impl Pipe {
    fn send(&mut self, value: Value) -> Result<()> {
        writeln!(self.stdin, "{value}")?;
        Ok(())
    }
    fn next(&mut self) -> Result<Value> {
        let mut line = String::new();
        ensure!(
            self.stdout.read_line(&mut line)? > 0,
            "manager CLI disconnected or response too large"
        );
        serde_json::from_str(&line).context("invalid manager response")
    }
    fn response(&mut self, id: u8) -> Result<Value> {
        loop {
            let msg = self.next()?;
            ensure!(
                msg["method"].is_null() || msg["id"].is_null(),
                "unexpected request from Codex"
            );
            if msg["id"] == id {
                return Ok(msg);
            }
        }
    }
}

fn codex(pipe: &mut Pipe, mut input: Value, model: &str) -> Result<Reply> {
    pipe.send(json!({"id":1,"method":"initialize","params":{
        "clientInfo":{"name":"aw_manager","version":env!("CARGO_PKG_VERSION")},
        "capabilities":{"experimentalApi":true}
    }}))?;
    ensure!(
        pipe.response(1)?["result"].is_object(),
        "cannot initialize Codex"
    );
    pipe.send(json!({"method":"initialized","params":{}}))?;
    let mut params = json!({
        "baseInstructions":GUIDE,"ephemeral":true,"environments":[],
        "isolatedDynamicTools":true,"dynamicTools":[],"approvalPolicy":"never","sandbox":"read-only"
    });
    // Older servers silently ignore unknown fields. Require the isolation-
    // specific validation error BEFORE supplying a turn or any workspace data.
    pipe.send(json!({"id":2,"method":"thread/start","params":params}))?;
    let check = pipe.response(2)?;
    ensure!(
        check["error"]["code"] == -32600
            && check["error"]["message"].as_str().is_some_and(|s| s
                .contains("isolated dynamic tools")
                && s.contains("developerInstructions")),
        "cannot verify isolated tools. Update Codex or choose another manager"
    );
    params["developerInstructions"] =
        json!("Use only the supplied JSON evidence. Reply in plain text.");
    if !model.is_empty() {
        params["model"] = json!(model);
    }
    pipe.send(json!({"id":3,"method":"thread/start","params":params}))?;
    let start = pipe.response(3)?;
    let result = &start["result"];
    ensure!(
        result["thread"]["ephemeral"] == true,
        "Codex did not start an isolated thread"
    );
    let id = result["thread"]["id"]
        .as_str()
        .context("missing Codex thread")?;
    let resolved = result["model"].as_str().context("missing Codex model")?;
    input["manager"] = json!(format!("codex · {resolved}"));
    pipe.send(json!({"id":4,"method":"turn/start","params":{"threadId":id,
        "input":[{"type":"text","text":input.to_string()}]}}))?;
    let mut answer = None;
    loop {
        let msg = pipe.next()?;
        ensure!(
            msg["error"].is_null() && (msg["id"].is_null() || msg["method"].is_null()),
            "Codex rejected the request. Check codex login status"
        );
        let p = &msg["params"];
        match msg["method"].as_str() {
            Some("item/completed") if p["threadId"] == id => {
                let item = &p["item"];
                match item["type"].as_str() {
                    Some("agentMessage") => answer = item["text"].as_str().map(String::from),
                    Some("reasoning" | "userMessage") => {}
                    _ => bail!("unexpected item in isolated manager"),
                }
            }
            Some("turn/completed") if p["threadId"] == id => {
                ensure!(
                    p["turn"]["status"] == "completed",
                    "Codex failed. Check codex login status and model"
                );
                return Ok(Reply {
                    text: answer.context("no Codex answer")?,
                    model: Some(resolved.into()),
                });
            }
            Some("error") if p["willRetry"] != true => {
                bail!("Codex unavailable. Check codex login status and model")
            }
            _ => {}
        }
    }
}

fn claude(mut pipe: Pipe, input: Value) -> Result<Reply> {
    pipe.send(input)?;
    drop(pipe.stdin);
    let msg: Value = serde_json::from_reader(pipe.stdout)
        .context("Claude Code unavailable. Update Claude Code and run claude auth login")?;
    ensure!(
        msg["type"] == "result" && msg["subtype"] == "success" && msg["is_error"] == false,
        "Claude Code failed. Check the model or run claude auth login"
    );
    let model = msg["modelUsage"]
        .as_object()
        .filter(|m| m.len() == 1)
        .and_then(|m| m.keys().next().cloned());
    Ok(Reply {
        text: msg["result"].as_str().context("no Claude response")?.into(),
        model,
    })
}
