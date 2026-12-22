use super::*;
use serde_json::{json, Value};

// Sample native attention state for all live terminals in one round trip.
// Never copy command lines or terminal contents into the dashboard cache.
pub(super) fn sample(jobs: &[Worker]) -> Result<std::collections::HashMap<String, String>> {
    let live: Vec<_> = jobs
        .iter()
        .filter(|w| !w.block.is_empty() && w.code.is_none())
        .map(|w| (&w.sid, &w.block))
        .collect();
    let Some(first) = live.first() else {
        return Ok(Default::default());
    };
    let cmd = r#"
      local result={}
      for _, pair in ipairs(rex.args.jobs) do
        local function read(method)
          local ok, data=pcall(rex.call,"block.method",{session_id=pair[1],block_id=pair[2],method=method})
          if ok then return data end
        end
        local process=read("process")
        local state="working"
        if not process then state="gone"
        elseif process.last_exit then state="exit"
        else
          for _, r in ipairs((read("program_status") or {}).records or {}) do
            if not r.owner or r.owner.pid==(process.foreground or {}).pid then
              state=r.state or state
              break
            end
          end
        end
        result[pair[2]]=state
      end
      return result
    "#;
    Ok(serde_json::from_value(rex::query(&[
        "do",
        "--autostart=false",
        "--timeout",
        "2s",
        "-s",
        first.0,
        "-e",
        cmd,
        "--args",
        &json!({"jobs":live}).to_string(),
        "--json",
    ])?)?)
}

impl Worker {
    pub(super) fn abandoned(&self) -> Result<bool> {
        let lease = File::options().write(true).open(self.path("lease")?)?;
        if lease.try_lock().is_err() {
            return Ok(false);
        }
        if let Ok(exit) = fs::metadata(self.path("exit")?) {
            // The supervisor exits just before login. After that handoff a
            // live process with a reused Rex block ID may be a restored shell.
            return Ok(exit.modified()?.elapsed().unwrap_or_default() > Duration::from_secs(3));
        }
        Ok(now_epoch().saturating_sub(self.started) > 10)
    }
    fn owns_terminal(&self) -> Result<()> {
        ensure!(
            self.code.is_none() && fs::read_to_string(self.path("block")?)? == self.block,
            "worker no longer owns this terminal"
        );
        if self.path("exit")?.exists() || self.abandoned()? {
            let process = self.api(
                "block.method",
                json!({"block_id":self.block,"method":"process"}),
            )?;
            ensure!(
                process["last_exit"].is_object(),
                "live terminal does not belong to this worker"
            );
        }
        Ok(())
    }
    pub(super) fn close_block(&self) -> Result<()> {
        self.api(
            "block.close",
            json!({"block_id":self.block,"undoable":false}),
        )?;
        Ok(())
    }
    fn api(&self, method: &str, args: Value) -> Result<Value> {
        rex::query(&[
            "api",
            "call",
            "--autostart=false",
            "-s",
            &self.sid,
            "--timeout",
            "2s",
            method,
            &args.to_string(),
        ])
    }
    pub(super) fn create_terminal(&mut self) -> Result<()> {
        let mut command = rex::terminal_env(None);
        command.extend([
            env::current_exe()?
                .to_str()
                .context("invalid path")?
                .to_owned(),
            "_worker-runner".into(),
            self.id.clone(),
        ]);
        let args = json!({
            "flavor":"com.superlogical.terminal.shell","label":format!("worker-{}",self.id),
            "idempotency_key":self.id,
            "options":{"shell":"none","command":command,"cwd":env::current_dir()?,
                "size":{"columns":110,"rows":32},"exit":{"on_completion":false}}
        });
        // Rex deduplicates retries with the same key after a lost reply.
        let res = self
            .api("session.new_block", args.clone())
            .or_else(|_| self.api("session.new_block", args))?;
        self.block = res["block_id"]
            .as_str()
            .filter(|b| rex::valid_block(b))
            .context("missing worker block")?
            .into();
        Ok(())
    }

    pub(super) fn capture(&self) -> Result<Vec<u8>> {
        self.owns_terminal()?;
        let data = rex::run(&[
            "capture",
            "--autostart=false",
            "-s",
            &self.sid,
            "-b",
            &self.block,
            "--trim",
            "--timeout",
            "3s",
        ])?;
        let bytes = data.as_bytes();
        Ok(bytes[bytes.len().saturating_sub(process::LIMIT)..].to_vec())
    }

    fn placement(&self) -> Result<Option<Value>> {
        ensure!(
            !self.sid.is_empty() && rex::valid_block(&self.block),
            "headless worker has no terminal"
        );
        let v = self.api("session.list_blocks", json!({}))?;
        let items = v["blocks"].as_array().context("missing block list")?;
        Ok(items.iter().find(|b| b["block_id"] == self.block).cloned())
    }

    pub(super) fn poll_terminal(&mut self) -> Result<()> {
        let process = self.api(
            "block.method",
            json!({"block_id":self.block,"method":"process"}),
        );
        let _guard = self.lock()?;
        *self = read(&self.id)?;
        if self.code.is_some() {
            return Ok(());
        }
        match process {
            Ok(data) => {
                if data["last_exit"].is_object() {
                    self.close_terminal(false)?;
                } else if self.abandoned()? {
                    self.finish(125)?;
                }
            }
            Err(e) => {
                if !rex::running_sessions()?
                    .iter()
                    .any(|s| s.session_id == self.sid)
                    || self.placement()?.is_none()
                {
                    self.finish(125)?;
                } else {
                    return Err(e);
                }
            }
        }
        Ok(())
    }

    pub(super) fn close_terminal(&mut self, stop: bool) -> Result<()> {
        self.owns_terminal()?;
        let Some(placement) = self.placement()? else {
            return self.finish(125);
        };
        let process = self.api(
            "block.method",
            json!({"block_id":self.block,"method":"process"}),
        )?;
        let code = fs::read_to_string(self.path("exit")?)
            .ok()
            .and_then(|s| s.parse::<i64>().ok())
            .or_else(|| process["last_exit"].as_object().map(|_| 125));
        ensure!(stop || code.is_some(), "worker still running");
        let data = match self.capture() {
            Ok(data) => data,
            Err(e) if stop => format!("Terminal capture unavailable: {e}").into_bytes(),
            Err(e) => return Err(e.context("retaining terminal for capture retry")),
        };
        atomic(&self.path("log")?, &data)?;
        if placement["placement"] == "placed" {
            self.hide()?;
        }
        self.close_block()?;
        if stop && code.is_none() {
            File::create(self.path("stop")?)?;
        }
        self.finish(
            code.filter(|c| *c >= 0)
                .unwrap_or(if stop { 130 } else { 125 }) as i32,
        )
    }

    fn zoom(&self, on: bool) -> Result<()> {
        rex::run(&[
            "zoom",
            "-s",
            &self.sid,
            "-b",
            &self.block,
            if on { "--on" } else { "--off" },
        ])?;
        Ok(())
    }
    fn focus(&self, block: &str) -> Result<()> {
        rex::run(&["focus", "-s", &self.sid, block])?;
        Ok(())
    }
    pub fn attach(&self, anchor: &str, home: &str) -> Result<()> {
        let _guard = self.lock()?;
        let current = read(&self.id)?;
        ensure!(
            current.code.is_none() && current.block == self.block,
            "worker is finished"
        );
        ensure!(!self.block.is_empty(), "headless jobs only support preview");
        self.owns_terminal()?;
        let t = rex::target(anchor)?.context("anchor disappeared")?;
        ensure!(
            t.session_id == self.sid && anchor != self.block && rex::valid_block(home),
            "choose a pane in this workspace"
        );
        let b = self.placement()?.context("worker terminal closed")?;
        ensure!(b["placement"] == "detached", "worker already attached");
        atomic(&self.path("return")?, home.as_bytes())?;
        self.api(
            "session.move_block",
            json!({"block_id":self.block,"anchor_block_id":anchor,
            "direction":"vertical","side":"after","ratio":0.5}),
        )?;
        if let Err(e) = self.focus(&self.block).and_then(|_| self.zoom(true)) {
            let _ = self.hide();
            return Err(e);
        }
        Ok(())
    }

    fn hide(&self) -> Result<()> {
        // Only restore focus when the user is still looking at this worker.
        let view = self.api("session.view", json!({}))?;
        let focused = view["windows"].as_array().is_some_and(|windows| {
            windows.iter().any(|w| {
                w["window_id"] == view["active_window_id"] && w["focused_block_id"] == self.block
            })
        });
        let _ = self.zoom(false);
        self.api("session.detach_block", json!({"block_id":self.block}))?;
        if focused {
            if let Ok(home) = fs::read_to_string(self.path("return")?) {
                if rex::valid_block(&home) {
                    let _ = self.focus(&home);
                }
            }
        }
        let _ = fs::remove_file(self.path("return")?);
        Ok(())
    }
    pub fn detach(&self) -> Result<()> {
        let _guard = self.lock()?;
        self.owns_terminal()?;
        if self
            .placement()?
            .is_some_and(|v| v["placement"] == "placed")
        {
            self.hide()?;
        }
        Ok(())
    }
}
