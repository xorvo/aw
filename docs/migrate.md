# Upgrading to aw 2.0

You can keep using tmux. Installing v2 leaves your sessions and saved
preference alone. To keep tmux as the default even when inside Rex,
run `aw backend tmux`.

Two v1 features have been retired. Remove the [old web service](../README.md#removing-the-old-login-item)
with the v1 binary if it was installed. The interactive Space menu is
gone. [Hammerspoon](hammerspoon.md) still uses `aw switch --json` for
recent work. Use `aw dash` for search, older workspaces and creation.

## Move live agents to Rex

1. Upgrade with `brew upgrade aw` or `aw self update`. Check that
   `aw --version` shows v2 in both terminals. Open Rex on the **same
   machine and account** with access to the same repos, agent CLIs,
   settings and local conversation files. Unset any `AW_BACKEND`
   override so the saved preference takes effect.
2. Run `aw install hooks`. Let agents finish, answer pending requests
   and save any text in progress. In Pi, use `/reload` to load the new
   extension. Keep the original sessions open and idle.
3. From a shell connected to the source tmux server, run
   `aw migrate --dry-run`. Review each pane, conversation ID and directory. This reads
   the running servers without writing a snapshot or launching agents.
   If you have already lost the tmux server, review
   `AW_BACKEND=tmux aw resurrect --dry-run` and [recover the source](resurrect.md)
   first.
4. Run `aw migrate`. Keep both terminals idle until it finishes.
   The command writes a recovery snapshot, starts Rex sessions and
   waits for each agent to confirm the same conversation ID in its new
   block. It checks the live blocks and saves the Rex recovery manifest
   before setting the default to Rex.
5. After success run `aw install all` and `rex config reload`, then reload
   Hammerspoon if installed. Check `aw backend`, `aw dash` and a few
   conversations before closing any old panes. Enable **Settings →
   General → Remote Control** in Rex.app for Hammerspoon jumps.

**Use one copy of a conversation at a time.** Both terminals can access
the same history and working tree. Leave the old copy idle or exit it
normally after checking the new one. Migration never kills a pane.

## What moves

Each live `aw-<workspace>` becomes a Rex session. Windows become tabs,
with helpers split beside the original lead. Shells open in their current
directories. Pins on migrated workspaces and parked panes carry over.
Personal sessions and dashboard sidebars stay in tmux. Programs, shell
variables, scrollback, unsent text and exact pane geometry stay there too.

Claude, Codex, OpenCode and Kimi need a conversation ID. Pi needs its
saved session file. OpenCode and Kimi require manually wired hooks.
The agent owns the transcript. Keep its data directory and normal
backups. The migration snapshot contains IDs and paths, without the
conversation contents.

The default rate is five agent launches per minute. Change it with
`--per-minute N` or `agent_config.resurrect_per_minute` in
`config.yaml`. Zero disables pacing. The 30-second confirmation timeout
starts after the last launch. Use `--timeout 90` for slow startups.

## If migration stops

- **Missing ID or stale state** — refresh the source hooks and confirm
  the agent has a saved conversation. Let any active turn finish. A
  custom [resume command](resurrect.md#missing-sessions) must contain an
  unquoted `{session_id}` placeholder. `aw` quotes it. Migration refuses
  directory-based guesses such as `--last`.
- **Untracked foreground program** — save its work and return that pane
  to a shell. Enable hooks first if the program is an agent.
- **Existing Rex workspace or conversation** — inspect the matching
  session and recovery records. Resolve duplicates before starting.
  A pre-existing Rex session is never adopted based on its name.
- **Timeout or interrupted launch** — check the reported Rex blocks,
  including any trust or sign-in prompts. If an agent exited, resume the
  exact conversation in that same block with hooks enabled. Run
  `aw migrate` again. It checks the recorded blocks and only launches
  missing steps. A different ID, changed server, unexpected block or
  modified source inventory stops automatic continuation.

Progress lives in `$AW_STATE_DIR/rex/migration.json` (default
`~/.cache/aw/rex/migration.json`). The file maps tmux panes to their
original conversation IDs and new Rex blocks. Keep it while investigating
a partial migration. The original tmux manifest stays in place. After a
completed migration, use [`aw resurrect`](resurrect.md) for server restarts.

## Return to tmux

Stop using the Rex copies. Run `aw backend tmux` and `aw install all`
to restore the tmux integrations, then reload Hammerspoon if used.
If you continued a conversation in Rex, reopen its latest saved history
before sending another message in tmux. Switching the preference leaves
both sets of sessions and files intact.
