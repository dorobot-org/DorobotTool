use crate::features::payload::JointStatePayload;
use anyhow::{Context, Result};
use feetech_servo_sdk::{FeetechBus, MotorBus};
use log::{error, info, warn};
use serde::{Deserialize, Serialize};
use std::{fs, time::Duration};
use zenoh::config::Config as ZenohConfig;

/// 极简 6 DOF 结构体映射，设计以求 bincode 的最大效能
#[derive(Debug, Serialize, Deserialize)]
pub struct DualArmState {
    pub timestamp: u64,
    pub left_angles: [f32; 6],
    pub right_angles: [f32; 6],
}

/// 飞特舵机物理配置
#[derive(Deserialize, Clone)]
pub struct ServoConfig {
    pub left_arm_device: String,
    pub right_arm_device: String,
    pub baud_rate: u32,
    pub ids_left: Vec<u8>,
    pub timeout_ms: u64,
}

/// TOML 反序列化结构
#[derive(Deserialize)]
pub struct AppConfig {
    pub zenoh_router_url: Option<String>,
    pub username: Option<String>,
    pub password: Option<String>,
    pub publish_hz: u64,
    pub topic_name: String,

    // 内置的可选硬件配置支持
    pub servo: Option<ServoConfig>,
}

impl AppConfig {
    pub fn load(path: &str) -> Result<Self> {
        let content =
            fs::read_to_string(path).with_context(|| format!("读取配置文件失败: {}", path))?;
        let config: AppConfig = toml::from_str(&content).context("解析 TOML 语法失败")?;
        Ok(config)
    }
}

/// 基于 feetech-servo-sdk 的物理舵机硬件驱动器
pub struct ServoHardware {
    pub config: ServoConfig,
    pub bus: FeetechBus,
}

impl ServoHardware {
    pub async fn new(config: ServoConfig, port_path: String) -> Result<Self, anyhow::Error> {
        let bus = FeetechBus::new(&port_path, config.baud_rate)
            .map_err(|e| anyhow::anyhow!("打开舵机物理层失败: {:?}", e))?;

        // 批量上电
        // bus.enable_torque(config.ids_left.as_slice())
        //     .await
        //     .map_err(|e| anyhow::anyhow!("舵机批量上电失败: {:?}", e))?;

        Ok(Self { config, bus })
    }

    /// 执行组同步读物理角度查询并返回当前左臂的角度缓冲
    pub async fn read_left_arm(
        &mut self,
        lkp_cache: &mut [f32; 6],
    ) -> Result<[f32; 6], anyhow::Error> {
        // --- 批量读取 ---
        // 返回 Vec<f32>，顺序严格对应传入的 ids
        let positions: Vec<f32> = self
            .bus
            .sync_read_positions(self.config.ids_left.as_slice())
            .await
            .map_err(|e| anyhow::anyhow!("批量读取舵机超时或报错: {:?}", e))?;

        let mut angles = [0.0; 6];
        for (i, &pos) in positions.iter().enumerate() {
            if i >= 6 {
                break;
            }
            angles[i] = pos;
        }

        // 若成功，更新上一帧健康缓存
        *lkp_cache = angles;
        Ok(angles)
    }
}

fn resolve_serial_port(vid: u16, pid: u16, target_serial: &str) -> Option<String> {
    if let Ok(ports) = serialport::available_ports() {
        for p in ports {
            if let serialport::SerialPortType::UsbPort(info) = p.port_type {
                if info.vid == vid && info.pid == pid {
                    let p_serial = info.serial_number.unwrap_or_default();
                    if target_serial.is_empty() || p_serial == target_serial {
                        return Some(p.port_name);
                    }
                }
            }
        }
    }
    None
}

/// 启动 Zenoh 发布节点，内置 Idle <-> Active 状态机自动管控生命周期
pub async fn run_zenoh_bridge(
    usb_handle: crate::features::UsbMonitorHandle,
    db_pool: sqlx::SqlitePool,
    mut shutdown_rx: tokio::sync::mpsc::Receiver<()>,
) -> Result<()> {
    info!("Zenoh Bridge Task initialized. entering Idle state...");

    let app_config = match AppConfig::load("config.toml") {
        Ok(c) => c,
        Err(e) => {
            warn!("Failed to load 'config.toml' for Zenoh Bridge: {}", e);
            return Err(e);
        }
    };

    let mut idle_interval = tokio::time::interval(Duration::from_secs(1));

    loop {
        // --- Idle Phase ---
        let mut left_port = None;
        let mut right_port = None;

        tokio::select! {
            _ = idle_interval.tick() => {
                if let Some(servo_cfg) = &app_config.servo {
                    let mappings = crate::web::routes::usb::load_device_mappings(&db_pool).await;
                    let devices = usb_handle.get_devices();

                    for dev in devices {
                        let serial_str = dev.serial.clone().unwrap_or_default();
                        let key = format!("{:04x}:{:04x}:{}", dev.vid, dev.pid, serial_str);
                        if let Some(mapped) = mappings.get(&key) {
                            if mapped.device_name == servo_cfg.left_arm_device {
                                left_port = resolve_serial_port(dev.vid, dev.pid, &serial_str)
                                    .or(Some(dev.port_path.clone()));
                            }
                            if mapped.device_name == servo_cfg.right_arm_device {
                                right_port = resolve_serial_port(dev.vid, dev.pid, &serial_str)
                                    .or(Some(dev.port_path.clone()));
                            }
                        }
                    }

                    if left_port.is_some() || right_port.is_some() {
                        info!("Detected target USB arms. Transitioning from Idle -> Active.");
                    }
                }
            }
            _ = shutdown_rx.recv() => {
                info!("Zenoh Bridge: Received shutdown signal in Idle mode.");
                return Ok(());
            }
        }

        if left_port.is_none() && right_port.is_none() {
            continue; // Keep idling
        }

        // --- Active Phase ---
        let shutdown = run_active_phase(
            &app_config,
            left_port,
            right_port,
            &usb_handle,
            &db_pool,
            &mut shutdown_rx,
        )
        .await;

        if shutdown {
            return Ok(());
        } else {
            info!("Zenoh Bridge: Hardware missing. Transitioning from Active -> Idle.");
        }
    }
}

async fn run_active_phase(
    app_config: &AppConfig,
    left_port: Option<String>,
    right_port: Option<String>,
    usb_handle: &crate::features::UsbMonitorHandle,
    db_pool: &sqlx::SqlitePool,
    shutdown_rx: &mut tokio::sync::mpsc::Receiver<()>,
) -> bool {
    let mut z_config = ZenohConfig::default();

    if let Some(router_url) = &app_config.zenoh_router_url {
        if !router_url.is_empty() {
            let _ = z_config.insert_json5("connect/endpoints", &format!("[\"{}\"]", router_url));
            info!("指定的路由探测 Endpoint: {}", router_url);
        }
    }

    if let (Some(u), Some(p)) = (&app_config.username, &app_config.password) {
        let _ = z_config.insert_json5("connect/auth/user/username", &format!("\"{}\"", u));
        let _ = z_config.insert_json5("connect/auth/user/password", &format!("\"{}\"", p));
        info!("Zenoh 身份验证参数注入完成");
    }

    info!("Active Phase: 正在连接到 Zenoh 网络...");
    let session = match zenoh::open(z_config).await {
        Ok(s) => s,
        Err(e) => {
            error!("Active Phase: 打开 Zenoh 会话失败: {:?}", e);
            return false;
        }
    };

    let publisher = match session.declare_publisher(&app_config.topic_name).await {
        Ok(p) => p,
        Err(e) => {
            error!("Active Phase: 声明发布者失败: {:?}", e);
            return false;
        }
    };

    // 过渡期: 同时声明新版 v2 发布者, 发布 JointStatePayload
    let topic_v2 = format!("{}/v2", app_config.topic_name);
    let publisher_v2 = match session.declare_publisher(topic_v2.clone()).await {
        Ok(p) => p,
        Err(e) => {
            error!("Active Phase: 声明 v2 发布者失败: {:?}", e);
            return false;
        }
    };

    // TODO: master 配置尚未就绪, 暂用硬编码 master_id
    let master_id = "master-test";

    info!("Zenoh 注册完成，进入物理臂高频推流循环...");

    let default_hz = 50;
    let hz = if app_config.publish_hz > 0 {
        app_config.publish_hz
    } else {
        default_hz
    };
    let period = Duration::from_secs_f64(1.0 / hz as f64);
    let mut interval = tokio::time::interval(period);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    let mut left_hw = None;
    let mut right_hw = None;

    if let Some(s_cfg) = &app_config.servo {
        if let Some(port) = left_port {
            info!("Initialize Left Arm Hardware at {}", port);
            match ServoHardware::new(s_cfg.clone(), port).await {
                Ok(hw) => left_hw = Some(hw),
                Err(e) => warn!("Left Arm Hardware error: {:?}", e),
            }
        }
        if let Some(port) = right_port {
            info!("Initialize Right Arm Hardware at {}", port);
            match ServoHardware::new(s_cfg.clone(), port).await {
                Ok(hw) => right_hw = Some(hw),
                Err(e) => warn!("Right Arm Hardware error: {:?}", e),
            }
        }
    }

    let mut buffer = [0u8; 128];
    let mut lkp_cache_left = [0.0f32; 6];
    let mut lkp_cache_right = [0.0f32; 6];

    let mut connect_check_counter = 0;
    let mut return_shutdown = false;
    let mut count = 0u64;

    loop {
        tokio::select! {
             _ = interval.tick() => {
                let left_angles = match &mut left_hw {
                    Some(hw) => {
                        match hw.read_left_arm(&mut lkp_cache_left).await {
                            Ok(vals) => vals,
                            Err(e) => {
                                warn!("Left physically lagging: {:?}", e);
                                lkp_cache_left
                            }
                        }
                    }
                    None => [0.0; 6]
                };

                let right_angles = match &mut right_hw {
                    Some(hw) => {
                        match hw.read_left_arm(&mut lkp_cache_right).await {
                            Ok(vals) => vals,
                            Err(e) => {
                                warn!("Right physically lagging: {:?}", e);
                                lkp_cache_right
                            }
                        }
                    }
                    None => [0.0; 6]
                };

                let state = DualArmState {
                    timestamp: chrono::Utc::now().timestamp_micros() as u64,
                    left_angles,
                    right_angles,
                };

                if bincode::serialize_into(&mut buffer[..], &state).is_ok() {
                    let size = bincode::serialized_size(&state).unwrap_or(0) as usize;
                    let _ = publisher.put(&buffer[..size]).await;
                }

                // 新版 v2: 发布 JointStatePayload (含 master_id, 向后兼容)
                let payload_v2 = JointStatePayload::new(master_id, left_angles, right_angles);
                match payload_v2.to_bytes() {
                    Ok(bytes) => {
                        let _ = publisher_v2.put(bytes).await;
                    }
                    Err(e) => warn!("JointStatePayload 序列化失败: {:?}", e),
                }

                count += 1;
                if count.is_multiple_of(hz * 10) {
                    info!("Zenoh Bridge: 运行正常，已推流 {} 帧", count);
                }

                connect_check_counter += 1;
                if connect_check_counter >= hz {
                    connect_check_counter = 0;

                    if let Some(servo_cfg) = &app_config.servo {
                        let mappings = crate::web::routes::usb::load_device_mappings(db_pool).await;
                        let devices = usb_handle.get_devices();
                        let mut keep_alive = false;
                        for dev in devices {
                            let serial_str = dev.serial.clone().unwrap_or_default();
                            let key = format!("{:04x}:{:04x}:{}", dev.vid, dev.pid, serial_str);
                            if let Some(mapped) = mappings.get(&key) {
                                if mapped.device_name == servo_cfg.left_arm_device || mapped.device_name == servo_cfg.right_arm_device {
                                    keep_alive = true;
                                    break;
                                }
                            }
                        }

                        if !keep_alive {
                            warn!("检测到所有目标设备已移除，停止数据发送");
                            break;
                        }
                    } else {
                        break;
                    }
                }
             }
             _ = shutdown_rx.recv() => {
                 info!("Active Phase: 收到全局中断信号，正在退出主循环.");
                 return_shutdown = true;
                 break;
             }
        }
    }

    info!("Active Phase: 拆除 Zenoh Publisher 并安全断开 Session...");
    drop(publisher);
    drop(publisher_v2);
    let _ = session.close().await;

    return_shutdown
}
