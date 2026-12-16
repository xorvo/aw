# `aw dash` — agent dashboard

Track agents in your `aw` workspaces with Rex or tmux. `aw dash` shows their live state (working / waiting / idle) and
lets you jump straight into whichever pane needs you.

## Quick start

```bash
aw install all                 # one-shot: shell hook + agent hooks + backend bindings
# (or piecewise: aw install hooks --agent claude, etc.)

# In a session created by `aw start`, run a Claude / Codex / pi session
# as you normally would. Hooks fire automatically.

# In a Rex or tmux pane:
aw dash                        # full-screen popup TUI
# or bind it: prefix + a      (installed by `aw install tmux-bindings`)
```

## What's tracked

The dashboard combines live terminal data with agent hooks. In Rex,
`REX_BLOCK` identifies the pane and `aw` stores state under the `rex/`
subdirectory of its normal state directory. The table below shows the
tmux hook fields.

| Field | Source |
|---|---|
| `pane_id` (`%42`) | `$TMUX_PANE` at hook fire time |
| `session` | `tmux display-message -p '#{session_name}'` |
| `workspace` | `$AGENT_WORKSPACE_NAME` (set by `aw start`) |
| `agent` | passed by hook (claude / codex / pi) |
| `status` | mapped from event (see table below) |
| `last_event` | last event name fired |
| `last_activity` | unix epoch of last hook fire |
| `last_prompt` | from hook stdin payload (preserved across events) |
| `session_id` | conversation id from the hook payload |
| `agent_pid` | the agent process the last hook came from; a change means a new run |

## Event → status mapping

| Agent | Event | Status |
|---|---|---|
| claude | `SessionStart` | idle (kept as is on compaction) |
| claude | `UserPromptSubmit`, `PreToolUse` | working |
| claude | `Notification` | waiting |
| claude | `Stop` | idle |
| codex | `SessionStart` | idle |
| codex | `UserPromptSubmit`, `PreToolUse` | working |
| codex | `Stop` | idle |
| pi | `agent_start`, `input` | working |
| pi | `agent_end` | idle |

Unknown events are silent no-ops — a misconfigured hook can never break the
agent.

## Status, and when it expires

A hook that reports `working` expires after ten minutes of silence.
When the latest status comes from a live Rex program report, it stays
current until Rex changes or clears it. A long-running job keeps its
actual age. The Hammerspoon menu includes live working and waiting reports even
after 24 hours.

Stalled is not a guess about the cause, only a statement that the claim is no
longer good. It has its own glyph and colour on every surface and is counted
separately in the header and the status line. Nothing downgrades `waiting` or
`idle`, and a pane no hook has ever fired in has no claim to expire.

### One palette

The popup and sidebar share the colours in `dash::render::shown_rgb`.

| State | Colour | Why |
|---|---|---|
| waiting | red | the only one that wants you right now |
| working | amber | busy, nothing needed from you |
| stalled | purple | distinct from both, so it can't be misread as either |
| idle | green | finished, all clear |

## Spawned panes

Panes in a Rex tab or tmux window form a group. Rex block IDs carry
no ordering information. The lead is the first known agent with activity
in Rex's pane list, followed in preference by other known agents and
then shells. On tmux the oldest pane has the lowest numeric ID and leads
the group.

### Folding

Helpers are **folded away by default**, and the lead carries a dim `+N` badge
counting them. You monitor sub-agents, you don't drive them, so a window of
thirteen helpers used to mean thirteen presses of `j` to reach the next agent
you actually talk to. `Space` on the lead unfolds the group; `Space` again
folds it.

`+N` counts what is folded, not what exists, so it disappears once the group is
open. It is paid for out of the name column, like the indent, so no column moves.

Two helpers are never folded: a **waiting** one and a **stalled** one. A
sub-agent that stops on a permission prompt can only be answered in its own
pane, so hiding that row would hide the one thing you have to act on. They keep
their own row and are not counted in `+N`.

The fold key asks the snapshot whether a lead has helpers, not the row's `+N`.
Reading the badge would make folding a one-way door: the badge is zero once the
group is open, so the guard would refuse to fold it back.

### Indentation

`aw dash` shows the whole group, each lead followed by what it spawned. A
spawned pane carries a dim `│` gutter, and its **whole** left edge shifts three
columns — status glyph included. An earlier version indented only the name and
left every glyph in one column, which made the rows read as a flat list of
siblings no matter what marker they carried. The name column narrows by the
same three, so the age and prompt columns stay aligned across both kinds of row.

The status-grouped sidebar deliberately does *not* indent. It sorts panes by
what they are doing, so a busy helper appears under `WORKING` while its waiting
lead is up under `NEEDS YOU`. An indent there would point at an unrelated row.
That split is what lets the popup indent unconditionally: it is the only surface
that renders panes grouped by workspace.

`aw switch --json` lists leads only. Its `N spawned` count includes every helper.
The dashboard counts just the helpers that are currently folded.

## When state files are removed

A pane's state file is deleted once its pane is gone, which keeps the cache from
growing forever. The check is deliberately paranoid: absence from the bulk
`list-panes` reply is only a suspicion, and tmux is asked again about that pane
specifically before anything is unlinked.

The reason is that the deletion is silent and unrecoverable. Nothing rebuilds a
removed file until the pane's agent happens to fire another hook, so a wrong
delete makes a busy agent look like it has never done anything — it drops out of
the Hammerspoon menu, and its age reads `—` in `aw dash`. An earlier
version only refused to act on a completely *empty* listing, which left a
partial or short reply able to destroy state for live panes.

Every decision is appended to `<state>/gc.log` (self-capping at 64 KB):

```
1790065878 pid=17497 drop %9500 (listing=2 panes, tmux agrees)
1790065878 pid=17497 KEEP %17 — absent from a 2-pane listing but tmux says it is alive
```

Collection is gated on ownership before any of that: each state file records the
pid of the tmux server that wrote it, and a process only collects files stamped
with the server it is itself talking to. Files owned by another *running* server
are never touched, files owned by a dead one are cleaned up, and files with no
owner recorded are kept until a hook re-stamps them. That mirrors the rule the
resurrect manifest has always used, and it is what stops a process pointed at
the wrong state directory from deleting a live session's history.

A `KEEP` line means the bulk listing and tmux disagreed about the same pane.
That should never happen, and it is exactly the anomaly that used to destroy
state silently, so if files still go missing this log names the process and the
moment.

## Pane options (for tmux-side tooling)

`aw` stamps pane-local tmux options on every agent pane it knows about:

| Option | Meaning |
|---|---|
| `@aw_agent` | `claude`, `codex`, … |
| `@aw_session_id` | the agent's conversation id, when one is known |
| `@aw_agent_pid` | the agent process that reported them, when known |

```bash
tmux show-options -p -t "$pane" -v @aw_session_id
```

They exist so a key binding or status format can ask "what is in this pane?"
without knowing anything about the cache layout below. They are written by
`aw hook` on every event, including Claude's `SessionStart` (startup,
`--resume`, `/clear`, compaction), and by `aw resurrect` when it recreates a
pane, before its agent is running.

Options outlive the process that set them: a pane where Claude exited and
Codex started still holds whatever was there before the next hook ran, and a
bare shell holds it forever. So before acting on `@aw_session_id`, check that
the pane is running that agent now and that `@aw_agent_pid` is that process.
Resurrect leaves the pid unset, since the agent hasn't started yet; the agent's
first hook fills it in.

When the agent changes, or another process of the same agent takes the pane
(Codex exited and a new Codex started), `aw hook` drops the previous run's
conversation id instead of carrying it over, and unsets `@aw_session_id` and
`@aw_agent_pid` when it doesn't know them. A shell (no agent) gets nothing
written.

Claude's `SessionStart` hook is what keeps `@aw_session_id` right across
`/clear`. Installs from before it existed need `aw install hooks --agent
claude` once more to add it; re-running is safe.

For Claude, `session_id` is the conversation to fork or resume. Hooks fired
inside a Task sub-agent report the parent's `session_id`. Agent-team teammates
in tmux split-pane mode are separate Claude processes in panes of their own,
with their own ids; what in-process teammates report is unverified. A plain
`claude --resume <id>` keeps `<id>`, while `/clear` and `--fork-session`
switch to a new one (SessionStart reports the fork's new id). Checked on
Claude Code 2.1.330.

A `claude -p` that an agent runs as a tool inherits the pane's `$TMUX_PANE`,
so its hooks write to that pane too, under its own pid. That is one more
reason to check `@aw_agent_pid` against the pane's foreground process.

`aw` does not write `@claude_session_id`; that option belongs to a Claude
`SessionStart` hook outside aw, if you have one. If you read both, check both
against the live process: when `@claude_session_id` is set without `-t`, tmux
writes it to the active pane of the session's current window, not the pane
the hook ran in.

## State files

State lives at `~/.cache/aw/panes/<pane_id>.json` (overridable via
`$AW_STATE_DIR`). Writes are atomic (tempfile + rename). Parked sentinels
live alongside at `~/.cache/aw/parked/<pane_id>` — empty file = parked.

```json
{
  "schema_version": 1,
  "pane_id": "%42",
  "session": "aw-my-feature",
  "workspace": "my-feature",
  "cwd": "/Users/me/agent-workspaces/my-feature",
  "agent": "claude",
  "status": "working",
  "last_event": "UserPromptSubmit",
  "last_activity": 1736812345,
  "last_prompt": "fix the auth middleware"
}
```

## Key bindings (popup)

| Key | Action |
|---|---|
| `j` / `↓` | next pane |
| `k` / `↑` | prev pane |
| `Enter` | jump to a pane or open a dormant workspace |
| `c` | create a workspace and open it |
| `H` | show or hide dormant workspaces |
| `Tab` | toggle the pane preview (last 60 lines) |
| `/` | fuzzy filter on workspace + agent + last prompt |
| `p` | toggle parked (parked panes don't count toward "needs attention") |
| `n` | jump to oldest waiting pane (or idle if none waiting) |
| `r` | refresh |
| `Space` | fold / unfold the row under the cursor: a workspace header, or a lead's spawned helpers |
| `q` / `Esc` | quit |

## Finding an agent

Use the [Hammerspoon menu](hammerspoon.md) for recent work. Its
`aw switch --json` feed lists unparked lead agents by most recent
activity. Agents need recorded activity within the last 24 hours or a
live Rex working or waiting report. Plain shells and helpers stay out
of the menu.

Use `aw dash` for older panes and workspaces without a running session.
Press `/` to search, then `Enter` to jump or open a workspace. Press
`c` to create one. Space still folds groups inside the dashboard.

## Tmux bindings (installed by `aw install tmux-bindings`)

```tmux
bind-key a display-popup -E -w 80% -h 60% -b rounded -s bg=terminal -S bg=terminal "aw dash"
bind-key / display-popup -E -w 80% -h 60% -b rounded -s bg=terminal -S bg=terminal "aw dash --filter"
bind-key N run-shell "aw dash next-ready"
bind-key C-p run-shell "aw dash park"
bind-key o run-shell "aw dash sidebar"
```

Reinstall the bindings to remove the old Space popup from the config.
A running tmux server keeps existing bindings when you source a config.
If `tmux list-keys -T prefix Space` still shows `aw switch`, run
`tmux bind-key -T prefix Space next-layout` to restore the tmux default
or reapply your own binding.

## Other dashboard subcommands

| Command | Purpose |
|---|---|
| `aw dash json` | dump state snapshot to stdout (for scripts / external UIs) |
| `aw dash gc` | prune state files for tmux panes that no longer exist |
| `aw dash status-line` | one-line summary for tmux's `status-right` |
| `aw dash next-ready` | `switch-client` to oldest waiting / idle pane |
| `aw dash park [--pane <id>]` | toggle parked sentinel (default: current pane) |
| `aw dash sidebar` | pin a 42-col side pane on the left (`--side right` to flip): same keymap, grouped by status |

## Status-line wiring

Add to your `.tmux.conf`:

```tmux
set -g status-right '#(aw dash status-line) | %H:%M'
```

Output format:

- All idle / empty: nothing (transparent).
- Mixed: `⚡ 2 working  ⏸ 1 waiting  ✓ 3 idle`.

## Notifications

When any agent flips to `waiting`, `aw hook` fires a system notification
(`notify-rust`: macOS Notification Center / Linux D-Bus). Disable with
`AW_DASH_NOTIFY=0`.

## Disable hook firing in some context

The hook silently no-ops outside a tmux pane (no `$TMUX_PANE`). To skip
firing inside tmux too, point `aw` at a different binary or unset the hook
in your agent config — there's no opt-in flag because no-op-when-not-tmux
is already the safe default.
