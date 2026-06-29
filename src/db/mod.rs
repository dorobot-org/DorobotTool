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

    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS follower_bindings (
            follower_id   TEXT NOT NULL,
            master_id     TEXT NOT NULL,
            follower_name TEXT NOT NULL,
            bound_at      TEXT NOT NULL DEFAULT (datetime('now')),
            unbound_at    TEXT,
            PRIMARY KEY (follower_id, master_id)
        );
        "#,
    )
    .execute(&pool)
    .await
    .context("Failed to create follower_bindings table")?;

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

/// 从臂绑定记录数据模型
#[derive(Debug, sqlx::FromRow, Clone)]
pub struct FollowerBinding {
    pub follower_id: String,
    pub master_id: String,
    pub follower_name: String,
    pub bound_at: String,
    pub unbound_at: Option<String>,
}

/// 插入一条新的从臂绑定记录
pub async fn insert_follower_binding(
    pool: &SqlitePool,
    follower_id: &str,
    master_id: &str,
    follower_name: &str,
) -> Result<()> {
    sqlx::query(
        r#"
        INSERT INTO follower_bindings (follower_id, master_id, follower_name)
        VALUES (?, ?, ?)
        "#,
    )
    .bind(follower_id)
    .bind(master_id)
    .bind(follower_name)
    .execute(pool)
    .await
    .context("Failed to insert follower binding")?;

    Ok(())
}

/// 查询某主臂当前所有有效（未解绑）的绑定记录
pub async fn get_active_bindings(
    pool: &SqlitePool,
    master_id: &str,
) -> Result<Vec<FollowerBinding>> {
    let bindings = sqlx::query_as::<_, FollowerBinding>(
        r#"
        SELECT follower_id, master_id, follower_name, bound_at, unbound_at
        FROM follower_bindings
        WHERE unbound_at IS NULL AND master_id = ?
        "#,
    )
    .bind(master_id)
    .fetch_all(pool)
    .await
    .context("Failed to query active bindings")?;

    Ok(bindings)
}

/// 解绑从臂（软删除，设置 unbound_at）。返回是否有记录被更新。
pub async fn unbind_follower(
    pool: &SqlitePool,
    follower_id: &str,
    master_id: &str,
) -> Result<bool> {
    let result = sqlx::query(
        r#"
        UPDATE follower_bindings
        SET unbound_at = datetime('now')
        WHERE follower_id = ? AND master_id = ? AND unbound_at IS NULL
        "#,
    )
    .bind(follower_id)
    .bind(master_id)
    .execute(pool)
    .await
    .context("Failed to unbind follower")?;

    Ok(result.rows_affected() > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn setup_test_db() -> SqlitePool {
        init_db(":memory:").await.expect("Failed to init test db")
    }

    #[tokio::test]
    async fn test_create_bindings_table() {
        let pool = setup_test_db().await;
        insert_follower_binding(&pool, "f1", "m1", "Follower 1")
            .await
            .expect("insert failed");
        let bindings = get_active_bindings(&pool, "m1").await.expect("query failed");
        assert_eq!(bindings.len(), 1);
    }

    #[tokio::test]
    async fn test_insert_and_get_binding() {
        let pool = setup_test_db().await;
        insert_follower_binding(&pool, "follower-001", "master-a", "Left Arm")
            .await
            .expect("insert failed");

        let bindings = get_active_bindings(&pool, "master-a")
            .await
            .expect("query failed");

        assert_eq!(bindings.len(), 1);
        let b = &bindings[0];
        assert_eq!(b.follower_id, "follower-001");
        assert_eq!(b.master_id, "master-a");
        assert_eq!(b.follower_name, "Left Arm");
        assert!(b.unbound_at.is_none());
        assert!(!b.bound_at.is_empty());
    }

    #[tokio::test]
    async fn test_unbind_follower() {
        let pool = setup_test_db().await;
        insert_follower_binding(&pool, "follower-001", "master-a", "Left Arm")
            .await
            .expect("insert failed");

        let updated = unbind_follower(&pool, "follower-001", "master-a")
            .await
            .expect("unbind failed");
        assert!(updated);

        let active = get_active_bindings(&pool, "master-a")
            .await
            .expect("query failed");
        assert!(active.is_empty());

        let all: Vec<FollowerBinding> = sqlx::query_as::<_, FollowerBinding>(
            "SELECT follower_id, master_id, follower_name, bound_at, unbound_at FROM follower_bindings",
        )
        .fetch_all(&pool)
        .await
        .expect("query failed");
        assert_eq!(all.len(), 1);
        assert!(all[0].unbound_at.is_some());
    }

    #[tokio::test]
    async fn test_unbind_nonexistent() {
        let pool = setup_test_db().await;
        let updated = unbind_follower(&pool, "ghost", "master-a")
            .await
            .expect("unbind failed");
        assert!(!updated);
    }

    #[tokio::test]
    async fn test_multiple_bindings_same_master() {
        let pool = setup_test_db().await;
        insert_follower_binding(&pool, "f1", "m1", "Follower 1")
            .await
            .expect("insert failed");
        insert_follower_binding(&pool, "f2", "m1", "Follower 2")
            .await
            .expect("insert failed");
        insert_follower_binding(&pool, "f3", "m1", "Follower 3")
            .await
            .expect("insert failed");

        let bindings = get_active_bindings(&pool, "m1").await.expect("query failed");
        assert_eq!(bindings.len(), 3);

        let updated = unbind_follower(&pool, "f2", "m1").await.expect("unbind failed");
        assert!(updated);

        let bindings = get_active_bindings(&pool, "m1").await.expect("query failed");
        assert_eq!(bindings.len(), 2);
        assert!(bindings.iter().all(|b| b.follower_id != "f2"));
    }

    #[tokio::test]
    async fn test_multiple_masters() {
        let pool = setup_test_db().await;
        insert_follower_binding(&pool, "shared-follower", "m1", "Follower")
            .await
            .expect("insert failed");
        insert_follower_binding(&pool, "shared-follower", "m2", "Follower")
            .await
            .expect("insert failed");

        let m1 = get_active_bindings(&pool, "m1").await.expect("query failed");
        let m2 = get_active_bindings(&pool, "m2").await.expect("query failed");
        assert_eq!(m1.len(), 1);
        assert_eq!(m2.len(), 1);
        assert_eq!(m1[0].master_id, "m1");
        assert_eq!(m2[0].master_id, "m2");

        let updated = unbind_follower(&pool, "shared-follower", "m1")
            .await
            .expect("unbind failed");
        assert!(updated);

        let m1 = get_active_bindings(&pool, "m1").await.expect("query failed");
        let m2 = get_active_bindings(&pool, "m2").await.expect("query failed");
        assert!(m1.is_empty());
        assert_eq!(m2.len(), 1);
    }
}
