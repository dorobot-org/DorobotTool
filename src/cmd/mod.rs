//! 命令控制模块
//!
//! 包含守护进程管理和 PID 文件处理

mod daemon;
mod pid;

pub use daemon::{is_daemon_child, restart, run_application, start, stop};
pub use pid::{get_pid_file, is_process_running, read_pid, remove_pid_file, write_pid};
