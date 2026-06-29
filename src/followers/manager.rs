//! FollowerManager —— 从臂状态聚合、连接管理与广播

use crate::followers::types::*;
use sqlx::SqlitePool;
use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

/// 心跳超时阈值：超过此时长未收到 announce → 标记 Offline
const TIMEOUT: Duration = Duration::from_secs(3);

/// 广播通道容量
const BROADCAST_CAPACITY: usize = 32;

/// 从臂管理器
///
/// 聚合所有从臂的实时 announce 状态，维护当前连接目标，
/// 并通过 broadcast 通道向 WebSocket 推送从臂列表变更。
#[derive(Clone)]
pub struct FollowerManager {
    pub master_id: String,
    pub master_name: String,
    followers: Arc<RwLock<HashMap<String, FollowerInfo>>>,
    connected_id: Arc<RwLock<Option<String>>>,
    update_tx: tokio::sync::broadcast::Sender<Vec<FollowerVo>>,
}

impl FollowerManager {
    /// 创建一个新的 FollowerManager
    pub fn new(master_id: String, master_name: String) -> Self {
        let (update_tx, _rx) = tokio::sync::broadcast::channel(BROADCAST_CAPACITY);
        Self {
            master_id,
            master_name,
            followers: Arc::new(RwLock::new(HashMap::new())),
            connected_id: Arc::new(RwLock::new(None)),
            update_tx,
        }
    }

    /// 订阅从臂列表更新（供 WebSocket 使用）
    pub fn subscribe(&self) -> tokio::sync::broadcast::Receiver<Vec<FollowerVo>> {
        self.update_tx.subscribe()
    }

    /// 返回当前从臂列表（VO 形式）
    pub fn get_followers(&self) -> Vec<FollowerVo> {
        let map = self.followers.read().unwrap();
        map.values().map(|info| self.info_to_vo(info)).collect()
    }

    /// 是否已连接到某个从臂
    pub fn is_connected(&self) -> bool {
        self.connected_id.read().unwrap().is_some()
    }

    /// 获取当前连接的从臂 id
    pub fn get_connected_id(&self) -> Option<String> {
        self.connected_id.read().unwrap().clone()
    }

    /// 处理一条 announce 消息
    ///
    /// 仅处理 follower 类型；master 类型直接忽略。
    /// 更新/插入对应 FollowerInfo，检测到状态变更时触发广播。
    pub fn handle_announce(&self, announce: ArmAnnounce) {
        if !announce.is_follower() {
            return;
        }

        let new_status = FollowerStatus::from_announce_str(&announce.status);
        let changed;
        {
            let mut map = self.followers.write().unwrap();
            match map.get_mut(&announce.id) {
                Some(existing) => {
                    changed = existing.status != new_status
                        || existing.bound_master_id != announce.bound_master_id
                        || existing.error != announce.error;
                    existing.name = announce.name;
                    existing.host = announce.host;
                    existing.status = new_status;
                    existing.bound_master_id = announce.bound_master_id;
                    existing.error = announce.error;
                    existing.last_seen = Instant::now();
                    existing.from_db = false;
                }
                None => {
                    changed = true;
                    map.insert(
                        announce.id.clone(),
                        FollowerInfo {
                            id: announce.id,
                            name: announce.name,
                            host: announce.host,
                            status: new_status,
                            bound_master_id: announce.bound_master_id,
                            error: announce.error,
                            last_seen: Instant::now(),
                            from_db: false,
                        },
                    );
                }
            }
        }

        if changed {
            self.broadcast();
        }
    }

    /// 检查心跳超时：超过 3s 未收到 announce 的从臂标记为 Offline。
    /// 返回本次被标记为 Offline 的从臂 id 列表。
    pub fn check_timeouts(&self) -> Vec<String> {
        let mut timed_out = Vec::new();
        {
            let mut map = self.followers.write().unwrap();
            let now = Instant::now();
            for info in map.values_mut() {
                if info.status != FollowerStatus::Offline
                    && now.saturating_duration_since(info.last_seen) > TIMEOUT
                {
                    info.status = FollowerStatus::Offline;
                    timed_out.push(info.id.clone());
                }
            }
        }

        if !timed_out.is_empty() {
            self.broadcast();
        }
        timed_out
    }

    /// 设置当前连接的从臂。如果已存在连接则返回错误。
    pub fn set_connected(&self, follower_id: &str) -> Result<(), String> {
        let mut connected = self.connected_id.write().unwrap();
        if let Some(existing) = connected.as_ref() {
            return Err(format!("already connected to {}", existing));
        }
        *connected = Some(follower_id.to_string());
        Ok(())
    }

    /// 清除当前连接，返回之前连接的从臂 id（若有）。
    pub fn set_disconnected(&self) -> Option<String> {
        let mut connected = self.connected_id.write().unwrap();
        connected.take()
    }

    /// 在 DB 中写入一条绑定记录
    pub fn mark_bound_in_db(
        &self,
        db: &SqlitePool,
        follower_id: &str,
        follower_name: &str,
    ) -> impl Future<Output = anyhow::Result<()>> {
        let db = db.clone();
        let master_id = self.master_id.clone();
        let follower_id = follower_id.to_string();
        let follower_name = follower_name.to_string();
        async move {
            crate::db::insert_follower_binding(&db, &follower_id, &master_id, &follower_name).await
        }
    }

    /// 在 DB 中标记解绑（更新 unbound_at），返回是否有记录被更新。
    pub fn mark_unbound_in_db(
        &self,
        db: &SqlitePool,
        follower_id: &str,
    ) -> impl Future<Output = anyhow::Result<bool>> {
        let db = db.clone();
        let master_id = self.master_id.clone();
        let follower_id = follower_id.to_string();
        async move { crate::db::unbind_follower(&db, &follower_id, &master_id).await }
    }

    /// 将 FollowerInfo 转换为对外 VO
    fn info_to_vo(&self, info: &FollowerInfo) -> FollowerVo {
        let is_bound_to_us = info.bound_master_id.as_deref() == Some(self.master_id.as_str());
        FollowerVo {
            id: info.id.clone(),
            name: info.name.clone(),
            host: info.host.clone(),
            status: info.status.as_str().to_string(),
            bound_master_id: info.bound_master_id.clone(),
            is_bound_to_us,
            error: info.error.clone(),
        }
    }

    /// 构建当前从臂列表并广播
    fn broadcast(&self) {
        let vos = self.get_followers();
        let _ = self.update_tx.send(vos);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manager() -> FollowerManager {
        FollowerManager::new("m1".to_string(), "Master 1".to_string())
    }

    fn follower_announce(id: &str, status: &str, bound: Option<&str>) -> ArmAnnounce {
        ArmAnnounce {
            protocol_version: 1,
            service_type: "follower".to_string(),
            id: id.to_string(),
            name: format!("Name {}", id),
            host: "host".to_string(),
            status: status.to_string(),
            bound_master_id: bound.map(|s| s.to_string()),
            error: None,
        }
    }

    #[test]
    fn test_new_manager() {
        let mgr = manager();
        assert_eq!(mgr.master_id, "m1");
        assert_eq!(mgr.master_name, "Master 1");
        assert!(!mgr.is_connected());
        assert!(mgr.get_connected_id().is_none());
        assert!(mgr.get_followers().is_empty());
    }

    #[test]
    fn test_handle_announce_follower() {
        let mgr = manager();
        mgr.handle_announce(follower_announce("f1", "unbound", None));

        let list = mgr.get_followers();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, "f1");
        assert_eq!(list[0].status, "unbound");
        assert!(list[0].bound_master_id.is_none());
    }

    #[test]
    fn test_handle_announce_master() {
        let mgr = manager();
        let mut a = follower_announce("other-master", "idle", None);
        a.service_type = "master".to_string();
        mgr.handle_announce(a);

        assert!(mgr.get_followers().is_empty());
    }

    #[test]
    fn test_handle_announce_status_change() {
        let mgr = manager();
        mgr.handle_announce(follower_announce("f1", "unbound", None));
        mgr.handle_announce(follower_announce("f1", "bound_connected", Some("m1")));

        let list = mgr.get_followers();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].status, "bound_connected");
        assert_eq!(list[0].bound_master_id, Some("m1".to_string()));
    }

    #[test]
    fn test_set_connected() {
        let mgr = manager();
        assert!(mgr.set_connected("f1").is_ok());
        assert!(mgr.is_connected());
        assert_eq!(mgr.get_connected_id(), Some("f1".to_string()));
    }

    #[test]
    fn test_set_connected_when_already_connected() {
        let mgr = manager();
        mgr.set_connected("f1").unwrap();
        let res = mgr.set_connected("f2");
        assert!(res.is_err());
        assert_eq!(mgr.get_connected_id(), Some("f1".to_string()));
    }

    #[test]
    fn test_set_disconnected() {
        let mgr = manager();
        mgr.set_connected("f1").unwrap();

        let old = mgr.set_disconnected();
        assert_eq!(old, Some("f1".to_string()));
        assert!(!mgr.is_connected());

        let again = mgr.set_disconnected();
        assert!(again.is_none());
    }

    #[test]
    fn test_check_timeouts() {
        let mgr = manager();
        mgr.handle_announce(follower_announce("f1", "bound_connected", Some("m1")));

        {
            let mut map = mgr.followers.write().unwrap();
            let info = map.get_mut("f1").unwrap();
            info.last_seen = info
                .last_seen
                .checked_sub(Duration::from_secs(4))
                .expect("clock too young for test");
        }

        let timed = mgr.check_timeouts();
        assert_eq!(timed, vec!["f1".to_string()]);

        let list = mgr.get_followers();
        assert_eq!(list[0].status, "offline");
    }

    #[test]
    fn test_broadcast_on_change() {
        let mgr = manager();
        let mut rx = mgr.subscribe();

        mgr.handle_announce(follower_announce("f1", "unbound", None));

        let received = rx.try_recv().expect("should have received a broadcast");
        assert_eq!(received.len(), 1);
        assert_eq!(received[0].id, "f1");
    }

    #[test]
    fn test_bound_to_us_detection() {
        let mgr = manager();
        mgr.handle_announce(follower_announce("f1", "bound_connected", Some("m1")));
        mgr.handle_announce(follower_announce("f2", "bound_idle", Some("m2")));

        let list = mgr.get_followers();
        let f1 = list.iter().find(|v| v.id == "f1").unwrap();
        let f2 = list.iter().find(|v| v.id == "f2").unwrap();
        assert!(f1.is_bound_to_us);
        assert!(!f2.is_bound_to_us);
    }
}
