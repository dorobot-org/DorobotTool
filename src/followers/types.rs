//! 从臂相关数据结构定义

use serde::{Deserialize, Serialize};
use std::time::Instant;

/// 从臂状态
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum FollowerStatus {
    Unbound,
    BoundIdle,
    BoundConnected,
    Offline,
}

impl FollowerStatus {
    /// 从 announce 的 status 字符串解析状态
    pub fn from_announce_str(s: &str) -> FollowerStatus {
        match s {
            "unbound" => FollowerStatus::Unbound,
            "bound_idle" => FollowerStatus::BoundIdle,
            "bound_connected" => FollowerStatus::BoundConnected,
            "offline" => FollowerStatus::Offline,
            _ => FollowerStatus::Unbound,
        }
    }

    /// 转为对外字符串表示
    pub fn as_str(&self) -> &'static str {
        match self {
            FollowerStatus::Unbound => "unbound",
            FollowerStatus::BoundIdle => "bound_idle",
            FollowerStatus::BoundConnected => "bound_connected",
            FollowerStatus::Offline => "offline",
        }
    }
}

/// 主臂内部维护的单个从臂信息
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FollowerInfo {
    pub id: String,
    pub name: String,
    pub host: String,
    pub status: FollowerStatus,
    pub bound_master_id: Option<String>,
    pub error: Option<String>,
    #[serde(skip, default = "Instant::now")]
    pub last_seen: Instant,
    #[serde(skip)]
    pub from_db: bool,
}

/// announce 广播消息体（主臂/从臂均使用）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArmAnnounce {
    pub protocol_version: u32,
    pub service_type: String,
    pub id: String,
    pub name: String,
    pub host: String,
    pub status: String,
    pub bound_master_id: Option<String>,
    pub error: Option<String>,
}

impl ArmAnnounce {
    pub fn is_follower(&self) -> bool {
        self.service_type == "follower"
    }
    pub fn is_master(&self) -> bool {
        self.service_type == "master"
    }
}

/// 对外（REST/WebSocket）暴露的从臂视图对象
#[derive(Debug, Clone, Serialize)]
pub struct FollowerVo {
    pub id: String,
    pub name: String,
    pub host: String,
    pub status: String, // "unbound" | "bound_idle" | "bound_connected" | "offline"
    pub bound_master_id: Option<String>,
    pub is_bound_to_us: bool,
    pub error: Option<String>,
}
