//! DoRobotTool - 模块化守护进程应用
//!
//! # 模块结构
//! - `cmd`: 命令控制（守护进程管理）
//! - `web`: HTTP 服务（axum）
//! - `features`: 功能模块（USB 监控等）

pub mod cmd;
pub mod db;
pub mod features;
pub mod followers;
pub mod logger;
pub mod web;
