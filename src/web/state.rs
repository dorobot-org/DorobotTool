//! 应用状态

use crate::features::UsbMonitorHandle;
use sqlx::SqlitePool;

/// 共享应用状态
#[derive(Clone)]
pub struct AppState {
    /// USB 监控句柄
    pub usb_monitor: UsbMonitorHandle,
    /// 数据库连接池
    pub db_pool: SqlitePool,
}

impl AppState {
    pub fn new(usb_monitor: UsbMonitorHandle, db_pool: SqlitePool) -> Self {
        Self {
            usb_monitor,
            db_pool,
        }
    }
}
