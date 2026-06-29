//! 从臂管理模块
//!
//! - `types`: 数据结构定义（FollowerInfo / ArmAnnounce / FollowerVo 等）
//! - `manager`: FollowerManager 核心逻辑（announce 处理 + 连接管理 + 广播）

pub mod manager;
pub mod types;

pub use manager::FollowerManager;
pub use types::*;
