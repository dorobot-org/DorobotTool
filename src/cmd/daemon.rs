//! 守护进程管理

use super::pid::{is_process_running, read_pid, remove_pid_file, write_pid};
use crate::features::UsbMonitorHandle;
use crate::web;
use anyhow::{Context, Result};
use log::{error, info, warn};
use std::process;
use std::thread;
use std::time::Duration;

#[cfg(unix)]
use nix::sys::signal::{self, Signal};
#[cfg(unix)]
use nix::unistd::Pid;

/// Start the application
pub async fn start(daemon: bool, no_web: bool, db_path: &str) -> Result<()> {
    // Check if already running
    if let Some(pid) = read_pid()? {
        if is_process_running(pid) {
            warn!("Application is already running with PID: {}", pid);
            return Ok(());
        } else {
            warn!("Found stale PID file, removing...");
            remove_pid_file()?;
        }
    }

    if daemon {
        #[cfg(unix)]
        {
            info!("Starting in daemon mode...");
            start_daemon(no_web, db_path)?;
        }
        #[cfg(not(unix))]
        {
            error!("Daemon mode is only supported on Unix systems");
            process::exit(1);
        }
    } else {
        info!("Starting in foreground mode...");
        write_pid(process::id() as i32)?;

        #[cfg(unix)]
        setup_signal_handler()?;

        if let Err(e) = run_application(no_web, db_path).await {
            error!("Application error: {}", e);
            remove_pid_file()?;
            return Err(e);
        }

        // Ensure PID file cleanup occurs structurally instead of forcefully.
        let _ = remove_pid_file();
    }

    Ok(())
}

/// Start as a daemon using process spawn (avoids fork issues on macOS)
#[cfg(unix)]
fn start_daemon(no_web: bool, db_path: &str) -> Result<()> {
    use std::env;
    use std::fs::File;
    use std::os::unix::process::CommandExt;
    use std::process::Command;
    use std::process::Stdio;

    // Get the current executable path
    let exe = env::current_exe().context("Failed to get current executable")?;

    // Create output files
    let stdout = File::create("/tmp/dorobot.out").context("Failed to create stdout file")?;
    let stderr = File::create("/tmp/dorobot.err").context("Failed to create stderr file")?;

    let mut child_cmd = Command::new(&exe);
    child_cmd.arg("start");

    if no_web {
        child_cmd.arg("--no-web");
    }

    // Spawn child process with daemon environment variable
    let child = unsafe {
        child_cmd
            .arg("--db")
            .arg(db_path)
            .env("DOROBOT_DAEMON_CHILD", "1")
            .stdin(Stdio::null())
            .stdout(stdout)
            .stderr(stderr)
            .pre_exec(|| {
                // Create new session (detach from terminal)
                nix::unistd::setsid().map_err(std::io::Error::other)?;
                Ok(())
            })
            .spawn()
            .context("Failed to spawn daemon process")?
    };

    let pid = child.id() as i32;

    // Write PID file
    write_pid(pid)?;

    info!("Daemon process started with PID: {}", pid);

    // Parent exits, child continues
    Ok(())
}

/// Set up signal handler for graceful shutdown (Unix only)
#[cfg(unix)]
fn setup_signal_handler() -> Result<()> {
    // Refactored: We now use tokio built-in signal listeners natively inside `run_application`
    // to secure drop() unwinding correctly without abruptly exiting via `process::exit(0)`.
    Ok(())
}

/// The main application logic
pub async fn run_application(no_web: bool, db_path: &str) -> Result<()> {
    info!("DoRobotTool started (PID: {})", process::id());
    info!("Using database: {}", db_path);

    // Initialize database
    let db_pool = crate::db::init_db(db_path).await?;
    info!("Database initialized");

    // Start USB monitor
    let usb_handle = UsbMonitorHandle::new();
    usb_handle.start()?;

    // Create the FollowerManager (shared with web + websocket)
    // TODO: master id/name will come from [master] config once available.
    let follower_manager =
        crate::followers::FollowerManager::new("master-test".to_string(), "Master Arm".to_string());

    // Initialize Zenoh integration task boundaries
    let (shutdown_tx, shutdown_rx) = tokio::sync::mpsc::channel(1);

    let bridge_usb = usb_handle.clone();
    let bridge_db = db_pool.clone();

    tokio::spawn(async move {
        if let Err(e) =
            crate::features::zenoh_bridge::run_zenoh_bridge(bridge_usb, bridge_db, shutdown_rx)
                .await
        {
            error!("Zenoh bridge task exited with error: {}", e);
        }
    });

    #[cfg(unix)]
    let mut sigterm = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;

    // Main execution phase block tied to soft termination
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {
            info!("Received SIGINT. Tearing down application...");
        }
        _ = sigterm.recv() => {
            info!("Received SIGTERM. Tearing down application...");
        }
        res = async {
            if !no_web {
                info!("Starting web server...");
                web::run_server(usb_handle, db_pool, follower_manager).await
            } else {
                info!("Running without web server. Press Ctrl+C to exit.");
                std::future::pending::<()>().await;
                Ok(())
            }
        } => {
            if let Err(e) = res {
                error!("Core application server unexpectedly halted: {}", e);
            }
        }
    }

    // Gracefully instruct Zenoh and other tasks to tear down their allocated resources
    let _ = shutdown_tx.send(()).await;
    tokio::time::sleep(Duration::from_millis(500)).await;

    Ok(())
}

/// Stop the application
#[cfg(unix)]
pub fn stop() -> Result<()> {
    match read_pid()? {
        Some(pid) => {
            if is_process_running(pid) {
                info!("Stopping application (PID: {})...", pid);
                signal::kill(Pid::from_raw(pid), Signal::SIGTERM)
                    .context("Failed to send SIGTERM")?;

                let mut attempts = 0;
                while is_process_running(pid) && attempts < 10 {
                    thread::sleep(Duration::from_millis(500));
                    attempts += 1;
                }

                if is_process_running(pid) {
                    warn!("Process did not stop gracefully, sending SIGKILL...");
                    signal::kill(Pid::from_raw(pid), Signal::SIGKILL)
                        .context("Failed to send SIGKILL")?;
                }

                info!("Application stopped");
                remove_pid_file()?;
            } else {
                warn!("Process with PID {} is not running", pid);
                remove_pid_file()?;
            }
        }
        None => {
            warn!("Application is not running (no PID file found)");
        }
    }
    Ok(())
}

#[cfg(not(unix))]
pub fn stop() -> Result<()> {
    error!("Stop command is only supported on Unix systems");
    process::exit(1);
}

/// Restart the application
pub async fn restart(_daemon: bool, no_web: bool, db_path: &str) -> Result<()> {
    info!("Restarting application...");
    stop()?;
    thread::sleep(Duration::from_secs(1));
    // User requested restart to always run in (continue in) background
    start(true, no_web, db_path).await
}

/// Check if running as daemon child process
pub fn is_daemon_child() -> bool {
    std::env::var("DOROBOT_DAEMON_CHILD").is_ok()
}
