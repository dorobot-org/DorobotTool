//! 数据库模块
//!
//! 提供 SQLite 数据库连接管理和数据访问接口

use anyhow::{Context, Result};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePool, SqlitePoolOptions};
use std::path::Path;
use std::str::FromStr;

/// 初始化数据库连接池并执行迁移
pub async fn init_db(db_path: &str) -> Result<SqlitePool> {
    // 确保数据库文件所在目录存在
    if let Some(parent) = Path::new(db_path).parent() {
        std::fs::create_dir_all(parent).context("Failed to create database directory")?;
    }

    // 创建连接选项 (如果文件不存在则创建)
    let options = SqliteConnectOptions::from_str(db_path)?.create_if_missing(true);

    // 创建连接池
    let pool = SqlitePoolOptions::new()
        .max_connections(5)
        .connect_with(options)
        .await
        .context("Failed to connect to database")?;

    // 初始化表结构

    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS usb_devices (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            device_name TEXT NOT NULL UNIQUE,
            vid INTEGER NOT NULL,
            pid INTEGER NOT NULL,
            serial TEXT NOT NULL,
            port_path TEXT NOT NULL,
            created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
            UNIQUE(vid, pid, serial, port_path)
        );
        "#,
    )
    .execute(&pool)
    .await
    .context("Failed to run database migration")?;

    Ok(pool)
}

/// USB 设备据模型
#[derive(Debug, sqlx::FromRow)]
pub struct UsbDeviceModel {
    pub id: i64,
    pub device_name: String,
    pub vid: i64,
    pub pid: i64,
    pub serial: String,
    pub port_path: String,
    pub created_at: Option<String>,
}
