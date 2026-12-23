use clap::{Parser, Subcommand, ValueEnum};

#[derive(Parser, Debug)]
#[command(
    name = "aw",
    version,
    about = "Manage isolated workspaces for AI agents",
    disable_help_subcommand = true
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Cmd,
}

#[derive(Subcommand, Debug)]
pub enum Cmd {
    /// Show or set the default session backend (AW_BACKEND overrides this)
    Backend {
        #[arg(value_parser = ["auto", "tmux", "rex"])]
        name: Option<String>,
    },
    /// Talk to the workspace manager, pin its tab or delegate a task
    Manager(crate::manager::Args),
    /// Ask the workspace manager about recent work
    Ask { #[arg(required=true, num_args=1..)] question: Vec<String> },
    /// Briefing on decisions, progress and work ready for review
    Catchup {
        #[arg(long)] all: bool,
        #[arg(long)] seen: bool,
        #[arg(long)] json: bool,
        /// Ask the manager to prioritize this workspace without marking it reviewed
        #[arg(long, conflicts_with_all = ["all", "seen", "json"])]
        ai: bool,
    },
    /// Search and organize saved agent conversations
    History(crate::manager::History),
    /// Focus, unpark or reopen a saved conversation by exact ID
    Resume { id:String },
    /// Run background jobs and inspect their output
    Worker(crate::worker::Args),
    #[command(name = "_worker-runner", hide = true)]
    WorkerRunner { id: String },
    #[command(name = "_worker-return", hide = true)]
    WorkerReturn { block: String },
    /// Show this workspace and the available conversation identity
    Context,
    /// Preview or edit the guidance agents receive in this workspace
    Instructions {
        #[command(subcommand)]
        action: Option<crate::instructions::Action>,
    },
    /// Check agent integration files and available commands
    Doctor,
    /// Publish and open deliverables in the current workspace
    #[command(alias = "outputs")]
    Output(crate::output::Args),
    /// Show, enable or disable automatic workspace panels in Rex
    Layout {
        #[arg(default_value = "status", value_parser = ["on", "off", "status", "outputs", "repos"])]
        action: String,
    },
    #[command(name = "_rex-panel", hide = true)]
    RexPanel {
        #[arg(value_parser = ["aw-workspaces", "aw-activity"])]
        panel: String,
    },
    /// Focus a live pane by its full id
    Focus {
        pane: String,
        /// Only focus if this conversation still owns the Rex pane
        #[arg(long)]
        session: Option<String>,
    },
    /// Send a clickable notification for an exact Rex conversation
    Notify(crate::dash::notify::Args),
    /// Initialize base workspace (default: 'default')
    Init {
        #[arg(default_value = "default")]
        base: String,
    },
    /// Create a new workspace from a base
    Create {
        name: String,
        #[arg(long, default_value = "default")]
        base: String,
    },
    /// List all workspaces
    #[command(alias = "ls")]
    List,
    /// Enter workspace using the configured session backend
    #[command(alias = "enter", alias = "open")]
    Start {
        name: String,
        /// Activate in the current shell, bypassing both tmux and Rex
        #[arg(long)]
        no_tmux: bool,
    },
    /// Delete a workspace
    #[command(alias = "rm")]
    Delete { name: String },
    /// Show configuration file location
    Config,
    /// Open config file in default editor
    EditConfig,
    /// Open base workspace directory in editor
    EditBase {
        #[arg(default_value = "default")]
        base: String,
    },
    /// Sync all repos in current workspace with remote
    Sync,
    /// Reset all repos in current workspace to the remote default branch
    Reset {
        /// Force reset, discarding uncommitted changes and divergent commits
        #[arg(long)]
        hard: bool,
    },
    /// Open tool home directory in editor
    OpenHome,

    /// Copy live aw tmux sessions to Rex and switch after verifying each agent
    #[command(after_help = "Let all agents finish first. Leave tmux idle until verification completes. Run again to continue an interrupted migration. tmux sessions stay open.")]
    Migrate {
        /// Check the plan without creating sessions or writing state
        #[arg(long)]
        dry_run: bool,
        /// Agent launches per minute (0 for unlimited, default as for resurrect)
        #[arg(long)]
        per_minute: Option<u32>,
        /// Seconds to wait for the resumed agents to confirm their IDs
        #[arg(long, default_value_t = 30)]
        timeout: u64,
    },

    /// Recover sessions and resume agents after a server restart
    Resurrect {
        /// Show what would be restored without changing sessions
        #[arg(long)]
        dry_run: bool,
        /// Most agents to launch per minute, to stay under the providers'
        /// rate limits on new sessions (0 = no limit). Overrides
        /// `agent_config.resurrect_per_minute`; default 5.
        #[arg(long, value_name = "N")]
        per_minute: Option<u32>,
    },

    /// Save the live aw session layout to the resurrect manifest (run
    /// before a planned shutdown; restore later with `aw resurrect`)
    Snapshot,

    /// List recent agents for Hammerspoon and other launchers
    #[command(after_help = "Use `aw dash` for the interactive dashboard.")]
    Switch {
        /// Print the menu entries in JSON format
        #[arg(long, required = true)]
        json: bool,
    },

    /// Rex or tmux dashboard for live agent state
    Dash {
        /// Open the popup directly in filter (search) mode.
        /// Has no effect when a subcommand is given.
        #[arg(long)]
        filter: bool,
        #[command(subcommand)]
        command: Option<DashCmd>,
    },

    /// Write an agent state transition (called by Claude/Codex/pi hooks)
    Hook {
        #[arg(long)]
        agent: AgentKind,
        #[arg(long)]
        event: String,
        #[arg(long)]
        prompt: Option<String>,
    },

    /// Print shell hook for eval (e.g. `eval "$(aw shell-init zsh)"`)
    ShellInit { shell: ShellKind },

    /// Print shell completions
    Completions { shell: ShellKind },

    /// Interactive setup helpers
    Install {
        #[command(subcommand)]
        command: InstallCmd,
    },

    /// Self-management: check for updates, upgrade in place
    #[command(name = "self")]
    SelfMgmt {
        #[command(subcommand)]
        command: SelfCmd,
    },

    // ---- internal subcommands (hidden) ----
    /// Run upgrade maintenance using the newly installed binary.
    #[command(name = "_maintain", hide = true)]
    Maintain,
    /// Internal: emit shell snippet for `aw start` (called by the shell wrapper)
    #[command(name = "_shell-start", hide = true)]
    ShellStart {
        name: String,
        /// Activate in the current shell, bypassing both tmux and Rex
        #[arg(long)]
        no_tmux: bool,
    },
    /// Internal: record a session in the resurrect manifest (called by the
    /// shell snippet emitted by `_shell-start`)
    #[command(name = "_session-created", hide = true)]
    SessionCreated { name: String },
    /// Internal: detect the workspace path containing `cwd` (for auto-activation)
    #[command(name = "_detect-workspace", hide = true)]
    DetectWorkspace { cwd: String },
    /// Internal: sidebar redraw loop (called by `aw dash sidebar`)
    #[command(name = "_sidebar-loop", hide = true)]
    SidebarLoop,
    /// Internal: list workspace names (used by tab completion)
    #[command(name = "_list-workspaces", hide = true)]
    ListWorkspaces,
    /// Internal: list base names (used by tab completion)
    #[command(name = "_list-bases", hide = true)]
    ListBases,
}

#[derive(Subcommand, Debug)]
pub enum DashCmd {
    /// Spawn a sidebar pane in the current session
    Sidebar {
        /// Which side of the session to pin it to
        #[arg(long, value_enum, default_value_t = SidebarSide::Left)]
        side: SidebarSide,
    },
    /// Print a one-line agent summary
    StatusLine,
    /// Switch-client to oldest waiting (or idle) pane
    NextReady,
    /// Toggle parked sentinel for a pane (default: current)
    Park {
        #[arg(long)]
        pane: Option<String>,
    },
    /// Toggle pinned sentinel for a workspace (floats it to the top in `aw dash`)
    Pin {
        workspace: String,
    },
    /// Dump full state snapshot as JSON
    Json,
    /// Prune state files for dead panes
    Gc,
}

#[derive(Subcommand, Debug)]
pub enum SelfCmd {
    /// Check whether a newer release is available on GitHub
    Check,
    /// Download the latest release and replace this binary in place
    Update {
        /// Skip the confirmation prompt
        #[arg(short, long)]
        yes: bool,
    },
}

#[derive(Subcommand, Debug)]
pub enum InstallCmd {
    /// Append `eval "$(aw shell-init <shell>)"` to the user's rc file
    Shell {
        #[arg(long)]
        shell: Option<ShellKind>,
    },
    /// Install the shared fallback skill for agents without prompt hooks
    Skill,
    /// Wire agent hooks or install the fallback skill
    Hooks {
        #[arg(long)]
        agent: Option<AgentKind>,
    },
    /// Install Rex keyboard shortcuts
    RexBindings {
        #[arg(long)]
        config: Option<std::path::PathBuf>,
        #[arg(long)]
        uninstall: bool,
    },
    /// Append tmux key bindings to your tmux config file. We auto-detect
    /// `~/.config/tmux/tmux.conf` (preferred) and `~/.tmux.conf` (legacy);
    /// pass `--config <path>` to override.
    TmuxBindings {
        #[arg(long)]
        config: Option<std::path::PathBuf>,
    },
    /// Install the optional Hammerspoon menu selector for Rex or Ghostty (macOS).
    /// Included in `aw install all` when both apps are present.
    Hammerspoon {
        /// Remove it instead of installing
        #[arg(long)]
        uninstall: bool,
    },
    /// Install shell integration, agent hooks and key bindings
    All,
}

/// Which side `aw dash sidebar` splits to. Left by default: the sidebar
/// is a reference column you glance at, and a left edge is a steadier
/// place for the eye to return to than one that moves with the width of
/// whatever is beside it.
#[derive(Copy, Clone, Debug, PartialEq, Eq, ValueEnum)]
#[value(rename_all = "lower")]
pub enum SidebarSide {
    Left,
    Right,
}

#[derive(Copy, Clone, Debug, ValueEnum)]
#[value(rename_all = "lower")]
pub enum AgentKind {
    Antigravity,
    Claude,
    Codex,
    Pi,
    Opencode,
    Kimi,
    All,
}

#[derive(Copy, Clone, Debug, ValueEnum)]
#[value(rename_all = "lower")]
pub enum ShellKind {
    Zsh,
    Bash,
    Fish,
}
