//! USB 设备监控实现

use anyhow::Result;
use crossbeam_channel::{unbounded, Receiver, Sender};
use log::{error, info};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Arc, RwLock};
use std::thread;
use usb_resolver::{get_monitor, DeviceEvent, RawDeviceInfo};

/// USB 设备信息
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UsbDeviceInfo {
    pub vid: u16,
    pub pid: u16,
    pub serial: Option<String>,
    pub port_path: String,
    pub system_path: String,
    pub system_path_alt: Option<String>,
    pub connected: bool,
    pub device_name: Option<String>,
}

impl From<RawDeviceInfo> for UsbDeviceInfo {
    fn from(raw: RawDeviceInfo) -> Self {
        Self {
            vid: raw.vid,
            pid: raw.pid,
            serial: raw.serial,
            port_path: raw.port_path,
            system_path: raw.system_path,
            system_path_alt: raw.system_path_alt,
            connected: true,
            device_name: None,
        }
    }
}

/// 生成设备唯一标识（使用 VID:PID:Serial 或 VID:PID:PortPath）
fn device_key(dev: &RawDeviceInfo) -> String {
    if let Some(ref serial) = dev.serial {
        format!("{:04x}:{:04x}:{}", dev.vid, dev.pid, serial)
    } else {
        format!("{:04x}:{:04x}:{}", dev.vid, dev.pid, dev.port_path)
    }
}

/// USB 监控句柄，用于管理监控状态
#[derive(Clone)]
pub struct UsbMonitorHandle {
    /// 已连接的设备（key -> device info）
    devices: Arc<RwLock<HashMap<String, UsbDeviceInfo>>>,
}

impl UsbMonitorHandle {
    /// 创建新的监控句柄
    pub fn new() -> Self {
        Self {
            devices: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    /// 启动 USB 监控（异步非阻塞）
    pub fn start(&self) -> Result<()> {
        let devices = self.devices.clone();

        thread::spawn(move || {
            let (tx, rx): (Sender<DeviceEvent>, Receiver<DeviceEvent>) = unbounded();

            // 1. 先扫描现有设备
            info!("Starting initial USB scan...");
            let monitor = get_monitor();
            match monitor.scan_now() {
                Ok(existing) => {
                    let mut devs = devices.write().unwrap();
                    for raw in existing {
                        let key = device_key(&raw);
                        info!(
                            "Found existing USB device: VID={:04x} PID={:04x} Path={}",
                            raw.vid, raw.pid, raw.system_path
                        );
                        devs.insert(key, UsbDeviceInfo::from(raw));
                    }
                    info!("Initial scan found {} USB devices", devs.len());
                }
                Err(e) => {
                    error!("Failed to perform initial scan: {}", e);
                }
            }

            // 2. 启动事件监听监听
            let monitor = get_monitor();
            if let Err(e) = monitor.start(tx) {
                error!("Failed to start USB monitor: {}", e);
                return;
            }

            info!("USB monitor started, listening for device events");

            // 3. 处理设备事件
            for event in rx {
                match event {
                    DeviceEvent::Attached(raw) => {
                        let key = device_key(&raw);
                        info!(
                            "✅ USB device connected: VID={:04x} PID={:04x}",
                            raw.vid, raw.pid
                        );
                        info!("   Path: {}", raw.system_path);
                        if let Some(ref serial) = raw.serial {
                            info!("   Serial: {}", serial);
                        }

                        if let Ok(mut devs) = devices.write() {
                            devs.insert(key, UsbDeviceInfo::from(raw));
                        }
                    }
                    DeviceEvent::Detached(path) => {
                        info!("❌ USB device disconnected: {}", path);

                        if let Ok(mut devs) = devices.write() {
                            // 查找并删除已断开的设备
                            let key_to_remove: Option<String> = devs
                                .iter()
                                .find(|(_, dev)| dev.system_path == path || dev.port_path == path)
                                .map(|(k, _)| k.clone());

                            if let Some(key) = key_to_remove {
                                devs.remove(&key);
                                info!("   Device removed from list");
                            }
                        }
                    }
                }
            }
        });

        Ok(())
    }

    /// 获取所有设备状态
    pub fn get_devices(&self) -> Vec<UsbDeviceInfo> {
        self.devices
            .read()
            .map(|devs| devs.values().cloned().collect())
            .unwrap_or_default()
    }

    /// 获取已连接的设备
    pub fn get_connected_devices(&self) -> Vec<UsbDeviceInfo> {
        self.devices
            .read()
            .map(|devs| devs.values().filter(|d| d.connected).cloned().collect())
            .unwrap_or_default()
    }
}

impl Default for UsbMonitorHandle {
    fn default() -> Self {
        Self::new()
    }
}
