//! `mancerd` listens on a private Unix socket and runs one process per thread.

use std::path::PathBuf;
use std::process::ExitCode;

use clap::Parser;
use mancer_daemon::{Daemon, Settings};
use mancer_protocol::default_socket_path;

#[derive(Parser)]
#[command(name = "mancerd")]
struct Cli {
    /// Program and arguments for one agent. This replaces `agents.lua` for this process.
    #[arg(long, num_args = 1..)]
    agent: Vec<String>,
    /// Directory that holds `config.lua` and `middleware/`.
    /// The default is `$MANCER_CONFIG` or `~/.mancer`.
    #[arg(long)]
    config: Option<PathBuf>,
    /// Project directory used by `inside` and `outside` rules.
    #[arg(long)]
    project: Option<PathBuf>,
    /// Unix socket path.
    #[arg(long)]
    socket: Option<PathBuf>,
}

fn main() -> ExitCode {
    if std::env::args().nth(1).as_deref() == Some("--clean-env") {
        mancer_daemon::exec_clean_agent_env();
    }
    // `RUST_LOG=harn=info` is the switch. An unset variable stays quiet.
    if std::env::var("RUST_LOG")
        .ok()
        .is_some_and(|value| !value.trim().is_empty())
    {
        harn::init_tracing(false);
    }
    let cli = Cli::parse();
    let project = match cli.project {
        Some(path) => path,
        None => match std::env::current_dir() {
            Ok(path) => path,
            Err(error) => {
                eprintln!("mancerd: {error}");
                return ExitCode::from(1);
            }
        },
    };
    let config = match cli.config {
        Some(path) => path,
        None => match mancer_daemon::default_config_dir() {
            Ok(path) => path,
            Err(error) => {
                eprintln!("mancerd: {error}");
                return ExitCode::from(1);
            }
        },
    };
    let settings = Settings::new(project, cli.socket.unwrap_or_else(default_socket_path))
        .with_agent(cli.agent)
        .with_config_dir(Some(config));
    if let Err(error) = Daemon::run(settings) {
        eprintln!("mancerd: {error}");
        return ExitCode::from(1);
    }
    ExitCode::SUCCESS
}
