# DoRobot + LeRobot 主从臂远程控制方案

## 目标

主臂由 DoRobotTool 控制，从臂由 LeRobot 控制。主臂和从臂通过 Zenoh 网络解耦通信，首次连接自动建立双向绑定，绑定后仅绑定双方可互连，支持解绑。

---

## 通信分层

```
┌───────────────────────────────┐     Zenoh (唯一跨主机通道)    ┌────────────────────────────────┐
│  主臂主机                      │  ◄══════════════════════►   │  从臂主机                        │
│                               │   announce (Pub/Sub)         │                                │
  │  DoRobotTool (Rust)           │   connect/unbind (Query)    │  lerobot_follower.py (Python)  │
  │  service_type = "master"      │   joint_state  (Pub/Sub)    │  service_type = "follower"     │
  │  id = <unique-id>             │   telemetry (Pub/Sub) ◄─────│  id = <unique-id>              │
  │                               │   camera (Pub/Sub) ◄────────│                                │
│       │                       │                              │       │                        │
│       │ localhost:3000        │                              │       │ local file (原子写)     │
│  ┌────▼──────────┐            │                              │  ┌────▼──────────────┐         │
│  │ Dashboard     │            │                              │  │ follower_binding  │         │
│  │ (WebSocket)   │            │                              │  │ .json (持久化)     │         │
│  └───────────────┘            │                              │  └───────────────────┘         │
│       │                       │                              │                                │
│  ┌────▼──────────┐            │                              │                                │
│  │ dorobot.db    │            │                              │                                │
│  │ (绑定记录)     │            │                              │                                │
│  └───────────────┘            │                              │                                │
└───────────────────────────────┘                              └────────────────────────────────┘
```

- **Zenoh** = 唯一跨主机通道。announce、joint_state、telemetry、camera 用 Pub/Sub；connect、disconnect、unbind 用 **Queryable**。
- **WebSocket** = 主臂本地 Dashboard 渲染，不参与主从臂通信。
- **`follower_binding.json`** = 从臂端绑定关系持久化（原子写入）。
- **`dorobot.db`** = 主臂端绑定关系持久化（SQLite，项目已有）。
- **多播自动发现** = 默认，无需配置 IP。仅跨子网时需要 `zenoh_router_url`。
- **双向解绑** = 主臂（Dashboard）和从臂（CLI `--unbind`）均可发起解绑。

---

## 核心概念

| 概念 | 说明 | 持久化位置 |
|------|------|-----------|
| **绑定 (Bind)** | 主臂首次连接从臂时自动建立的独占关系 | 从臂 `follower_binding.json` + 主臂 `dorobot.db` |
| **连接 (Connect)** | 已绑定的双方建立实时数据流 | 否 (内存) |
| **解绑 (Unbind)** | 删除绑定关系，**主臂或从臂均可发起**。主臂通过 Dashboard 操作，从臂通过 CLI `--unbind` 操作 | 两侧同步删除 |
| **遥测 (Telemetry)** | 连接后从臂周期性上报自身关节角、延迟、状态、摄像头帧到主臂 Dashboard | 否 (实时流) |

规则：
- 未绑定的从臂可被任意主臂连接（连接即绑定），或仅绑定不连接
- 已绑定的从臂只能被其绑定的主臂连接
- 断开连接不解除绑定
- 解绑后从臂回到未绑定状态，可被任意主臂重新绑定

---

## 状态机

### 从臂状态 (Follower)

```
                         首次 connect (自动绑定)
         ┌──────────┐ ──────────────────────────► ┌───────────────────┐
         │ UNBOUND  │                              │ BOUND             │
         │ (未绑定)  │                              │ (已绑定)           │
         └──────────┘ ◄────────────────────────── └───────┬───────────┘
               ▲            unbind (解绑)                  │
               │                                           │
               │                              ┌────────────┴───────────┐
               │                              ▼                        ▼
               │                     ┌─────────────────┐    ┌─────────────────────┐
               │                     │ BOUND_IDLE      │    │ BOUND_CONNECTED     │
               │                     │ (未连接)         │    │ (已连接，数据流中)     │
               │                     └─────────────────┘    └─────────────────────┘
               │                              │                        │
               │                         connect (绑定主臂)     disconnect / 超时
               └──────────────────────────────┘────────────────────────┘
                              unbind                            unbind
```

**状态说明：**

| 状态 | announce `status` | `bound_master_id` | 含义 |
|------|-------------------|-------------------|------|
| UNBOUND | `"unbound"` | `null` | 无绑定，任意主臂可连接 |
| BOUND_IDLE | `"bound_idle"` | 主臂ID | 已绑定，等待绑定主臂连接 |
| BOUND_CONNECTED | `"bound_connected"` | 主臂ID | 已绑定且正在接收数据 |

### 从臂状态转换表（完整幂等）

| 当前状态 | 收到事件 | 条件 | 新状态 | 动作 |
|---------|---------|------|--------|------|
| UNBOUND | connect (Query) | — | BOUND_CONNECTED | 原子写 binding 文件, 订阅 joint_state, 启动控制, 回复 ACK |
| UNBOUND | disconnect | — | UNBOUND (no-op) | 忽略, 回复 NACK (not connected) |
| UNBOUND | unbind | — | UNBOUND (no-op) | 忽略, 回复 NACK (not bound) |
| UNBOUND | joint_state 超时 | — | UNBOUND (no-op) | 忽略 |
| BOUND_IDLE | connect (Query) | master_id == bound_master_id | BOUND_CONNECTED | 订阅 joint_state, 启动控制, 回复 ACK |
| BOUND_IDLE | connect (Query) | master_id != bound_master_id | BOUND_IDLE (no-op) | 回复 NACK (not your follower) |
| BOUND_IDLE | disconnect | — | BOUND_IDLE (no-op) | 忽略, 回复 NACK (not connected) |
| BOUND_IDLE | unbind (Query) | master_id == bound_master_id | UNBOUND | 原子删 binding 文件, 回复 ACK; Master 收到 ACK → UPDATE `unbound_at` |
| BOUND_IDLE | unbind (Query) | master_id != bound_master_id | BOUND_IDLE (no-op) | 回复 NACK (not your follower) |
| BOUND_CONNECTED | connect (Query) | master_id == bound_master_id | BOUND_CONNECTED (no-op) | 回复 ACK (already connected) |
| BOUND_CONNECTED | connect (Query) | master_id != bound_master_id | BOUND_CONNECTED (no-op) | 回复 NACK (not your follower) |
| BOUND_CONNECTED | disconnect (Query) | master_id == bound_master_id | BOUND_IDLE | 停止控制, 取消订阅 joint_state, 回复 ACK |
| BOUND_CONNECTED | disconnect (Query) | master_id != bound_master_id | BOUND_CONNECTED (no-op) | 回复 NACK |
| BOUND_CONNECTED | unbind (Query) | master_id == bound_master_id | UNBOUND | 停止控制, 原子删 binding 文件, 回复 ACK; Master 收到 ACK → UPDATE `unbound_at` |
| BOUND_CONNECTED | unbind (Query) | master_id != bound_master_id | BOUND_CONNECTED (no-op) | 回复 NACK |
| BOUND_CONNECTED | joint_state 超时 (3s) | — | BOUND_IDLE | 停止控制, 保留绑定 |
| BOUND_CONNECTED | Zenoh session 断开 | — | BOUND_IDLE | 停止控制, 保留绑定, 等待 session 重连 |
| BOUND_IDLE | Zenoh session 断开 | — | BOUND_IDLE | 等待 session 重连, 心跳中断期间主臂侧标记 Offline |
| UNBOUND | Zenoh session 断开 | — | UNBOUND | 等待 session 重连, 主臂侧标记 Offline |
| BOUND_IDLE | **self_unbind** (本地) | — | UNBOUND | 删 binding 文件, 发布 announce 变更; 主臂侧 FollowerManager 检测到 announce 变更 → UPDATE `unbound_at` |
| BOUND_CONNECTED | **self_unbind** (本地) | — | UNBOUND | 停止控制, 删 binding 文件, 发布 announce 变更; 主臂侧同上 |
| **任一状态** | **announce 检测到 bound_master_id 从 self.id → null** | — | 标记 UNBOUND | 主臂 FollowerManager 自动 UPDATE `follower_bindings.unbound_at` |

### 主臂内部每个从臂的连接状态机

```
                ┌─────────────┐
                │ IDLE        │  (未在连接中)
                └──────┬──────┘
                       │ send connect (Queryable)
                       ▼
                ┌─────────────┐
                │ CONNECTING  │  (等待 Query 回复, 5s 超时)
                └──────┬──────┘
                  ╱    │    ╲
          ACK    /     │     \  timeout / NACK
                ▼      │      ▼
        ┌───────────┐  │  ┌──────────┐
        │ CONNECTED │  │  │ IDLE     │
        └─────┬─────┘  │  └──────────┘
              │         │
              │ send disconnect (Queryable)
              ▼
        ┌──────────┐
        │ IDLE     │
        └──────────┘
```

### Dashboard 展示状态 (主臂视角)

| 从臂状态 | 主臂是否为绑定方 | Dashboard 显示 | 可用操作 |
|---------|----------------|---------------|----------|
| UNBOUND | — | `Unbound` | [Bind & Connect] [Bind Only] |
| BOUND_IDLE | 是 | `Bound (You)` | [Connect] [Unbind] |
| BOUND_IDLE | 否 | `Bound (Other)` | — |
| BOUND_CONNECTED | 是 | `Connected` | [Disconnect] [Unbind] |
| BOUND_CONNECTED | 否 | `Connected (Other)` | — |
| 离线 (>3s 无 announce) | — | `Offline` | — |
| 启动初始 | — | `Discovering...` | — |

---

## Zenoh 通信协议

### 通信模式选择

| 场景 | 模式 | 理由 |
|------|------|------|
| `arm/announce` | **Pub/Sub** | 一对多广播，周期性心跳，无需即时回复 |
| `joint_state` | **Pub/Sub** | 高频单向数据流 |
| connect / disconnect / unbind | **Queryable** | 请求-响应语义，需要即时回复（ACK/NACK），消除心跳依赖 |

### Topic 一览

| 方向 | Topic | 模式 | Payload | 频率 |
|------|-------|------|---------|------|
| 双向 | `arm/announce` | Pub/Sub | `ArmAnnounce` JSON | 1 Hz + 状态变化即时重发 + 启动立即首发 |
| 主→从 | `follower/{id}/connect` | Queryable | Request: `{master_id, master_name}` Reply: `{accepted, reason}` | 事件 |
| 主→从 | `follower/{id}/disconnect` | Queryable | Request: `{master_id}` Reply: `{accepted, reason}` | 事件 |
| 主→从 | `follower/{id}/unbind` | Queryable | Request: `{master_id}` Reply: `{accepted, reason}` | 事件 |
| 主→从 | `joint_state/v2` | Pub/Sub | `JointStatePayload` bincode | 配置 Hz |
| 从→主 | `follower/{id}/telemetry` | Pub/Sub | `FollowerTelemetry` JSON | 10 Hz |
| 从→主 | `follower/{id}/camera` | Pub/Sub | JPEG bytes (单帧) | 配置 fps |

> 过渡期 bridge 同时发布旧 `joint_state` 和新 `joint_state/v2`，待所有消费者迁移后移除旧 topic。

### 消息体定义

**ArmAnnounce**（主臂/从臂广播）：

```json
{
    "protocol_version": 1,
    "service_type": "follower",
    "id": "follower-001",
    "name": "Left Follower Arm",
    "host": "<auto>",
    "status": "unbound",
    "bound_master_id": null,
    "error": null
}
```

| 字段 | 说明 |
|------|------|
| `protocol_version` | 协议版本号，当前为 `1`。双方在发现阶段校验兼容性 |
| `service_type` | `"master"` \| `"follower"` |
| `id` | 全局唯一 ID |
| `status` | master: `"idle"` \| `"connected"` ; follower: `"unbound"` \| `"bound_idle"` \| `"bound_connected"` |
| `bound_master_id` | (仅 follower) 绑定目标主臂 ID，`null` = 未绑定 |
| `error` | 非 null 时表示本地异常 (如舵机掉线、session 断连) |

**Queryable 请求/回复格式：**

```
Request                              Reply
─────────────────────────────────────────────────────
connect:                             { "accepted": true }
  { "master_id": "m1",             或 { "accepted": false,
    "master_name": "M1" }               "reason": "already_bound_to_m2" }

disconnect:                          { "accepted": true }
  { "master_id": "m1" }            或 { "accepted": false,
                                         "reason": "not_connected" }

unbind:                              { "accepted": true }
  { "master_id": "m1" }            或 { "accepted": false,
                                         "reason": "not_your_follower" }
```

**FollowerTelemetry**（从→主，连接后周期性上报）：

```json
{
    "follower_id": "follower-001",
    "timestamp_us": 1719234567123456,
    "joint_angles": [12.5, -45.0, 90.1, 0.0, 0.0, 50.0],
    "joint_names": ["shoulder_pan", "shoulder_lift", "elbow_flex",
                    "wrist_flex", "wrist_roll", "gripper"],
    "time_since_last_cmd_us": 1500,
    "status": "ok",
    "error": null,
    "camera_available": true,
    "camera_resolution": "640x480"
}
```

| 字段 | 说明 |
|------|------|
| `joint_angles` | 从臂关节位置回读值（若硬件支持 `sync_read`）或最近一次 `send_action` 的目标值 |
| `time_since_last_cmd_us` | 距离上次收到 `joint_state` 的时间间隔（用于检测数据流中断） |
| `camera_available` | 从臂是否有摄像头可用 |
| `status` | `"ok"` \| `"error"` |

> camera 帧通过独立 topic `follower/{id}/camera` 发送 JPEG 二进制帧，避免 JSON 编码开销。Dashboard 通过 WebSocket 接收渲染。
> 
> **性能说明**：Zenoh Pub/Sub 设计用于控制消息，大尺寸视频帧会产生分片开销。建议初始配置 `320x240 @ 5fps`（≈ 150KB/s），确认网络稳定后再逐步提高。未来高帧率需求建议走独立 HTTP MJPEG stream 或 WebRTC。

### 操作流程（Queryable 模式）

#### ① 首次连接 = 自动绑定 (UNBOUND → BOUND_CONNECTED)

```
Master                                    Follower (unbound)
  │                                          │
  │── follower/follower-001/connect ────────►│  Query: {master_id:"m1", ...}
  │   (Queryable, 等待回复)                   │
  │   │  检查: status==unbound ✓
  │                                          │  → 原子写 follower_binding.json
  │                                          │  → status = bound_connected
  │                                          │  → 订阅 joint_state/v2
  │                                          │  → 启动控制循环
  │◄──────────────────────────────────────── │  Reply: {accepted:true}
  │                                          │
  │  Master: Reply accepted=true             │  立即重发 announce
  │  → 本地 DB INSERT follower_bindings     │
  │  → 内部状态: CONNECTED                    │
```

> 连接延迟 = 一次 Zenoh Query 往返 (LAN 下 < 5ms)，不再依赖 1Hz 心跳。

#### ② 非绑定主臂尝试连接 → 即时 NACK

```
OtherMaster                                Follower (bound_master_id=m1)
  │                                          │
  │── follower/follower-001/connect ────────►│  Query: {master_id:"m2"}
  │◄──────────────────────────────────────── │  Reply: {accepted:false,
  │                                          │          reason:"not_your_follower"}
  │  Master: 立即得知被拒绝                    │
```

---

## 双向持久化

### 从臂端：`follower_binding.json`（原子写入）

```json
{
    "bound_master_id": "master-a1b2c3",
    "bound_master_name": "Master Arm 1",
    "bound_at": "2026-06-24T10:30:00Z"
}
```

写入流程（防损坏）：
```python
import json, os, tempfile

def atomic_write_binding(data: dict, path: str):
    fd, tmp = tempfile.mkstemp(dir=os.path.dirname(path))
    try:
        with os.fdopen(fd, 'w') as f:
            json.dump(data, f)
        os.replace(tmp, path)  # Unix 原子 rename
    except Exception:
        os.unlink(tmp)
        raise
```

删除同理：写空内容或直接 `os.remove()`（remove 在 Unix 上也是原子的目录操作）。

### 主臂端：SQLite `follower_bindings` 表

```sql
CREATE TABLE IF NOT EXISTS follower_bindings (
    follower_id   TEXT NOT NULL,
    master_id     TEXT NOT NULL,
    follower_name TEXT NOT NULL,
    bound_at      TEXT NOT NULL DEFAULT (datetime('now')),
    unbound_at    TEXT,
    PRIMARY KEY (follower_id, master_id)
);
```

- bind 时 `INSERT`，unbind 时 `UPDATE unbound_at = datetime('now')`（软删除，保留审计轨迹）
- FollowerManager 启动时 `SELECT WHERE unbound_at IS NULL AND master_id = self.id` 加载当前绑定
- **从臂主动解绑时**：FollowerManager 在 announce 回调中检测到 `bound_master_id` 从 `self.id` → `null` → 自动执行 `UPDATE unbound_at`
- `GET /api/followers` 合并 DB 绑定记录 + 实时 announce 状态（离线从臂也能显示绑定信息）

---

## 心跳超时

- 主臂和从臂各自每 **1 秒** 发一次 announce。**启动后立即首发**（不等 1Hz 周期），之后按 1Hz 心跳
- 主臂 **3 秒**未收到某从臂 announce → Dashboard 标记 `Offline`（但**不删除**，保留 60s 宽限期后清理）
- 从臂 **3 秒**未收到 `joint_state` → 自动切回 `BOUND_IDLE`（不解除绑定）
- 从臂 Zenoh session 断连 → 自动切回 `BOUND_IDLE`（不解除绑定），announce 设置 `error: "session_disconnected"`

---

## 主臂 ID 唯一性

- `master.id` 必须手动配置。FollowerManager 在 `arm/announce` 中监听 `service_type=master` 的消息
- 若发现 `id == self.id` 的其他 announce（同 ID 冲突），记录 `ERROR` 日志，Dashboard 顶部显示红色告警条 `"Master ID conflict detected"`
- 若用户未配置 `master.id`，主臂**自动生成** `"master-{hostname}-{short-uuid}"` 作为默认 ID，写入 `config.toml` 的 `[master]` 段（首次运行时）

---

## 数据格式

### JointStatePayload (bincode)

```rust
#[derive(Serialize, Deserialize)]
struct JointStatePayload {
    magic: u32,           // 0xD0B0_0001
    version: u16,         // 1
    flags: u16,           // 预留
    master_id_len: u8,    // master_id 实际字节长度
    master_id: [u8; 32],  // master 唯一 ID (UTF-8, 定长 32, 不足补 0)
    timestamp_us: u64,
    left_angles: [f32; 6],
    right_angles: [f32; 6],
}
// 97 bytes: 4 + 2 + 2 + 1 + 32 + 8 + 24 + 24
// bincode 默认配置: little-endian, fixed-size array 无长度前缀
```

### Python 反序列化

```python
import struct

magic, ver, flags, id_len, id_bytes, ts, *angles = \
    struct.unpack('<IHHB32sQ6f6f', payload)
assert magic == 0xD0B0_0001, f"Bad magic: {hex(magic)}"
assert ver == 1, f"Unsupported version: {ver}"
master_id = id_bytes[:id_len].decode('utf-8')
if master_id != self.bound_master_id:
    return  # 丢弃非绑定主臂的数据
left_angles = angles[:6]
right_angles = angles[6:]
```

### 后端兼容迁移策略

过渡期 bridge 同时发布两个 topic：

| 阶段 | 旧 topic | 新 topic | 消费者迁移 |
|------|---------|---------|-----------|
| **Phase 1** | `joint_state` (原始 DualArmState) | `joint_state/v2` (JointStatePayload) | inspector 和 follower 逐步迁移到 v2 |
| **Phase 2** | `joint_state` (停止) | `joint_state/v2` (JointStatePayload) | 所有消费者已迁移 |

---

## `joint_state` 发布策略

bridge 始终发布 `joint_state/v2`（无论是否有 follower 连接）。原因：
- inspector 工具需要独立工作（不依赖 follower）
- Zenoh Pub/Sub 本身就是按需投递（无 subscriber 时仅在 publisher 端产生序列化开销，不会占网络带宽 — Zenoh 的 multicast 机制会自动抑制无订阅者的流量）

> 未来优化：可选通过 `tokio::sync::watch` 让 bridge 感知 subscriber 数量，在零 subscriber 时跳过序列化。

---

## 安全声明

当前方案运行在**受信任局域网**内，未实现通信加密和身份认证（Zenoh 的 username/password 仅用于 router 连接认证，不用于操作级鉴权）。已知风险：
- **解绑伪造**：同一 Zenoh 网络内，知道 `master_id` 即可伪造 unbind 请求解绑从臂
- **数据窃听**：joint_state 和 announce 裸传，可被任何 Zenoh peer 订阅
- **拒绝服务**：可伪造 connect 请求导致绑定混乱

以上在受控实验室环境下可接受。生产部署时建议启用 Zenoh TLS + access control。

---

## 各端改动

### DoRobotTool (Rust) — 主臂端

**`config.toml` 新增：**

```toml
[master]
# id 首次运行自动生成, 也可手动指定
# id = "master-a1b2c3"
name = "Master Arm 1"
# zenoh_router_url 留空 = 多播自动发现
```

**新增模块 `src/followers/`：**

```
src/followers/
├── mod.rs              # FollowerManager
├── announce.rs         # 发布自身 announce (启动首发 + 1Hz) + 订阅所有 announce
│                       #   + 同 ID 冲突检测 + 超时检测 (3s → Offline, 60s → 清理)
│                       #   + 检测 bound_master_id 变更 (self.id→null → auto UPDATE unbound_at)
│                       #   + 检测 follower status 变更 → 更新本地 FollowerInfo
├── connection.rs       # Queryable 客户端: send_connect/disconnect/unbind + 等待 Reply
│                       #   + telemetry subscriber (独立 Zenoh subscriber, mpsc → WebSocket)
│                       #   + camera subscriber (独立 Zenoh subscriber, mpsc → WebSocket)
└── bindings.rs         # SQLite follower_bindings 表读写
```

**`FollowerManager` 结构：**

```rust
struct FollowerManager {
    master_id: String,
    master_name: String,
    db_pool: SqlitePool,
    // follower_id → FollowerInfo
    followers: Arc<RwLock<HashMap<String, FollowerInfo>>>,
    // 当前连接的目标
    connected_id: Arc<RwLock<Option<String>>>,
    // WebSocket 广播
    update_tx: tokio::sync::broadcast::Sender<Vec<FollowerVo>>,
    // 当前连接的 follower 遥测数据 (仅 connected 时有值)
    telemetry: Arc<RwLock<Option<FollowerTelemetry>>>,
}

struct FollowerInfo {
    id: String,
    name: String,
    host: String,
    status: FollowerStatus,       // Unbound | BoundIdle | BoundConnected | Offline
    bound_master_id: Option<String>,
    error: Option<String>,
    last_seen: Instant,
    // 是否来自本地 DB (离线但从 DB 得知之前绑定过)
    from_db: bool,
}
```

**新增 REST API `src/web/routes/followers.rs`：**

| Method | Path | 说明 | 特殊响应 |
|--------|------|------|----------|
| GET | `/api/followers` | 列出所有从臂及绑定/连接状态 | 启动中返回 status=discovering |
| POST | `/api/followers/{id}/connect` | 连接从臂 (未绑定时自动绑定) | 409 已有连接; 403 被从臂拒绝; 408 超时 |
| POST | `/api/followers/{id}/disconnect` | 断开连接 (保留绑定) | 404 未连接该从臂 |
| POST | `/api/followers/{id}/unbind` | 解除绑定 | 403 非绑定方; 404 未找到 |

**新增 WebSocket `src/web/ws/followers.rs`：**
- 路由 `/ws/followers`
- 订阅 `update_tx` 广播，实时推送从臂列表
- 第一条消息包含 `status: "discovering"` 标记
- **过渡时机**：启动 2 秒后或收到第一条 announce 时，自动切换为正常状态（取较早者）

**现有文件修改：**

| 文件 | 改动 |
|------|------|
| `config.toml` | 新增 `[master]`, id 支持自动生成 |
| `src/db/mod.rs` | init_db 中新增 `follower_bindings` 表 |
| `src/web/state.rs` | AppState 增加 `follower_manager` |
| `src/web/server.rs` | router 合并 followers_routes + ws_routes |
| `src/web/ws/followers.rs` | WebSocket 推送 follower 列表 + 遥测数据 (含 camera 帧转发) |
| `src/features/zenoh_bridge.rs` | 双 topic 发布: `joint_state`(旧) + `joint_state/v2`(新 JointStatePayload) |
| `src/cmd/daemon.rs` | `run_application` 中启动 FollowerManager (含 telemetry/camera 订阅) |
| `src/bin/inspector.rs` | 订阅 `joint_state/v2`，适配新格式 |

**Dashboard `assets/index.html` 新增 Followers Tab：**

```
┌────────────────────────────────────────────────────────────────┐
│  Followers                                                     │
│                                                                │
│  ┌──────────┬──────────────┬──────────┬────────────────────┐   │
│  │ Name     │ Status       │ Bound To │ Actions            │   │
│  ├──────────┼──────────────┼──────────┼────────────────────┤   │
│  │ Follower1│ ● Unbound    │ —        │ [Bind&Connect]     │   │
│  │          │              │          │ [Bind Only]        │   │
│  │ Follower2│ ● Bound(You) │ m-1      │ [Connect] [Unbind] │   │
│  │ Follower3│ ● Connected  │ m-1      │ [Disconn] [Unbind] │   │
│  │ Follower4│ ● Bound(Other│ m-2      │ —                  │   │
│  │ Follower5│ ● Offline    │ m-1 (DB) │ —                  │   │
│  └──────────┴──────────────┴──────────┴────────────────────┘   │
└────────────────────────────────────────────────────────────────┘
```

状态颜色：灰(Unbound) / 绿(BoundYou) / 蓝(Connected) / 橙(Offline) / 红(Error)

**Follower Detail 面板（点击已连接从臂行展开）：**

```
┌────────────────────────────────────────────────────────────────┐
│  Follower Detail: follower-001                                  │
│  ┌─────────────────────┬──────────────────────────────────────┐│
│  │ Camera              │ Joint Angles                         ││
│  │ ┌─────────────────┐ │ shoulder_pan:  12.50°  ████████░░    ││
│  │ │                 │ │ shoulder_lift: -45.00° ████████████   ││
│  │ │   [camera      │ │ elbow_flex:    90.10°  ████████████████│
│  │ │    feed]       │ │ wrist_flex:     0.00°  ░░░░░░░░░░░░   ││
│  │ │                 │ │ wrist_roll:     0.00°  ░░░░░░░░░░░░   ││
│  │ └─────────────────┘ │ gripper:       50.00°  ██████░░░░░░   ││
│  │                     │                                      ││
│  │                     │ Master → Follower: 12.50°            ││
│  │                     │ Follower Actual:   12.48°            ││
│  │                     │ Error:            0.02°              ││
│  ├─────────────────────┴──────────────────────────────────────┤│
│  │ Latency: 1.5ms   |   Status: OK   |   FPS: 50             ││
│  │ [Disconnect]  [Unbind]                                     ││
│  └────────────────────────────────────────────────────────────┘│
└────────────────────────────────────────────────────────────────┘
```

- **Camera**：订阅 `follower/{id}/camera` topic，渲染为 `<img>` 或 `<canvas>`
- **Joint Angles**：左右对比显示主臂指令值 vs 从臂实际值（从 telemetry 获取）
  - Todo: 主臂指令值来源 — zenoh_bridge 需通过 `Arc<RwLock<[f32;6]>>` 或 local subscriber 暴露最后发送的关节角给 FollowerManager
- **Latency / FPS**：从 telemetry 实时更新
- **展开/折叠**：点击 followers 列表行切换，默认折叠

**Camera 帧数据流链路：**

```
Camera HW ──(OpenCV)──► lerobot_follower.py
                            │ JPEG encode
                            │ Zenoh put("follower/{id}/camera")
                            ▼
                    Zenoh Pub/Sub
                            │
                            ▼
                   FollowerManager (Rust)
                    │ zenoh subscriber callback
                    │ mpsc::Sender<Vec<u8>>
                    ▼
                   WebSocket task
                    │ Binary frame
                    ▼
                   Browser Dashboard
                    │ URL.createObjectURL(blob)
                    │ → <img> src 替换
```

- Rust 侧：Zenoh subscriber 回调中将 JPEG bytes 通过 `tokio::sync::mpsc` 发给 WebSocket task，**零拷贝**转发（Zenoh payload bytes → WebSocket Binary frame）
- 前端：WebSocket `onmessage` 收到 `Blob` → `URL.createObjectURL(blob)` → 更新 `<img>` 的 `src`
- 双缓冲：维护两个 `<img>` 标签（一个显示、一个预加载），切换时避免闪烁

**Telemetry 数据流链路：**

```
lerobot_follower.py                FollowerManager (Rust)             Browser
     │ Zenoh put(JSON)                  │                                │
     │── follower/{id}/telemetry ──────►│ zenoh subscriber callback      │
     │                                  │ → update telemetry RwLock      │
     │                                  │ → build FollowerVo (含 angles) │
     │                                  │ → update_tx.send(...)          │
     │                                  │                                │── WebSocket JSON
     │                                  │                                │ → 渲染 Detail 面板
```

- Rust 侧 Zenoh subscriber 在收到 telemetry JSON 后：
  1. `serde_json::from_str` 反序列化
  2. `*self.telemetry.write() = Some(parsed)`
  3. 构建 FollowerVo 时附带 `joint_angles` 和 `time_since_last_cmd_us`
  4. `self.update_tx.send(follower_list)` 触发 WebSocket 广播
- 前端 WebSocket `onmessage` 收到 JSON → 更新 Detail 面板的关节值和延迟

---

### lerobot_follower.py (Python) — 从臂端 NEW

**启动流程：**

```
1. 加载 follower_config.toml
2. 检查 follower_binding.json:
   - 存在且 JSON 合法 → status = BOUND_IDLE, bound_master_id = 文件中的值
   - 不存在 → status = UNBOUND
   - 存在但 JSON 损坏 → 记录错误, 备份损坏文件, status = UNBOUND
3. 初始化 LeRobot SOFollower → robot.connect()
4. 连接 Zenoh:
   - declare_publisher("arm/announce")
   - declare_publisher("follower/{self.id}/telemetry")     ← 遥测上报
   - declare_publisher("follower/{self.id}/camera")        ← 摄像头 (可选)
   - declare_queryable("follower/{self.id}/connect")
   - declare_queryable("follower/{self.id}/disconnect")
   - declare_queryable("follower/{self.id}/unbind")
   - 注册 session disconnect 回调 → 设置 error + 停止控制
5. 发布初始 announce (protocol_version=1) → 启动 1Hz 心跳
6. (可选) 检测摄像头 → 若可用, 启动 camera 帧发布定时器
```

**状态机实现（基于 Queryable 回调 + asyncio）：**

```python
class FollowerState:
    UNBOUND = "unbound"
    BOUND_IDLE = "bound_idle"
    BOUND_CONNECTED = "bound_connected"

class Follower:
    def __init__(self, config):
        self.status = FollowerState.UNBOUND
        self.bound_master_id = None
        self._pending_unbind = False
        self._joint_task = None
        self._telemetry_task = None
        self._camera_task = None
        self.last_joint_state_at = None
        self.last_received_angles = None
        self._current_error = None

    async def start(self):
        """在 event loop 中调用，启动后台轮询 task"""
        self._unbind_check_task = asyncio.create_task(self._check_pending_unbind())
    
    async def handle_connect(self, query):
        master_id = json.loads(query.payload)["master_id"]
        if self.status == FollowerState.UNBOUND:
            # 绑定 + 连接
            self.bound_master_id = master_id
            atomic_write_binding({"bound_master_id": master_id, ...})
            self.status = FollowerState.BOUND_CONNECTED
            await self._start_control()
            query.reply(json.dumps({"accepted": True}))
        elif self.status == FollowerState.BOUND_IDLE:
            if master_id == self.bound_master_id:
                self.status = FollowerState.BOUND_CONNECTED
                await self._start_control()
                query.reply(json.dumps({"accepted": True}))
            else:
                query.reply(json.dumps({"accepted": False, "reason": "not_your_follower"}))
        else:  # BOUND_CONNECTED
            if master_id == self.bound_master_id:
                query.reply(json.dumps({"accepted": True}))  # already connected
            else:
                query.reply(json.dumps({"accepted": False, "reason": "not_your_follower"}))
        await self._publish_announce()
    
    async def handle_disconnect(self, query):
        master_id = json.loads(query.payload)["master_id"]
        if self.status == FollowerState.BOUND_CONNECTED and master_id == self.bound_master_id:
            await self._stop_control()
            self.status = FollowerState.BOUND_IDLE
            query.reply(json.dumps({"accepted": True}))
        else:
            query.reply(json.dumps({"accepted": False, "reason": "not_connected"}))
        await self._publish_announce()
    
    async def handle_unbind(self, query):
        master_id = json.loads(query.payload)["master_id"]
        if master_id == self.bound_master_id:
            await self._stop_control()
            if os.path.exists(BINDING_FILE):
                os.remove(BINDING_FILE)
            self.status = FollowerState.UNBOUND
            self.bound_master_id = None
            query.reply(json.dumps({"accepted": True}))
        else:
            query.reply(json.dumps({"accepted": False, "reason": "not_your_follower"}))
        await self._publish_announce()

    async def _publish_announce(self):
        """构建 ArmAnnounce 并发布到 arm/announce"""
        msg = {
            "protocol_version": 1,
            "service_type": "follower",
            "id": self.id,
            "name": self.config.name,
            "host": "<auto>",
            "status": self.status,
            "bound_master_id": self.bound_master_id,
            "error": self._current_error,
        }
        self.announce_pub.put(json.dumps(msg))

    def self_unbind(self):
        """从臂主动解绑 — 通过设置标志位由 event loop 检测执行。
        避免在同步上下文 (signal handler) 中直接操作 asyncio。
        """
        self._pending_unbind = True

    async def _check_pending_unbind(self):
        """event loop 中周期性检查解绑标志 (每 500ms)"""
        while True:
            if self._pending_unbind:
                self._pending_unbind = False
                if self.status in (FollowerState.BOUND_IDLE, FollowerState.BOUND_CONNECTED):
                    await self._stop_control()
                    if os.path.exists(BINDING_FILE):
                        os.remove(BINDING_FILE)
                    self.status = FollowerState.UNBOUND
                    self.bound_master_id = None
                    await self._publish_announce()
            await asyncio.sleep(0.5)

    async def _joint_loop(self):
        """接收主臂指令 + 执行 (独立 task)"""
        while self.status == FollowerState.BOUND_CONNECTED:
            try:
                sample = await asyncio.wait_for(
                    self.joint_sub.recv_async(),
                    timeout=3.0
                )
            except asyncio.TimeoutError:
                log.warning("joint_state timeout, stopping control")
                await self._stop_control()
                self.status = FollowerState.BOUND_IDLE
                await self._publish_announce()
                return

            if sample is None:
                continue
            self.last_joint_state_at = time.time()

            # 解析 + 校验 + send_action
            self.last_received_angles = self._parse_and_execute(sample)

    def _parse_and_execute(self, sample) -> list[float]:
        """解析 JointStatePayload → 映射关节 → robot.send_action()
        返回: 发送的目标角度列表 (len=6)
        异常: send_action 失败 → log warning, 返回 last_received_angles
        """
        payload = sample.payload.to_bytes()
        magic, ver, _, id_len, id_bytes, ts, *angles = \
            struct.unpack('<IHHB32sQ6f6f', payload)
        assert magic == 0xD0B0_0001, f"Bad magic: {hex(magic)}"
        assert ver == 1

        master_id = id_bytes[:id_len].decode('utf-8')
        if master_id != self.bound_master_id:
            return self.last_received_angles or [0.0]*6  # 非绑定主臂数据

        target = angles[:6] if self.config.follow_arm == "left" else angles[6:]
        action = {}
        for i, name in enumerate(self.config.joint_names):
            deg = target[i]
            norm = self._deg_to_normalized(deg, self.config.joint_limits[name])
            action[f"{name}.pos"] = norm
        try:
            self.robot.send_action(action)
        except Exception as e:
            log.warning(f"send_action failed: {e}")
        return list(target)

    async def _telemetry_loop(self):
        """遥测上报 (10 Hz 独立 task, 超时由 _joint_loop 统一处理)"""
        interval = 1.0 / 10  # 10 Hz
        while self.status == FollowerState.BOUND_CONNECTED:
            await asyncio.sleep(interval)

            if self.status != FollowerState.BOUND_CONNECTED:
                return

            now = time.time()
            dt = now - self.last_joint_state_at if self.last_joint_state_at else 0

            telemetry = {
                "follower_id": self.id,
                "timestamp_us": int(now * 1e6),
                "joint_angles": self._read_actual_angles(),
                "joint_names": self.config.joint_names,
                "time_since_last_cmd_us": int(dt * 1e6),
                "status": "ok",
                "error": None,
                "camera_available": self.camera is not None,
                "camera_resolution": self.camera_resolution,
            }
            self.telemetry_pub.put(json.dumps(telemetry))

    async def _start_control(self):
        # 保证旧 task 已清理 (重入安全)
        await self._stop_control()
        self.last_joint_state_at = None
        self._joint_task = asyncio.create_task(self._joint_loop())
        self._telemetry_task = asyncio.create_task(self._telemetry_loop())
        if self.camera:
            self._camera_task = asyncio.create_task(self._camera_loop())

    async def _stop_control(self):
        """停止所有控制 task, 等待清理完成。
        排除当前 task, 避免 cancel 自身导致死锁。
        """
        current = asyncio.current_task()
        tasks = [t for t in [self._joint_task, self._telemetry_task]
                 if t and t is not current and not t.done()]
        if hasattr(self, '_camera_task') and self._camera_task:
            if self._camera_task is not current and not self._camera_task.done():
                tasks.append(self._camera_task)
        for t in tasks:
            t.cancel()
        if tasks:
            await asyncio.gather(*tasks, return_exceptions=True)

    def _read_actual_angles(self) -> list[float]:
        """回读从臂当前实际角度。
        优先通过 bus.sync_read() 获取真实位置（增加 ~5ms 延迟），
        若硬件不支持回读则返回最后一次 send_action 的目标值。
        """
        try:
            return self.robot.bus.sync_read_positions(self.config.ids)
        except Exception:
            return self.last_received_angles or [0.0] * 6

    # --- 摄像头帧发布 (独立定时器, 配置 fps) ---
    async def _camera_loop(self):
        while self.status == FollowerState.BOUND_CONNECTED and self.camera:
            frame = self.camera.read_jpeg()
            self.camera_pub.put(frame)
            await asyncio.sleep(1 / self.config.camera_fps)
```

**从臂端 CLI：**

```bash
# 启动
python lerobot_follower.py

# 启动时清除绑定 (删 binding 文件后以 UNBOUND 运行, 不退出)
python lerobot_follower.py --unbind

# 强制重置 (删 binding 文件后退出, 由 systemd/docker 自动重启)
python lerobot_follower.py --reset
```

| 命令 | 行为 | 进程 |
|------|------|------|
| `--unbind` | 启动时删除 `follower_binding.json`，以 UNBOUND 运行 | 保持运行 |
| `--reset` | 启动时删除 `follower_binding.json`，退出 (exit 0) | 退出 |

**新文件：** `follower_config.toml`

```toml
[follower]
id = "follower-001"
name = "Left Follower Arm"

[servo]
port = "/dev/ttyUSB0"
calibration_path = "./calibration/so100.json"

[zenoh]
# 留空 = 多播自动发现 (默认，推荐)
# 跨子网时指定: router_url = "tcp/192.168.1.100:7447"
# router_url = ""
username = "admin"
password = "supersecretpassword"

[joint_mapping]
0 = "shoulder_pan"
1 = "shoulder_lift"
2 = "elbow_flex"
3 = "wrist_flex"
4 = "wrist_roll"
5 = "gripper"

[joint_limits]
shoulder_pan    = [0.0, 360.0]
shoulder_lift   = [0.0, 360.0]
elbow_flex      = [0.0, 360.0]
wrist_flex      = [0.0, 360.0]
wrist_roll      = [0.0, 360.0]
gripper         = [0.0, 360.0]

[control]
follow_arm = "left"
max_fps = 50

# 可选: 摄像头配置
# [camera]
# enabled = true
# device = 0            # /dev/video0
# fps = 15
# resolution = [640, 480]
```

**新文件：** `requirements_follower.txt`

```
zenoh>=1.0.0
lerobot
numpy
toml
# 可选: 摄像头支持
# opencv-python-headless>=4.8.0
```

---

## Zenoh Session 总结

| Session | 生命周期 | 模式 | Topic |
|---------|---------|------|-------|
| FollowerManager (master) | 持久 | Pub + Sub + Queryable 客户端 | `arm/announce`, `follower/{id}/connect\|disconnect\|unbind`, `follower/{id}/telemetry` (订阅), `follower/{id}/camera` (订阅) |
| zenoh_bridge (master) | 瞬态 (USB 在线→离线) | Pub | `joint_state`, `joint_state/v2` |
| lerobot_follower (follower) | 持久 | Pub + Queryable 服务端 + Sub | `arm/announce`, `follower/{self.id}/connect\|disconnect\|unbind`, `follower/{self.id}/telemetry` (发布), `follower/{self.id}/camera` (发布), `joint_state/v2` (订阅) |

---

## 部署步骤

```bash
# === 主臂主机 ===
cd DorobotTool
# 编辑 config.toml, 设置 [master] name (id 可留空自动生成)
# zenoh_router_url 留空 = 多播自动发现
cargo build --release
./target/release/dorobot start -d

# === 从臂主机 ===
cd DorobotTool
# 编辑 follower_config.toml, 设置 [follower] id + name
# router_url 留空 = 多播自动发现
# 可选: 启用 [camera] 段配置摄像头
pip install -r requirements_follower.txt
python lerobot_follower.py

# 启动时清除绑定 (以 UNBOUND 运行, 不退出)
python lerobot_follower.py --unbind

# 重置后退出 (配合 systemd Restart=always 自动重启)
python lerobot_follower.py --reset
```

---

## 实现顺序

1. **Payload 兼容过渡** — JointStatePayload 结构定义, bridge 双 topic 发布
2. **`src/db/` 扩展** — `follower_bindings` 表
3. **`src/followers/` 模块** — announce (首发+1Hz+冲突检测) + Queryable 客户端 + 绑定 DB 读写 + telemetry 订阅
4. **REST API + WebSocket** — 从臂 CRUD + `discovering` 初始状态 + telemetry 推送
5. **Dashboard UI** — Followers Tab + Follower Detail 面板 (关节对比 + camera)
6. **`lerobot_follower.py`** — Queryable 服务端 + 原子写 + session 断连处理 + telemetry 发布 + camera 发布 + `--unbind`
7. **inspector 迁移** — 订阅 `joint_state/v2`
8. **联调测试** — 绑定 / 断开 / 重连 / 双向解绑 / 跨主臂拒绝 / 离线恢复 / telemetry 显示
