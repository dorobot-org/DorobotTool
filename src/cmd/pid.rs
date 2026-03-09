//! PID 文件管理

use anyhow::{Context, Result};
use log::info;
use std::fs;
use std::io::{Read, Write};
use std::path::PathBuf;

#[cfg(unix)]
use nix::sys::signal;
#[cfg(unix)]
use nix::unistd::Pid;

/// Get the PID file path
pub fn get_pid_file() -> PathBuf {
    std::env::temp_dir().join("dorobot.pid")
}

/// Read PID from file
pub fn read_pid() -> Result<Option<i32>> {
    let pid_file = get_pid_file();
    if !pid_file.exists() {
        return Ok(None);
    }

    let mut file = fs::File::open(&pid_file).context("Failed to open PID file")?;
    let mut content = String::new();
    file.read_to_string(&mut content)
        .context("Failed to read PID file")?;

    let pid: i32 = content
        .trim()
        .parse()
        .context("Failed to parse PID from file")?;

    Ok(Some(pid))
}

/// Write PID to file
pub fn write_pid(pid: i32) -> Result<()> {
    let pid_file = get_pid_file();
    let mut file = fs::File::create(&pid_file).context("Failed to create PID file")?;
    write!(file, "{}", pid).context("Failed to write PID to file")?;
    info!("PID file created: {:?}", pid_file);
    Ok(())
}

/// Remove PID file
pub fn remove_pid_file() -> Result<()> {
    let pid_file = get_pid_file();
    if pid_file.exists() {
        fs::remove_file(&pid_file).context("Failed to remove PID file")?;
        info!("PID file removed: {:?}", pid_file);
    }
    Ok(())
}

/// Check if a process is running
#[cfg(unix)]
pub fn is_process_running(pid: i32) -> bool {
    signal::kill(Pid::from_raw(pid), None).is_ok()
}

#[cfg(not(unix))]
pub fn is_process_running(_pid: i32) -> bool {
    true
}
