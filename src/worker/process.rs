use super::*;
use std::{
    io::Read,
    os::unix::{
        net::UnixStream,
        process::{CommandExt, ExitStatusExt},
    },
    process::{Command, Stdio},
    time::Instant,
};
pub(super) const LIMIT: usize = 128 * 1024;

fn owner(name: &str, requested: Option<(String, String)>) -> Result<(String, String, String)> {
    if let Some(w) = current()? {
        ensure!(
            w.root.file_name() == Some(name.as_ref()),
            "worker cannot change workspace"
        );
        return Ok((w.parent_agent, w.parent_session, w.parent_pane));
    }
    let expected = requested.or_else(|| {
        env::var("CODEX_THREAD_ID")
            .ok()
            .map(|s| ("codex".to_owned(), s))
    });
    if let Some(pane) = rex::current_pane() {
        if let Some(identity) = crate::output::pane_session(&pane) {
            if expected.as_ref().is_none_or(|pair| *pair == identity)
                && rex::location(&pane).is_ok_and(|(label, _)| label == format!("aw-{name}"))
            {
                return Ok((identity.0, identity.1, pane));
            }
        }
    }
    let (agent, session) = expected.unwrap_or_default();
    ensure!(
        !agent.chars().chain(session.chars()).any(char::is_control),
        "invalid parent identity"
    );
    Ok((agent, session, String::new()))
}

pub(super) fn launch(
    root: PathBuf,
    title: Option<String>,
    interactive: bool,
    parent: Option<(String, String)>,
    command: Vec<String>,
) -> Result<Worker> {
    let name = root
        .file_name()
        .unwrap()
        .to_str()
        .context("invalid workspace")?;
    let (parent_agent, parent_session, parent_pane) = owner(name, parent)?;
    let sid = if interactive {
        let matching: Vec<_> = rex::sessions()?
            .into_iter()
            .filter(|s| s.label == format!("aw-{name}"))
            .collect();
        ensure!(
            matching.len() == 1,
            "open exactly one Rex session for this workspace"
        );
        matching.into_iter().next().unwrap().session_id
    } else {
        String::new()
    };
    let program = Path::new(&command[0])
        .file_name()
        .context("missing program")?
        .to_string_lossy()
        .into_owned();
    let title = title.unwrap_or_else(|| program.clone());
    ensure!(
        !title.trim().is_empty()
            && !title.chars().chain(program.chars()).any(char::is_control)
            && title.len() <= 512,
        "invalid worker title"
    );
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(base()?)?;
    let temp = tempfile::Builder::new()
        .prefix("")
        .rand_bytes(12)
        .permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700))
        .tempdir_in(base()?)?;
    let id = temp
        .path()
        .file_name()
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();
    let mut w = Worker {
        id,
        title,
        program,
        root,
        parent_agent,
        parent_session,
        parent_pane,
        sid,
        block: String::new(),
        status: "working".into(),
        started: now_epoch(),
        code: None,
        finished: None,
    };
    let _guard = w.lock()?;
    File::create(w.path("lease")?)?;
    // Avoid putting prompts or shell arguments into Rex's saved commands.
    atomic(
        &w.path("launch")?,
        &serde_json::to_vec(&(
            command,
            env::var_os("PATH").map(|v| v.to_string_lossy().into_owned()),
        ))?,
    )?;
    if interactive {
        w.create_terminal()?;
    } else {
        let mut cmd = Command::new(env::current_exe()?);
        cmd.args(["_worker-runner", &w.id])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        // The helper should survive the caller's shell or tool invocation.
        unsafe {
            cmd.pre_exec(|| {
                if libc::setsid() < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        cmd.spawn()?;
    }
    let commit = (|| -> Result<()> {
        if !w.block.is_empty() {
            atomic(&w.path("block")?, w.block.as_bytes())?;
        }
        w.save()
    })();
    if let Err(e) = commit {
        if !w.block.is_empty() {
            let _ = w.close_block();
        }
        return Err(e);
    }
    let _ = temp.keep();
    Ok(w)
}

fn isolated(w: &Worker, args: &[String]) -> Command {
    let mut cmd = Command::new(&args[0]);
    cmd.args(&args[1..]);
    for (key, _) in env::vars_os() {
        let k = key.to_string_lossy();
        if k.starts_with("REX_")
            || k.starts_with("TMUX")
            || matches!(
                k.as_ref(),
                "CODEX_THREAD_ID"
                    | "CODEX_SESSION_ID"
                    | "CLAUDE_CODE_SESSION_ID"
                    | "CLAUDE_CODE_ENTRYPOINT"
                    | "CLAUDE_CODE_SSE_PORT"
            )
            || matches!(
                k.as_ref(),
                "OSC7577_TOKEN" | "CLAUDECODE" | "AW_PARENT_SESSION" | "AW_PARENT_AGENT"
            )
        {
            cmd.env_remove(key);
        }
    }
    cmd.env("AW_WORKER_ID", &w.id)
        .env("AW_PARENT_SESSION", &w.parent_session)
        .env("AW_PARENT_AGENT", &w.parent_agent)
        .env("AW_WORKSPACE", &w.root)
        .env("AGENT_WORKSPACE", &w.root)
        .env("AGENT_WORKSPACE_NAME", w.root.file_name().unwrap())
        .env("AW_OUTPUT_NOTIFY", "0")
        .env("AW_DASH_NOTIFY", "0");
    cmd
}

pub fn runner(id: &str) -> Result<()> {
    let folder = dir(id)?;
    let lease = File::options().write(true).open(folder.join("lease"))?;
    lease.try_lock()?;
    let guard = File::options().write(true).open(folder.join("lock"))?;
    guard.lock()?;
    let mut w = read(id)?;
    ensure!(w.code.is_none(), "worker is finished");
    let path = folder.join("launch");
    let (args, path_env): (Vec<String>, Option<String>) =
        serde_json::from_slice(&fs::read(&path)?)?;
    fs::remove_file(path)?;
    let mut cmd = isolated(&w, &args);
    if let Some(path) = path_env {
        cmd.env("PATH", path);
    }
    drop(guard);
    if !w.block.is_empty() {
        ensure!(
            rex::current_pane().as_deref() == Some(&w.block),
            "unexpected worker terminal"
        );
        // macOS login can report 0 even if the program failed. Record the
        // direct child's exit separately while Rex owns the terminal.
        let code = match cmd.spawn() {
            Ok(mut child) => {
                // Only the supervisor ignores keyboard interrupts. The
                // foreground child already inherited normal signal handling.
                unsafe {
                    libc::signal(libc::SIGINT, libc::SIG_IGN);
                }
                let status = child.wait()?;
                status
                    .code()
                    .unwrap_or_else(|| 128 + status.signal().unwrap_or(1))
            }
            Err(e) => {
                eprintln!("Could not run {}: {e}", w.program);
                127
            }
        };
        return atomic(&folder.join("exit"), code.to_string().as_bytes());
    }
    let result = if folder.join("stop").exists() {
        Ok(130)
    } else {
        supervise(cmd, &folder)
    };
    let code = match result {
        Ok(n) => n,
        Err(e) => {
            let _ = atomic(
                &folder.join("log"),
                format!("Could not run {}: {e}", w.program).as_bytes(),
            );
            127
        }
    };
    let _guard = w.lock()?;
    w.finish(code)
}

fn supervise(mut cmd: Command, dir: &Path) -> Result<i32> {
    use std::os::fd::OwnedFd;
    let (mut input, out) = UnixStream::pair()?;
    input.set_read_timeout(Some(Duration::from_millis(100)))?;
    cmd.stdin(Stdio::null())
        .stdout(OwnedFd::from(out.try_clone()?))
        .stderr(OwnedFd::from(out))
        .process_group(0);
    let mut child = cmd.spawn()?;
    drop(cmd);
    let mut buf = [0u8; 16384];
    let mut tail = vec![];
    let mut flush = Instant::now() - Duration::from_secs(1);
    let mut dirty = false;
    let mut exit = None;
    let mut drain = 0;
    loop {
        let n = match input.read(&mut buf) {
            Ok(0) => {
                if exit.is_some() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(40));
                0
            }
            Ok(n) => n,
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::Interrupted
                        | std::io::ErrorKind::WouldBlock
                        | std::io::ErrorKind::TimedOut
                ) =>
            {
                0
            }
            Err(_) => 0,
        };
        if n > 0 {
            tail.extend_from_slice(&buf[..n]);
            if tail.len() > LIMIT {
                tail.drain(..tail.len() - LIMIT);
            }
            dirty = true;
        }
        if dirty && flush.elapsed() >= Duration::from_millis(200) {
            let _ = atomic(&dir.join("log"), &tail);
            dirty = false;
            flush = Instant::now();
        }
        if exit.is_some() {
            drain += n;
            if n == 0 || drain > LIMIT * 8 {
                break;
            }
        } else {
            if dir.join("stop").exists() {
                // The group leader is our unreaped child. Never signal a
                // cached PID or an unrelated process after a restart.
                unsafe {
                    libc::kill(-(child.id() as i32), libc::SIGTERM);
                }
                std::thread::sleep(Duration::from_millis(250));
                unsafe {
                    libc::kill(-(child.id() as i32), libc::SIGKILL);
                }
            }
            exit = child.try_wait()?;
        }
    }
    atomic(&dir.join("log"), &tail)?;
    let status = exit.unwrap();
    Ok(status
        .code()
        .unwrap_or_else(|| 128 + status.signal().unwrap_or(1)))
}
