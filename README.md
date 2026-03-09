# DoRobotTool

DoRobotTool 是一个带命令行控制的守护进程（Daemon）应用程序，主要用于管理和监控双臂机器人的底层状态。它集成了 USB 热插拔监控、内置 Web 服务器、SQLite 数据库以及基于 Zenoh 的高频节点通信桥接功能，旨在为机械臂提供一个健壮、易于配置且支持后台运行的本地服务。

此外，项目附带了一个 `inspector` 交互工具，用于在终端实时查看双臂关节物理反馈和通信延迟。

## 🌟 主要特性

- **守护进程管理**：支持前台运行和安全的 UNIX 守护进程（后台）模式，可通过命令启动、停止和重启。
- **USB 设备监控**：自动检测热插拔的 USB 设备，并能够通过 VID/PID 和序列号自动绑定左右机械臂对应的串口。
- **飞特舵机集成**：内置基于 `feetech-servo-sdk` 的硬件驱动，支持组同步读取双臂 (6 DOF x 2) 的角度状态。
- **Zenoh 通信桥**：以极低的延迟将双手的物理角度高频（默认 50Hz，可配）发布到 Zenoh 网络中。
- **内置 Web 仪表盘**：默认提供用于配置 USB 映射规则的 HTTP API 或控制台（基于 Axum）。
- **轻量级存储**：所有配置和映射规则均持久化到本地 SQLite 数据库中。

---

## 🛠️ 系统拓扑与架构

1. **DoRobot Daemon**: 核心服务程序，包含 `Web Server`、`USB Monitor` 和 `Zenoh Bridge` 三大异步任务。
2. **Inspector**: 预置的 Zenoh 订阅客户端，用来在终端界面原位刷新显示双臂各 6 个关节的即时角度。

---

## 📦 安装与构建

### 环境要求

- 操作系统：Unix/Linux、macOS（守护进程特性仅支持 Unix 系统，Windows 仅支持前台运行）。
- [Rust 工具链](https://rustup.rs/) (edition 2021)
- SQLite3 库（系统通常自带）

### 编译项目

在项目根目录下执行 Cargo 构建命令：

```bash
# 构建核心守护进程服务与观察器
cargo build --release
```

编译完成后，相关可执行文件会生成在 `target/release/` 目录下（`dorobot` 和 `inspector`）。

---

## ⚙️ 配置文件 (`config.toml`)

项目依赖当前目录下的 `config.toml` 文件来配置网络与硬件。以下是配置模板及说明：

```toml
# [可选] 局域网内 Zenoh Router/Peer 的对等接入地址。留空则启用多播自动发现服务。
zenoh_router_url = "tcp/192.168.1.100:7447"

# [可选] Zenoh 网络的身份验证
username = "admin"
password = "supersecretpassword"

# 高频发布周期 (Hz)
publish_hz = 50

# 数据发布目标 Topic
topic_name = "dora/v1/std/iot/dual_arms/joint_state"

# 飞特舵机硬件配置
[servo]
left_arm_device = "main_arm"
right_arm_device = "follow_arm"
baud_rate = 1000000
ids_left = [1, 2, 3, 4, 5, 6] # 可根据需要扩展以包含右臂
timeout_ms = 10
```

---

## 🚀 使用指南 (CLI)

`dorobot` 提供了类似于系统服务的命令控制台。你可以运行 `./target/release/dorobot --help` 查看完整提示。

### 全局参数

- `--db <DB_PATH>`：指定使用的 SQLite 数据库文件路径（默认：`dorobot.db`）。

### 1. 启动服务 (`start`)

**前台运行（阻塞终端，按 Ctrl+C 退出）：**
```bash
./target/release/dorobot start
```

**后台守护进程模式（仅限 Unix/macOS）：**
使用 `-d` 或 `--daemon` 参数让程序在后台静默运行，非常适合作为系统服务部署。
```bash
./target/release/dorobot start -d
```

**禁用 Web 服务：**
如果不需要提供 HTTP 接口，可加上 `--no-web` 参数。
```bash
./target/release/dorobot start -d --no-web
```

### 2. 停止服务 (`stop`)

安全的停止后台运行中的守护进程。它会读取运行状态并发送 SIGTERM 终止信号：
```bash
./target/release/dorobot stop
```

### 3. 重启服务 (`restart`)

先停止再作为后台守护进程启动：
```bash
./target/release/dorobot restart
```

---

## 🎯 使用 Inspector 观察器

`inspector` 是一个独立的二进制监控端，读取相同的 `config.toml` 配置并自动连接到 Zenoh 网络。

运行以下命令，即可在终端以界面刷新的形式，看到双臂的实时关节角度及网络延迟信息：

```bash
./target/release/inspector
```

**界面输出示例：**
```text
=== DoRobot Zenoh Joint Inspector ===
[RECEIVE] Time: 1712345678.123s | Latency: 1.50ms
------------------------------------------
L-Arm: [  0.00,  12.50, -45.00,  90.12,   0.00,   0.00]
R-Arm: [  0.00,  12.50,  45.00, -90.12,   0.00,   0.00]
==========================================
```

## 📖 原理解析与故障排查

1. **通信逻辑**：`dorobot` 主程序会自动挂载 SQLite 提供 Web 配置 API（如无 `--no-web`），并同时不断轮询 USB 设备（通过 `UsbMonitor`）。当在数据库中发现配置的 `left_arm_device` / `right_arm_device` 串口上线时，Zenoh 桥接器会从 `Idle` 状态转入 `Active` 状态，开启高频推流。
2. **后台日志**：若 `dorobot` 以守护进程运行，标准输出及错误流会自动重定向到 `/tmp/dorobot.out` 和 `/tmp/dorobot.err`。可以通过 `tail -f /tmp/dorobot.err` 查看后台报错。
3. **PID 文件**：守护进程会在当前工作目录产生 `dorobot.pid` 文件以防止重复启动。若遭遇意外断电该文件有残留，再次运行 `start` 时程序将自动清理它。
