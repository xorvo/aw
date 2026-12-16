# Recovering agent sessions

Workspaces live on disk. When a Rex or tmux server restarts,
`aw resurrect` uses the saved manifest to recover missing sessions.

```bash
aw resurrect --dry-run   # show what would be restored
aw resurrect             # recreate sessions + resume agents (5/min)
aw snapshot              # save the live layout now (before a planned shutdown)
```

Moving live tmux sessions to Rex? Use [`aw migrate`](migrate.md).
Migration requires an exact conversation ID for every agent.

## Rex recovery

Rex can restore a session and its tabs while leaving Codex at a shell.
After a server restart, `aw` checks for a unique session with a shell
in the recorded directory and an exact Codex conversation ID. It opens
a background tab for recovery and leaves existing panes alone. Opening
the workspace or taking a snapshot first preserves these IDs.

Recovery skips live sessions with a running Codex or unreadable foreground
process. It also skips conversations with no ID and custom Codex commands
without `{session_id}`. If you have multiple sessions with the same name,
rename the extra sessions before retrying. Use `aw resurrect --dry-run`
to preview the commands.

## Missing sessions

For each lost session it recreates `aw-<workspace>` rooted in the workspace
directory, then types the agent's **resume command** into the fresh pane.
The agent CLIs persist conversations on disk, so the agent picks its
conversation back up. Agent hooks report their conversation id
(`session_id` in the hook payload), and when one was recorded the *exact*
conversation is reopened — precise even with several agent sessions in the
same directory. Without an id, the `--continue`-style fallback reopens the
directory's most recent conversation:

| Agent    | With recorded id            | Fallback               |
|----------|-----------------------------|------------------------|
| claude   | `claude --resume <id>`      | `claude --continue`    |
| codex    | `codex resume <id>`         | `codex resume --last`  |
| opencode | `opencode --session <id>`   | `opencode --continue`  |
| kimi     | `kimi --session <id>`       | `kimi --continue`      |
| pi       | `pi --session <file>`       | plain shell           |

Interactive-picker forms (bare `claude --resume`) are deliberately not the
default: resurrect runs with nobody at the keyboard. Override or disable
per agent in `config.yaml` — a `{session_id}` placeholder is substituted
(shell-quoted) when an id is available:

```yaml
agent_config:
  resume_commands:
    claude: "claude --resume {session_id} --verbose"
    codex: ""                      # plain shell, don't relaunch codex
```

Each recorded (agent, directory, conversation) triple gets its own pane;
only id-less duplicates in the same directory collapse, since the fallback
can only reopen that directory's latest conversation anyway. Panes that
shared a tmux window are rebuilt into one window, the original lead first
and its helpers split in beside it, so the dashboard still shows them as one
group ([dash.md](dash.md)). The manifest learns each pane's window from its
hooks and from every dash refresh; panes recorded before window tracking
existed each get a window of their own.

## Pacing

Starting a whole server's worth of agents at once trips the providers' rate
limits on new sessions, so launches are paced: at most **5 per rolling
minute** by default, most recently active session first, so the work you were
just doing comes back first. Each pane is created only when its agent is
allowed to start, so nothing sits as an idle shell waiting for its turn. The
run prints `[n/total]` per launch and a live countdown while it waits; the
dry run states the estimated duration.

```yaml
agent_config:
  resurrect_per_minute: 5   # 0 = no limit
```

`aw resurrect --per-minute N` overrides it for one run. The manifest is saved
after each restored session, so interrupting a long run keeps what it has
already brought back; sessions it never reached are restored by the next
`aw resurrect`.

## `aw snapshot` — planned shutdowns

The hook-driven manifest only knows about panes where agent hooks fired.
`aw snapshot` reads the live layout on demand from every window in
every `aw-*` session, including agents that never fired a hook (recognized
by their foreground command, or by what the manifest already recorded for
that pane under the same server — a resurrected agent nobody has typed into
yet). Run it before rebooting; after boot, `aw resurrect` rebuilds the lot.

Panes with nothing to resume — plain shells, or an agent `aw` cannot
identify (e.g. a freshly launched Claude that never fired a hook; its
native binary reports its version string as the foreground command) — are
**not** restored, and a session consisting only of such panes is dropped
rather than recreated as an empty shell.

The snapshot is authoritative for the server it sees: records it proves
were closed on purpose are dropped, while crash-survivor records from an
older server are left untouched.

## How it knows what existed

Every `aw hook` event and every session creation (`aw start`, dash open)
shadows the session into a durable manifest at
`~/.cache/aw/sessions.json` (`$AW_STATE_DIR/sessions.json`), keyed by
**session name** — unlike pane ids, which tmux reassigns on every server
restart. No extra daemon, no periodic snapshotting: the hooks that already
fire on every agent event keep it fresh.

## Deliberate kill vs. crash

Restoring sessions you closed on purpose would be worse than useless, so
each record carries the pid of the tmux server it was last seen under:

- Session missing, live server has the **same pid** → the server never died,
  so the session was closed on purpose → pruned from the manifest.
- Session missing, server gone or running under a **different pid** → crash
  survivor → restored.

This is also why opening a plain tmux session after a reboot doesn't erase
your recovery state: the new server's pid doesn't match, so the records are
left alone until you resurrect.

## What the dashboard shows afterwards

Pane state files (`~/.cache/aw/panes/*.json`) are keyed by tmux pane id, so
they die with the server and the dash garbage-collects them on its next
tick. To stop a restored agent from showing up with no history at all,
resurrect seeds a state file for each pane it creates, carrying the agent,
conversation id, and the **original pane's last-activity time** over from
the manifest. A session you last touched three days ago still reads `3d`
after a restore, not "just now".

Status resets to `idle`, and last event / last prompt come back empty — the
manifest never recorded those. The agent's first hook after the restore
fills them in.

Restored tmux panes are also stamped with `@aw_agent` and `@aw_session_id` (see
[dash.md](dash.md)) before the agent starts. The agent's own startup hook then
confirms them and adds `@aw_agent_pid`. Claude fires `SessionStart` on
`--resume` without waiting for input.

## What is *not* restored

Exact window layouts (a rebuilt window is re-tiled), scrollback, shell history, and processes other than the
recorded agents. The workspace files were never at risk — they live in
`~/agent-workspaces/<name>/` and survive any crash.
