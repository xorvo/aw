# Hammerspoon menu selector

Use a global hotkey on macOS to search recent agents from any app.
The picker requires [Hammerspoon](https://www.hammerspoon.org) and either
Rex or [Ghostty](https://ghostty.org) with tmux.

For Rex, set `aw backend rex` and enable Remote Control in Rex settings.
The picker uses `aw focus` to jump to a Rex block. The Ghostty window
matching and tmux title settings below apply only to tmux.

## Install

```bash
aw install hammerspoon            # installs regardless of what's present
aw install hammerspoon --uninstall
```

`aw install all` includes the menu when Hammerspoon and the active
backend’s terminal app are installed. For Rex, run it inside Rex or
select Rex with `aw backend rex`. For tmux, the menu uses Ghostty.
In auto mode, the global menu uses the backend active at installation.
An explicit backend preference still takes priority.

Two files, both idempotent:

| Path | Role |
|---|---|
| `~/.hammerspoon/aw.lua` | generated; overwritten on every re-install |
| `~/.hammerspoon/init.lua` | gets a `--`-commented `aw` marker block that requires it |

The hotkey lives in `init.lua`, not in the generated file, and the block is
written **once** — a re-install refreshes `aw.lua` but never rewrites an
existing block, so a hotkey you rebound stays rebound:

```lua
-- >>> aw hammerspoon >>>
local aw = require("aw")
aw.bind({ "cmd", "alt" }, "a") -- change the hotkey here; re-installing won't touch it
-- <<< aw hammerspoon <<<
```

After installing, reload Hammerspoon from its menubar icon. Hammerspoon does
not watch its config directory unless you tell it to, so the hotkey won't
exist until that reload.

Hammerspoon also needs macOS Accessibility permission to focus windows. If
picking an agent switches the tmux pane but doesn't bring the window forward,
grant it under System Settings → Privacy & Security → Accessibility.

## The picker

Each row carries a status dot — red wants your attention, amber is busy, green
is done — then the agent's own session title, with
`status · workspace · agent · age` underneath.

The dots are drawn with `hs.canvas` rather than taken from AppKit's
`NSStatusAvailable` family. Those are small menu-bar bitmaps, so a chooser row
scales them up and they go soft; a canvas renders at the display's backing
scale and stays sharp. The system images remain as a fallback if the draw
fails.

A **working** row spins: its dot is a rotating arc rather than a still pip,
because working is the one status that means something is happening right now.
Waiting and idle hold still on purpose, so motion in the list always means the
same thing.

Nothing in `hs.chooser` animates by itself, since a row takes a static
`hs.image`. The movement comes from a timer rebuilding the choices, which is why
`choices` is handed a function rather than a table. Three details make that safe:

- `refreshChoicesCallback(true)` re-applies the current query, so a refresh
  while you are typing does not discard what you typed.
- The tick stops itself as soon as the chooser is not visible. Hammerspoon
  processes run for weeks, and a spinner left ticking in the background would
  never be noticed.
- The row list is fetched once, when the picker opens, and reused for every
  frame. Re-reading `aw switch --json` 25 times a second would reorder the list
  under your cursor while you were trying to pick from it.

Rotation speed and smoothness are separate knobs: `SPIN_INTERVAL` is how often
the list is rebuilt, `SPIN_FRAMES` is how many steps make a full turn, and their
product is the period. The defaults are 40 steps at 25 Hz, so 9° per frame and
one revolution every 1.6 s. The rebuild measures as sustainable at 50 Hz with a
dozen rows, so 25 Hz is a choice rather than a limit.

Typing filters on both lines, so `video wait` narrows by workspace and status
at once. (Searching the subtitle is off by default in `hs.chooser`; the
generated Lua turns it on.)

Two agents can share a headline when they picked the same session title, which
is what the workspace in the subtitle is for. The headline is the agent's title
rather than the workspace because a single workspace often holds several panes.

## Recognising an already-open window

This is the one piece that needs configuration on your side. The switcher
identifies a Ghostty window by its **title**, so tmux has to publish the
session name as the terminal title:

```tmux
set -g set-titles on
set -g set-titles-string "#S"
```

`aw install tmux-bindings` does not set these — they change how your terminal
titles look everywhere, which isn't `aw`'s call to make. Without them the
picker still works and still opens a new window, but it can't tell that one is
already open, so you'll accumulate windows.

The match is exact rather than heuristic: the titles being searched for come
from `tmux list-clients`, and a non-tmux window titles itself after its
directory or running program, so the two can't collide.

## What happens when you pick something

1. `tmux list-clients` says which ttys are attached to which sessions.
2. If a client is on the target session, that window is focused and only the
   pane changes. Otherwise any Ghostty window that is a tmux client gets
   steered to the target with `switch-client -c <tty> -t <pane>`.
3. With nothing attached anywhere, the session is pointed at the right window
   and pane first (both work with no client attached), then a new Ghostty
   window opens onto it.

### Why a second Ghostty process appears

macOS only forwards `-e <command>` to Ghostty through `open -na`, and `-n`
always starts a new instance — `open -a` without it silently drops the
arguments. So opening a window this way yields a second Ghostty process. It
exits by itself when its last window closes, and the picker enumerates windows
across every running instance, so nothing gets lost in the meantime.

## The data contract

The menu loads its entries with this command.

```bash
aw switch --json
```

The most recently active agents appear first. Each entry includes the pane ID used to focus it.

```json
[
  {
    "pane_id": "%0",
    "session": "aw-team",
    "workspace": "team",
    "agent": "claude",
    "name": "Claude Code",
    "status": "waiting",
    "last_activity": 1789882344,
    "age_secs": 120,
    "age": "2m",
    "shown": "waiting",
    "spawned": 0
  }
]
```

`name` is the current pane label or the agent name if the label is
unavailable. `shown` drives the status indicator. For Rex, the menu
runs `aw focus <pane_id>`. For tmux, it matches `session` against the
Ghostty window title.

Use it for any other launcher too (Raycast, Alfred, skhd); the Lua is a
reference implementation, not the only possible client.

## Notes

- Binary paths are substituted into `aw.lua` at install time. Hammerspoon runs
  with a bare `PATH`, and going through a login shell to fix that would pick up
  shell aliases — oh-my-zsh aliases `tmux` to a wrapper function that doesn't
  exist non-interactively.
- Those paths are resolved from `PATH`, not from the running binary. Under
  Homebrew the running binary lives at a version-pinned Cellar path that the
  next `brew upgrade` deletes, while `/opt/homebrew/bin/aw` is a stable
  symlink. Re-run `aw install hammerspoon` if you move `aw` somewhere new.
- `aw` resolves the `tmux` binary itself rather than trusting `PATH`. A
  GUI-launched process gets a minimal `PATH` with no Homebrew on it, and tmux
  then looks *absent* rather than broken, so the dashboard silently falls back
  to reading state files only: no live pane names, no refreshed status. That
  is why an earlier version of this menu showed every row as "claude".
- Cosmetic chooser settings are applied inside a `pcall`, so an API difference
  in some Hammerspoon version can leave the picker plainer but never stop it
  from opening.
