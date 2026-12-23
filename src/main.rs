mod cli;
mod config;
mod dash;
mod git;
mod hook;
mod install;
mod instructions;
mod manifest;
mod manager;
mod paths;
mod output;
mod mux;
mod rex;
mod self_update;
mod shell;
mod workspace;
mod worker;

use anyhow::Result;
use clap::Parser;
use cli::{Cli, Cmd, DashCmd, SelfCmd};

fn main() -> Result<()> {
    let cli = Cli::parse();
    if let Cmd::Backend { name } = &cli.command {
        return mux::configure(name.as_deref());
    }
    match &cli.command {
        Cmd::Worker(_) | Cmd::WorkerRunner { .. } | Cmd::WorkerReturn { .. } | Cmd::Migrate { .. } | Cmd::Notify(_) | Cmd::Focus { session: Some(_), .. } => mux::select_rex(),
        Cmd::Hook { .. } => mux::select_hook(),
        _ => mux::select()?,
    }
    if matches!(&cli.command, Cmd::Resurrect { dry_run: false, .. }) {
        install::maintain();
    }
    match cli.command {
        Cmd::Backend { .. } => unreachable!(),
        Cmd::Maintain => { install::maintain(); Ok(()) },
        Cmd::Manager(args) => manager::run(args),
        Cmd::Ask {question} => manager::ask(&question.join(" ")),
        Cmd::Catchup {ai:true, ..} => manager::ask(manager::CATCHUP),
        Cmd::Catchup {all,seen,json,..} => manager::catchup(all,seen,json),
        Cmd::History(args) => manager::history(args),
        Cmd::Resume {id} => manager::resume(&id),
        Cmd::Worker(args) => worker::run(args),
        Cmd::WorkerRunner { id } => worker::runner(&id),
        Cmd::WorkerReturn { block } => worker::collapse(&block),
        Cmd::Context => instructions::run(None, true),
        Cmd::Instructions { action } => instructions::run(action, false),
        Cmd::Doctor => install::doctor(),
        Cmd::Output(args) => output::run(args),
        Cmd::Layout { action } => rex::layout::configure(&action),
        Cmd::RexPanel { panel } => rex::layout::panel(&panel),
        Cmd::Notify(args) => dash::notify::send(args),
        Cmd::Focus { pane, session: Some(session) } => dash::notify::focus(&pane, &session),
        Cmd::Focus { pane, session: None } => mux::switch_to_pane(&pane),
        Cmd::Init { base } => workspace::init::run(&base),
        Cmd::Create { name, base } => workspace::create::run(&name, &base),
        Cmd::List => workspace::list::run(),
        Cmd::Start { name, no_tmux } => workspace::start::run(&name, no_tmux),
        Cmd::Delete { name } => workspace::delete::run(&name),
        Cmd::Config => workspace::config_show::run(),
        Cmd::EditConfig => workspace::edit::edit_config(),
        Cmd::EditBase { base } => workspace::edit::edit_base(&base),
        Cmd::Sync => workspace::sync::run(),
        Cmd::Reset { hard } => workspace::reset::run(hard),
        Cmd::OpenHome => workspace::edit::open_home(),
        Cmd::Resurrect { dry_run, per_minute } => workspace::resurrect::run(dry_run, per_minute),
        Cmd::Migrate { dry_run, per_minute, timeout } => workspace::migrate::run(dry_run, per_minute, timeout),
        Cmd::Snapshot => workspace::resurrect::snapshot(),

        Cmd::Switch { .. } => dash::switch::cmd_json(),
        Cmd::Dash { command, filter } => match command {
            None => dash::tui::run_popup(filter),
            Some(DashCmd::Sidebar { side }) => dash::tui::run_sidebar(side),
            Some(DashCmd::StatusLine) => dash::cmd_status_line(),
            Some(DashCmd::NextReady) => dash::cmd_next_ready(),
            Some(DashCmd::Park { pane }) => dash::cmd_park(pane.as_deref()),
            Some(DashCmd::Pin { workspace }) => dash::cmd_pin(&workspace),
            Some(DashCmd::Json) => dash::cmd_json(),
            Some(DashCmd::Gc) => dash::cmd_gc(),
        },

        Cmd::Hook { agent, event, prompt } => hook::run(agent, &event, prompt),

        Cmd::ShellInit { shell } => shell::init::run(shell),
        Cmd::Completions { shell } => shell::completions::run(shell),

        Cmd::Install { command } => install::run(command),

        Cmd::SelfMgmt { command } => match command {
            SelfCmd::Check => self_update::check(),
            SelfCmd::Update { yes } => self_update::update(yes),
        },

        Cmd::ShellStart { name, no_tmux } => workspace::start::shell_start(&name, no_tmux),
        Cmd::SessionCreated { name } => workspace::start::session_created(&name),
        Cmd::DetectWorkspace { cwd } => shell::detect::run(&cwd),
        Cmd::SidebarLoop => dash::tui::run_sidebar_loop(),
        Cmd::ListWorkspaces => workspace::listing::list_workspaces(),
        Cmd::ListBases => workspace::listing::list_bases(),
    }
}

/// Unused now that every subcommand is implemented. Retained as a lever in
/// case we add a new subcommand variant before it has a real handler — the
/// `unreachable!` makes that fail loudly in tests rather than printing a
/// generic clap error.
#[allow(dead_code)]
fn stub(name: &str, args: &[(&str, &str)]) -> Result<()> {
    let argstr = args
        .iter()
        .filter(|(_, v)| !v.is_empty())
        .map(|(k, v)| format!("{}={}", k, v))
        .collect::<Vec<_>>()
        .join(" ");
    eprintln!(
        "aw: subcommand '{}' is not yet implemented{}",
        name,
        if argstr.is_empty() { String::new() } else { format!(" (args: {})", argstr) }
    );
    std::process::exit(101)
}
