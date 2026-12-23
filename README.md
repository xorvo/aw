# Agent Workspace (`aw`)

Run multiple AI coding agents in parallel — each in its own isolated repo
checkout — and watch all of them from a single live dashboard.

<!--
TODO: drop a screenshot or GIF of `aw dash` here. The popup is the
headline feature; one image does more than the next 100 lines of prose.
e.g.  ![aw dash](docs/img/dash.png)
-->

## Why

- **Parallel agents, no collisions.** Each workspace is a fresh checkout
  of your repos with its own working tree. Three Claudes can refactor the
  same codebase at the same time without stepping on each other.
- **One place to see them all.** `aw dash` shows every agent across every
  workspace in a Rex or tmux popup — what they're working on, who's waiting for
  input, who's idle. Press `enter` to jump to any of them.
- **Built for the agents that actually ship.** Hooks for [Claude
  Code](https://www.anthropic.com/claude-code), Codex, and pi out of the
  box.

## Install

**macOS or Linux**, arm64 or x86_64 — one line, no toolchain:

```bash
curl -fsSL https://raw.githubusercontent.com/xorvo/aw/main/scripts/install-release.sh | sh
aw install all          # shell hook + agent hooks + Rex or tmux bindings
```

It drops a prebuilt binary in `~/.local/bin`, checked against the
checksum published with the release. Set `AW_BIN_DIR` to install
somewhere else, or `AW_VERSION=vX.Y.Z` to pin a version.

**macOS** — Homebrew, if you'd rather:

```bash
brew tap xorvo/tap
brew install aw
aw install all
```

**From source** (any platform with a Rust toolchain):

```bash
git clone https://github.com/xorvo/aw && cd aw && ./install.sh
aw install all
```

### Automatic integration updates

Run `aw install all` once on each machine. AW checks for new agent CLIs on
`PATH` when you open, create, or restore a workspace. For example, installing
`agy` later picks up the Antigravity hooks on the next `aw open`. Start a
fresh agent session to load changed hooks.

After `brew upgrade aw`, the next workspace launch updates managed integrations.
`aw self update` also asks the new binary to check immediately. AW recognizes
earlier full installs by their shell marker and AW bindings or agent hooks.
For manual setups, run `aw install all` to enable these checks. Coming from v1?
Read the [v2 upgrade guide](docs/migrate.md) before switching terminals.

AW records the version, binary path and detected agent names in
`~/.agent-workspaces/integrations.json`. It preserves custom bindings,
unrelated hooks and disabled settings. When a configuration needs attention,
AW reports the affected integration and continues opening your workspace.
Run `aw doctor` to check the local setup. Set `AW_AUTO_INSTALL=0` to skip
automatic changes. Explicit install commands still work.

### Platform notes

`aw` runs the same on macOS and Linux; a few integrations differ:

| | macOS | Linux |
| --- | --- | --- |
| Desktop notifications | Notification Center | D-Bus (`notify-send` stack) |
| `aw install hammerspoon` menu selector | ✓ | — (use `aw dash`) |
| Install via Homebrew tap | ✓ | — (release tarball or source) |

## 60-second quickstart

```bash
aw edit-config          # tell aw which repos to clone (one-time)
aw init                 # materialize the 'default' base workspace
aw create my-task       # spin up an isolated workspace from the base
aw start my-task        # cd in (auto-activates env, opens a session)
aw dash                 # see live agent state across all workspaces
```

That's it. Run `claude` (or `codex`, `pi`) inside the workspace and the
dashboard picks it up automatically.

## Using Rex

**Already running agents in tmux?** Open Rex, let your agents finish
their turns and keep tmux open. Run the following with v2 on the same
machine as your agents.

```bash
aw install hooks
aw migrate --dry-run
aw migrate
```

The migration resumes each conversation by ID and changes the default
after every agent confirms its ID in Rex. Keep the old agents idle.
Run `aw install all` after migration and reload Rex and Hammerspoon.
See [migration, retries and rollback](docs/migrate.md).

**Starting fresh?** Open Rex and run the following commands.
`aw backend rex` only changes the preference and skips migration.

```bash
aw backend rex
aw install all
rex config reload
aw start my-task
```

Each workspace gets one Rex session named `aw-<workspace>`. Repeating
`aw start` reuses it. To let the CLI switch between sessions in Rex.app,
enable **Settings → General → Remote Control**. With this off, use the
session picker in Rex. With multiple apps connected, set `REX_CLIENT` to
the client ID from `rex client ls`.

For recent work on macOS, press **⌘⌥A** to open the [Hammerspoon
menu](docs/hammerspoon.md). `aw install all` sets it up when Hammerspoon
and Rex are installed. Reload Hammerspoon after setup. Reinstalling
preserves your custom hotkey.

For older sessions, dormant workspaces and workspace creation, use
**Ctrl+B** then **a** to open `aw dash`. Other prefix keys are **/** for
search, **o** for the sidebar, **Shift+N** for the next ready pane, and
**Ctrl+P** to park the current pane. The Space shortcut is free.
`aw install rex-bindings --uninstall` removes the shortcut block. Reload
Rex's configuration after changing bindings.

`aw backend` shows the saved preference and active backend. Use
`aw backend tmux` to switch back. The initial `auto` mode detects
`REX_BLOCK` inside Rex, with tmux taking priority in a nested tmux pane.
`AW_BACKEND=rex` or `AW_BACKEND=tmux` overrides the preference for a
process. `aw start my-task --no-tmux` bypasses either backend.

The preference lives in `$AW_INSTALL_DIR/backend`. For Rex, `aw` stores
pane state, pins and the recovery manifest under `~/.cache/aw/rex/`
(or `$AW_STATE_DIR/rex/`). Switching backends leaves existing sessions intact.

Rex can restore a tab after a restart with just a shell. If Codex is
missing, run `aw resurrect --dry-run` to review the saved conversations,
then `aw resurrect` to resume them in new background tabs. See
[recovery details](docs/resurrect.md#rex-recovery).

The optional `aw` panels add repository changes and a minute of pane
history. If Rex handles your notifications, set `AW_DASH_NOTIFY=0`
in the agent's environment to silence duplicate alerts from `aw`.

For mobile access, connect [Rex for iPhone or iPad](https://www.superlogical.com/rex/download)
to your Rex server. This works with Rex sessions only. The browser
remote has been retired for both backends. If you previously installed
it, see [removing the old login item](#removing-the-old-login-item).

### Workspace guidance for agents

AW supplies short instructions about shared repositories and worktrees,
conversation names, completed outputs and requested Cheers notifications.
It works in managed workspaces even with panels disabled. The hooks append
your personal preferences first, then the current workspace's preferences.
They leave shared `AGENTS.md` and `CLAUDE.md` files and their symlinks alone.

```sh
aw context                     # workspace, backend and known conversation
aw instructions                # preview the combined guidance
aw instructions edit           # .agent-workspace/instructions.md
aw instructions edit --global  # ~/.agent-workspaces/instructions.md
aw doctor                      # check local tools and hook configuration
```

Both preference files are optional. Use plain UTF-8 Markdown up to 8 KiB
each. AW skips linked or oversized instruction files and reports the
problem on stderr. The editor follows `VISUAL`, then `EDITOR`, then `vi`.
Only put information here that you want agents to receive. Set
`AW_INSTRUCTIONS=0` before starting an agent to disable AW guidance and
automatic output registration. Manual output commands remain available.

| Agent | How guidance arrives |
| --- | --- |
| Claude Code, Codex | On prompt submission |
| Antigravity CLI | At session start and before inference when the instructions or target change |
| Pi | Through the AW extension before each agent turn |
| OpenCode, Kimi | On demand through the shared `aw-workspace` skill or manually wired compatible prompt hooks |

[Automatic integration updates](#automatic-integration-updates) cover the
hooks, Pi extension and shared fallback in `~/.agents/skills/`.
A shared server can have a conversation ID without a verified pane.
In that case use workspace view to find the output. AW omits the
notification shortcut when the pane cannot be matched to the workspace.

### Workspace manager

Inside a workspace, run `aw manager`. On first use you can choose **Codex**
or **Claude Code** and use the CLI's existing login. No additional API key
is required. If necessary, sign in with `codex login` or `claude auth login`
first. AW shows the executable paths and bypasses shell aliases and functions.
Choose a number to send a small connection test without workspace data, or
enter `q` to cancel. A successful test opens the manager.

Run `aw manager setup` from any directory to change the choice for this
machine. AW saves the provider, executable path and detected model in
`~/.agent-workspaces/manager.yaml`. It keeps each workspace's conversations
separate. Run setup again after moving the CLI or to pick up a new default
model. `aw manager status` checks local configuration without contacting
the agent. Signing out later can still cause a request to fail.

With no configuration, AW hides the manager in Rex. Opening a workspace,
restoring a pinned tab and running scripts never start the setup wizard.
History, resume, workers and the ordinary `aw catchup` still work.

Once configured, press **Ctrl+B, then Shift+M** in a managed Rex tab or run `aw manager`.
Tab cycles through **Briefing**, **Library** and **Chat**. Esc goes back
or closes the view. Run `aw manager --pin` to keep a dedicated first tab
when the workspace opens. `aw manager --unpin` leaves the current tab alone
and stops reopening it. Custom Rex bindings are preserved on upgrades.
If the shortcut is missing, use `aw manager` or merge the binding from
[the Rex template](src/install/assets/rex.lua.tmpl).

- **Briefing** groups attention requests, results, work in progress and
  older idle tabs. Type `:seen` to advance the review time. Pending
  decisions stay visible. Use `:snooze ID` to defer one for an hour.
  With an empty input in Briefing or Chat, press **Ctrl+G** to ask the
  agent what needs your decision, what changed and which tabs to put away.
  This leaves the review time unchanged.
- **Library** searches conversation titles, recent topics, summaries,
  provider IDs and output titles. Select with the arrow keys. Press Enter
  to focus or resume, Ctrl+P to protect a conversation, or Ctrl+K to park.
  AW keeps an initial descriptive title across follow-up prompts. When
  Rex applies a native agent title to a verified pane, AW saves it for
  later searches even after the tab closes.
  `:rename ID TITLE` keeps your own title in the library.
- **Chat** accepts questions like “What needs attention?” and “Where did
  we discuss the tray icon?” Use `:note TEXT` for workspace decisions and
  `:help` for controls. Background jobs and manager activity appear in
  the Activity pane when the layout is enabled.

```sh
aw catchup                  # add --seen to mark reviewed, --all for all workspaces
aw catchup --ai             # ask the manager to prioritize just this workspace
aw history search tray icon
aw history show ID
aw history park ID
aw resume ID
aw ask "Which sessions are parked?"
aw manager status
```

Parking moves an idle, single-conversation tab to a separate Rex session
called `AW Shelf <workspace>`. The process stays alive. Leave another
workspace tab open and dismiss any overlays on the tab you want to park.
AW skips pinned, busy, waiting, shared or unverified tabs. Set
`auto_park_hours: 24` in `~/.agent-workspaces/manager.yaml` to opt into
automatic parking with the Rex layout enabled. It requires a native idle
signal on an inactive tab. The default is suggestions only.

`aw resume ID` looks for the original terminal first. For closed sessions,
it asks the provider for the exact conversation in the recorded directory.
Recovery depends on the provider retaining that history. Custom resume
commands require manual launch. `aw history archive ID` removes a closed
conversation from briefings while keeping it searchable. AW can backfill
known IDs from recovery records and published outputs. It never scans
provider transcript directories.

#### Delegation and privacy

Type `:tab codex TASK` or `:bg agy TASK` in Briefing or Chat. The equivalent
CLI is `aw manager launch [--background] <codex|claude|agy> TASK`.
A new agent runs at the workspace root with its usual permissions. A
background agent gets an interactive worker terminal available in Activity.
Only explicit controls launch agents. The advisory model has no tools,
terminal access or action parser. Text in answers, notes and session
records cannot issue commands.

The CLI runs in a temporary directory with a small environment and no
inherited Rex identity. AW sends questions over stdin. Codex uses an ephemeral
app-server thread with isolated tools and no connected environments. AW
checks that the server recognizes isolation before sending evidence.
Claude Code uses restricted safe mode, an empty tool list, strict MCP
configuration and no session persistence. Older CLIs may need an upgrade.
Antigravity remains available for delegated work. Its CLI could not confirm
an empty tool list in our isolation test.

Only setup tests and explicit questions contact the agent. Questions include
the workspace name, manager identity, recent chat, notes, briefing, matching
summaries with output titles, and a short index of up to 40 recent or pinned
conversation titles. AW includes totals plus details for up to 32 verified
live sessions and 32 running workers, separately from keyword matches.
If a request fails, AW reports the error and leaves chat history unchanged.
The old `local` search mode has been removed. Chat records from 2.5.0 stay
on disk separately because that version mixed search results with model
replies. AW excludes those records from new conversations.

#### Other providers

Existing Ollama and Gemini configurations still work. For local Ollama,
set `provider: ollama` and `model: llama3.2` (or another installed model)
in `~/.agent-workspaces/manager.yaml`. AW uses localhost port 11434.
For Gemini, set `provider: gemini` and a Gemini model ID, then supply
`GEMINI_API_KEY` in the manager process environment. `AW_MANAGER_PROVIDER`
and `AW_MANAGER_MODEL` override the file. Unset both before running setup.

#### Stored history

AW stores private local JSON under `~/.agent-workspaces/library/`.
Conversation metadata persists across tab closure. Records may contain
sensitive text, including up to 10 short prompt excerpts per conversation,
a short summary, the last 40 manager exchanges and 48 notes. Set
`AW_HISTORY=0` in agent and AW environments to disable recording and
manager access. This leaves previously saved data in place.

### Background workers

Keep delegated CLI jobs out of the tab bar. From a managed workspace,
run a batch command or give it a detached Rex terminal for later input.

```sh
id=$(aw worker run --title "Unit tests" -- cargo test)
aw worker list --json
aw worker peek "$id" --lines 20
aw worker wait "$id"          # returns the command's exit code
aw worker dismiss "$id"       # removes a finished record and its saved log

id=$(aw worker run --interactive --title "Review changes" -- claude)
aw worker attach "$id"        # optional, use --anchor BLOCK for a specific pane
aw worker detach "$id"        # can also be run from another work pane
aw worker stop "$id"          # explicitly end the command
```

Batch workers run without stdin or a terminal. Interactive workers require
a running Rex workspace session. They start as detached blocks and never
need a new tab. Full setup includes the shortcut. Run `rex config reload`
when AW reports that it updated your bindings. To reload already running panels, run `aw layout off`,
wait for the panels to close, then run `aw layout on`.

| In Activity | Action |
| --- | --- |
| **Tab** on a parent or **Enter** on a worker group | Expand or collapse its workers |
| **↑/↓** then **Enter** on a worker | Preview recent terminal text or the batch log |
| **z**, **↑/↓**, **Esc** | Toggle a larger preview, scroll, return to the list |
| **Enter** in a live interactive preview | Focus the terminal and zoom it |
| **Ctrl+B**, then **Esc** in the terminal | Hide the worker and return to the work pane |
| **x** on a completed worker | Dismiss it and delete the saved log |

AW groups jobs by parent conversation when it can verify the association.
Otherwise Activity shows a workspace group. Agent instructions supply
`--parent-agent` and `--parent-session`. Worker hook events stay separate
from the parent's state. Results registered through `aw output add` carry
the worker ID and the known parent's identity, without a separate banner.

Workers drop inherited Rex routing and agent thread variables. Agent
instructions direct delegated commands through `aw worker run`. AW cannot
intercept arbitrary subprocesses, a provider's internal agents, or commands
that target Rex directly. Workers run with the user's normal permissions.

AW stores a private record and up to 128 KiB of recent output per worker
under `$AW_STATE_DIR/workers` (default `~/.cache/aw/workers`). Logs can
contain sensitive output. Live interactive previews read Rex scrollback on
demand. Activity refreshes and worker management commands collect completed
terminals and expire successful jobs after 30 minutes. The 20 most recent
failures and stopped jobs per workspace remain until dismissed. AW never
resurrects a worker as a regular workspace tab.

### Agent outputs in Rex

See the [quick reference](docs/outputs.html) for shortcuts and examples.
Run `aw layout outputs` to enable the sidebar. It starts with the
conversation in the last focused work pane. Press **Ctrl+B**, then
**o** to focus the sidebar. **w** toggles between this session and every
session in the workspace. Click a result or use **↑/↓** and **Enter**.
**1–9** open numbered results. **Tab** cycles through Outputs, Repos and
Workspaces. **Esc** returns to the terminal. `aw layout repos` restores
the repository layout. Outputs is the default for `aw layout on` unless
you saved an explicit preference. Use `aw layout outputs` once to replace
an older saved Repos preference.

With the layout enabled, AW follows agent-reported conversation titles in
the activity panel and default Rex pane labels. A default tab follows its
only working pane. Splitting the work area restores the original tab name.
Custom pane and tab labels take precedence independently. Agents that
expose no title keep their existing labels. To reload panels after
upgrading, use `aw layout off`, wait for them to close, then `aw layout on`.
This recreates the panel splits and leaves work terminals running.

The Outputs sidebar pairs type labels with Nerd Font icons. Choose a
Nerd Font Mono in Rex, or set `AW_DASH_ICONS=ascii` before starting
the panels to keep the text labels alone.

To configure a specific agent manually, run `aw install hooks --agent codex`
or substitute `claude`, `pi` or `antigravity`.

In a managed workspace, AW instructions ask agents to publish completed
deliverables using `aw output add`. An agent may skip that step. You
can publish manually from a work pane using the same command.

```sh
aw output add ./report.pdf --title 'Research summary'
aw output add ./demo.html --title 'Interactive prototype'
aw output add --kind branch --repo ./api feature/search
aw output add https://github.com/example/api/pull/42 --title 'Search changes'
aw output list --all --json
aw output open ID --dry-run
aw output remove ID
```

Use `--root` to specify a managed workspace when working from an
external checkout. Pass `--agent` and `--session` for an explicit
conversation. Without a conversation ID the panel falls back to the
latest published session for its pane. Outputs from desktop clients
without a linked terminal can be found in workspace view. For clients
that supply `last_assistant_message` to Stop hooks, a standalone line
such as `AW_OUTPUT {"title":"Demo","target":"./demo.html"}` also registers
an output. Ordinary links in replies and terminal text are ignored.

| Result | Action on open |
| --- | --- |
| PR, Jira, Notion, issue, deployment, localhost or other HTTP(S) link | Open the link in the browser |
| Local branch | Show a local HTML summary with recent commits, keeping the checkout unchanged |
| Repo or directory | Open the folder in the file manager |
| HTML, PDF, slides, spreadsheets, documents, images, audio, video | Open with the associated app |
| Scripts, executables, archives, app bundles and unknown formats | Reveal in Finder on macOS, show the parent folder elsewhere |

Use `--kind` for custom labels. The destination determines how an item
opens. Use stable links without credentials. The private local index
under `$AW_INSTALL_DIR/outputs/` stores paths, URLs, titles and session
metadata. Files stay in place. Branch summaries are generated locally.
Removing a reference leaves the target intact.

On macOS, Cheers sends a silent, clickable banner for a new output.
The latest banner replaces the previous one for that conversation.
Builds with `--thread` group banners by workspace and can show Quick
Look previews for images, PDFs and videos. Use `--quiet` for one item
or export `AW_OUTPUT_NOTIFY=0` to mute output notifications. Registration
works when Cheers is absent or notifications are disabled.

### Return to a Rex conversation from Cheers

With Cheers 3 installed, use the explicit pane and agent conversation IDs supplied by the AW hook. Background agents may inherit another terminal’s environment.

```sh
aw notify --pane "$pane_id" --session "$conversation_id" --attention "Ready for review"
```

Use `--dry-run` to inspect the callback without posting or `--inbox-only` for a silent Inbox entry. A click asks AW to verify the recorded conversation, agent process when known, and live Rex workspace before switching to that pane. Closed or reused panes fail the check. Switching between workspaces requires a connected Rex app with client actions available. The command never starts a replacement conversation.

Rex waiting hooks use Cheers when it supports direct callbacks. Other backends retain system notifications. AW output notifications still open their deliverable. New results stay separate in Cheers history even when they share one banner. Use `AW_DASH_NOTIFY=0` to disable AW notifications or `AW_OUTPUT_NOTIFY=0` for just the deliverables.

### Restore Rex panels after restart

After upgrading, refresh the Rex bindings and the startup hook for your shell.
For a zsh setup, run these commands once.

```sh
aw install rex-bindings
rex config reload
aw install shell --shell zsh
```

The [Rex resume rule](https://www.superlogical.com/rex/docs/customize/resume-rules)
covers only the sidebar and activity panel. New panels also register their
restart commands with Rex. If a restored panel opens at a login prompt,
the hook checks the cached pane against the live workspace before relaunching
it. Existing work terminals keep their commands. On macOS, the zsh installer
adds `/usr/local/bin` to the end of the path in Rex when Starship is installed
there and the directory is missing.

### Live Rex layout

Run `aw layout on` once. It adds panels to existing Rex workspaces and
remembers your choice for `aw open`, `aw start`, and `aw resurrect`.
New tabs get panels on the next refresh. Only sessions named
`aw-<workspace>` with matching local workspace metadata qualify.

- **Left** shows the workspace's repos and their registered Git worktrees.
  Press **Ctrl+B**, then **o** to focus it. Scroll with the wheel, **↑/↓**
  or **Page Up/Down**. **Tab** toggles between repos and live workspaces.
  **Esc** returns to your terminal.
- **Bottom** shows each work terminal in this workspace, including
  split panes. The tab column groups related terminals. State and age
  come from Rex program status and aw hooks. On wide terminals, each
  mark in the one-minute history represents three seconds. Blank space
  means the panel has no observation for that interval.
- In the workspace list or bottom panel, click a row, press **1–9**,
  or use **↑/↓** and **Enter**. Switching workspaces from the sidebar
  needs Rex Remote Control.

The repo view is read-only. It checks direct child repos and their
registered worktrees, including ones outside the workspace, about
every four seconds in the active tab. Slow scans back off to at most
30 seconds between checks. Each checkout shows its branch
or detached commit, tracked changes, untracked files and conflicts.
The ↑/↓ counts use local upstream information. The panel never fetches.
Shared files at the workspace root are outside this view.

**Recent files** lists up to twelve paths across checkouts. Ages for
uncommitted files use modification times. Deleted files count as changes
but have no modification time to display. For clean checkouts, ✓ marks
up to four paths from the latest commit if it was made in the last day.
Those ages use the commit time. File rows are informational.

`aw layout` shows the preference. `aw layout off` removes just the
panels on the next refresh. To change the initial proportions, turn it
off, wait for the panels to close, edit `sidebar_percent` and
`bottom_percent` in `$AW_INSTALL_DIR/rex-layout.yaml` (default
`~/.agent-workspaces/rex-layout.yaml`), then turn it back on. New
panels use 20% width and 16% height by default, clamped to 10–45%.
Drag the split borders to adjust a particular tab.

## The dashboard

`aw dash` shows every active agent grouped by workspace.

```
↵ jump to pane           p  park (mute)
/ filter                 n  next-ready (oldest waiting)
H toggle dormant         c  create workspace
Space fold or unfold     q  quit
```

Other entry points:

```bash
aw dash sidebar          # pin a narrow side pane on the left (prefix+o)
aw dash status-line      # one-liner for tmux's status-right
aw dash next-ready       # one-shot: jump to oldest waiting agent
aw dash --filter         # open straight into search mode
```

The default tmux bindings (after `aw install tmux-bindings`) are
`prefix + a` for the popup, `prefix + /` for filter mode, and
`prefix + o` for the sidebar.

The sidebar is the same dashboard pinned to the side of your session, so
it takes the same keys — `↵` jumps, `/` filters, `p` parks — except that
jumping leaves it open. It groups by status rather than workspace, so the
agents waiting on you stay at the top. Full keymap, hook contract, and
state schema in [`docs/dash.md`](docs/dash.md).

## Removing the old login item

Earlier releases installed a background web server with `aw install all`.
Before upgrading, run `aw install service --uninstall` with the old binary.
If you already upgraded, remove the old login item once using the commands
for your platform. Stop any manually started `aw serve` process separately.

**macOS**

```bash
launchctl bootout "gui/$(id -u)/com.agent-workspaces.serve"
rm -f "$HOME/Library/LaunchAgents/com.agent-workspaces.serve.plist"
```

If launchctl says the service is missing, the file can still be removed.

**Linux**

```bash
systemctl --user disable --now aw-serve.service
rm -f "$HOME/.config/systemd/user/aw-serve.service"
systemctl --user daemon-reload
```

## Configure

`~/.agent-workspaces/config.yaml` (or `aw edit-config`):

```yaml
default:
  repos:
    - git@github.com:your-org/repo1.git
    - git@github.com:your-org/repo2.git
  local_files:
    - ~/projects/local-project
    - "~/projects/infrastructure -> infra"  # copy with renamed destination

development:
  repos:
    - git@github.com:your-org/dev-repo.git
```

Each top-level key is a "base" — a template you can create workspaces
from with `aw create <name> --base <key>`. See
[`docs/base-workspaces.md`](docs/base-workspaces.md).

## Custom hooks

Drop `.sh` files in `~/.agent-workspaces/hooks.d/` (global) or
`<workspace>/.agent-workspace/hooks.d/` (per-workspace). They're sourced
when you enter a workspace, so you can wrap commands, set env vars, or
guard against dangerous operations (e.g. blocking `kubectl --context=production`).

## Going further

- [Architecture & directory layout](docs/architecture.md)
- [Shell integration](docs/shell-integration.md) — auto-activation, prompt frameworks
- [Prompt customization](docs/prompt-customization.md) — p10k, starship, oh-my-zsh
- [Quick command reference](docs/quick-reference.md)
- [Performance notes](docs/performance-considerations.md) — large-repo handling
- [Contributing](CONTRIBUTING.md) — building from source, the release process
