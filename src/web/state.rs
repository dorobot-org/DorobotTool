//! 应用状态

use crate::features::UsbMonitorHandle;
use crate::followers::FollowerManager;
use sqlx::SqlitePool;

/// 共享应用状态
#[derive(Clone)]
pub struct AppState {
    /// USB 监控句柄
    pub usb_monitor: UsbMonitorHandle,
    /// 数据库连接池
    pub db_pool: SqlitePool,
    /// 从臂管理器
    pub follower_manager: FollowerManager,
}

impl AppState {
    pub fn new(
        usb_monitor: UsbMonitorHandle,
        db_pool: SqlitePool,
        follower_manager: FollowerManager,
    ) -> Self {
        Self {
            usb_monitor,
            db_pool,
            follower_manager,
        }
    }
}
