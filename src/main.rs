//! DoRobotTool - 守护进程 CLI 应用
//!
//! 支持的命令:
//! - `start`: 启动应用（默认前台，-d 后台）
//! - `stop`: 停止运行中的守护进程
//! - `restart`: 重启守护进程

use anyhow::Result;
use clap::{Parser, Subcommand};
use dorobot::cmd;

/// DoRobotTool - A daemon application with CLI control
#[derive(Parser)]
#[command(name = "dorobot")]
#[command(author, version, about, long_about = None)]
struct Cli {
    #[command(subcommand)]
    command: Command,

    /// Database file path
    #[arg(long, default_value = "dorobot.db", global = true)]
    db: String,
}

#[derive(Subcommand)]
enum Command {
    /// Start the application
    Start {
        /// Run as a daemon (background mode)
        #[arg(short = 'd', long = "daemon")]
        daemon: bool,

        /// Disable the web server
        #[arg(long = "no-web")]
        no_web: bool,
    },
    /// Stop the running application
    Stop,
    /// Restart the application (runs in background)
    Restart {
        /// Disable the web server
        #[arg(long = "no-web")]
        no_web: bool,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();

    // Check if we're running as a daemon child process
    if cmd::is_daemon_child() {
        // Init rotating file logger
        env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"))
            .target(env_logger::Target::Pipe(Box::new(
                dorobot::logger::RotatingFileAppender::new(),
            )))
            .init();

        let no_web = match &cli.command {
            Command::Start { no_web, .. } => *no_web,
            Command::Restart { no_web, .. } => *no_web,
            _ => false,
        };
        // This is the spawned daemon child - run the application directly
        return cmd::run_application(no_web, &cli.db).await;
    } else {
        // Init standard terminal logger
        env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    }

    match cli.command {
        Command::Start { daemon, no_web } => cmd::start(daemon, no_web, &cli.db).await,
        Command::Stop => cmd::stop(),
        Command::Restart { no_web } => cmd::restart(true, no_web, &cli.db).await,
    }
}
