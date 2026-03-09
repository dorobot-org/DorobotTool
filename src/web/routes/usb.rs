//! USB 设备路由

use axum::{
    extract::{Query, State},
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

use crate::web::{ApiResponse, AppState};

/// USB 设备信息响应
#[derive(Serialize)]
pub struct UsbDeviceResponse {
    pub id: i64, // 0表示未注册
    pub vid: String,
    pub pid: String,
    pub serial: Option<String>,
    pub port_path: String,
    pub system_path: String,
    pub dev_path: String,
    pub device_name: Option<String>,
    pub connected: bool,
}

#[derive(Serialize)]
struct UsbDevicesData {
    devices: Vec<UsbDeviceResponse>,
    count: usize,
}

/// USB 配置参数 (新增用)
#[derive(Deserialize)]
pub struct CreateUsbConfigParam {
    pub device_name: String,
    pub vid: String,
    pub pid: String,
    pub serial: String,
    pub port_path: String,
}

/// 更新参数 (PUT)
#[derive(Deserialize)]
pub struct UpdateUsbConfigParam {
    pub id: i64,
    pub device_name: String,
}

/// 删除参数 (DELETE via Query)
#[derive(Deserialize)]
pub struct DeleteUsbConfigParam {
    pub id: i64,
}

/// 数据库映射模型
#[derive(sqlx::FromRow, Clone)]
pub struct DbMapping {
    pub id: i64,
    pub device_name: String,
    pub vid: i64,
    pub pid: i64,
    pub serial: String,
    #[allow(dead_code)]
    pub port_path: String,
}

/// 从数据库加载设备名称映射 (VID:PID:Serial:PortPath -> DbMapping)
pub async fn load_device_mappings(pool: &sqlx::SqlitePool) -> HashMap<String, DbMapping> {
    let rows: Vec<DbMapping> =
        sqlx::query_as("SELECT id, device_name, vid, pid, serial, port_path FROM usb_devices")
            .fetch_all(pool)
            .await
            .unwrap_or_default();

    let mut map = HashMap::new();
    for row in rows {
        // Key format: vid:pid:serial (hex string for vid/pid)
        let key = format!(
            "{:04x}:{:04x}:{}",
            row.vid as u16, row.pid as u16, row.serial
        );
        map.insert(key, row);
    }
    map
}

/// 获取所有 USB 设备
async fn list_devices(State(state): State<AppState>) -> ApiResponse<UsbDevicesData> {
    // 1. 获取数据库映射
    let mapping = load_device_mappings(&state.db_pool).await;

    // 2. 获取并处理设备列表
    let mut devices: Vec<UsbDeviceResponse> = state
        .usb_monitor
        .get_devices()
        .into_iter()
        .filter(|d| {
            d.serial.as_ref().map(|s| !s.is_empty()).unwrap_or(false) && d.system_path_alt.is_some()
        })
        .map(|d| {
            let serial_str = d.serial.clone().unwrap_or_default();
            // key: vid:pid:serial
            let key = format!("{:04x}:{:04x}:{}", d.vid, d.pid, serial_str);
            let db_record = mapping.get(&key);

            let (id, device_name) = if let Some(rec) = db_record {
                (rec.id, Some(rec.device_name.clone()))
            } else {
                (0, d.device_name)
            };

            UsbDeviceResponse {
                id,
                vid: format!("{:04x}", d.vid),
                pid: format!("{:04x}", d.pid),
                serial: d.serial,
                port_path: d.port_path,
                system_path: d.system_path,
                dev_path: d.system_path_alt.unwrap_or_default(),
                device_name,
                connected: d.connected,
            }
        })
        .collect();

    devices.sort_by(|x, y| {
        x.dev_path
            .cmp(&y.dev_path)
            .then_with(|| y.system_path.len().cmp(&x.system_path.len()))
    });

    devices.dedup_by(|x, y| x.dev_path == y.dev_path);

    let count = devices.len();
    ApiResponse::success(UsbDevicesData { devices, count })
}

/// 获取已连接的 USB 设备
async fn list_connected_devices(State(state): State<AppState>) -> ApiResponse<UsbDevicesData> {
    let mapping = load_device_mappings(&state.db_pool).await;

    let devices: Vec<UsbDeviceResponse> = state
        .usb_monitor
        .get_connected_devices()
        .into_iter()
        .filter(|d| d.serial.as_ref().map(|s| !s.is_empty()).unwrap_or(false))
        .map(|d| {
            let serial_str = d.serial.clone().unwrap_or_default();
            // key: vid:pid:serial:port_path
            let key = format!("{:04x}:{:04x}:{}:{}", d.vid, d.pid, serial_str, d.port_path);
            let db_record = mapping.get(&key);

            let (id, device_name) = if let Some(rec) = db_record {
                (rec.id, Some(rec.device_name.clone()))
            } else {
                (0, d.device_name)
            };

            UsbDeviceResponse {
                id,
                vid: format!("{:04x}", d.vid),
                pid: format!("{:04x}", d.pid),
                serial: d.serial,
                port_path: d.port_path,
                system_path: d.system_path,
                dev_path: d.system_path_alt.unwrap_or_default(),
                device_name,
                connected: d.connected,
            }
        })
        .collect();

    let count = devices.len();
    ApiResponse::success(UsbDevicesData { devices, count })
}

/// [POST] 新增 USB 设备配置
async fn create_device(
    State(state): State<AppState>,
    Json(payload): Json<CreateUsbConfigParam>,
) -> ApiResponse<()> {
    // 逻辑：新增判断vid、pid、serial和port_path这四个字段一起不能有重复
    // device_name也不能重复

    // 我们依赖数据库的 UNIQUE 约束来保证一致性
    // device_name is UNIQUE constraint
    // (vid, pid, serial, port_path) is UNIQUE constraint

    // Parse hex strings
    let vid_val = u16::from_str_radix(payload.vid.trim_start_matches("0x"), 16)
        .map_err(|_| ApiResponse::error(400, "Invalid VID format (hex required)".to_string()));
    let pid_val = u16::from_str_radix(payload.pid.trim_start_matches("0x"), 16)
        .map_err(|_| ApiResponse::error(400, "Invalid PID format (hex required)".to_string()));

    let (vid, pid) = match (vid_val, pid_val) {
        (Ok(v), Ok(p)) => (v, p),
        (Err(e), _) | (_, Err(e)) => return e,
    };

    let result = sqlx::query(
        "INSERT INTO usb_devices (device_name, vid, pid, serial, port_path) VALUES (?, ?, ?, ?, ?)",
    )
    .bind(&payload.device_name)
    .bind(vid as i64)
    .bind(pid as i64)
    .bind(&payload.serial)
    .bind(&payload.port_path)
    .execute(&state.db_pool)
    .await;

    match result {
        Ok(_) => ApiResponse::success(()),
        Err(e) => {
            // Check for constraint violations
            let msg = e.to_string();
            if msg.contains("UNIQUE constraint failed") {
                if msg.contains("device_name") {
                    return ApiResponse::error(400, "Device name already exists".to_string());
                } else {
                    return ApiResponse::error(
                        400,
                        "Device configuration (VID, PID, Serial, Port) already exists".to_string(),
                    );
                }
            }
            ApiResponse::error(500, format!("Failed to create device: {}", e))
        }
    }
}

/// [PUT] 更新 USB 设备配置 (仅 device_name)
async fn update_device(
    State(state): State<AppState>,
    Json(payload): Json<UpdateUsbConfigParam>,
) -> ApiResponse<()> {
    // 只能更新 device_name 根据 ID
    let result = sqlx::query("UPDATE usb_devices SET device_name = ? WHERE id = ?")
        .bind(&payload.device_name)
        .bind(payload.id)
        .execute(&state.db_pool)
        .await;

    match result {
        Ok(res) => {
            if res.rows_affected() == 0 {
                return ApiResponse::error(404, "Device ID not found".to_string());
            }
            ApiResponse::success(())
        }
        Err(e) => {
            let msg = e.to_string();
            if msg.contains("UNIQUE constraint failed") {
                return ApiResponse::error(400, "Device name already exists".to_string());
            }
            ApiResponse::error(500, format!("Failed to update device: {}", e))
        }
    }
}

/// [DELETE] 删除 USB 设备配置
async fn delete_device(
    State(state): State<AppState>,
    Query(payload): Query<DeleteUsbConfigParam>,
) -> ApiResponse<()> {
    let result = sqlx::query("DELETE FROM usb_devices WHERE id = ?")
        .bind(payload.id)
        .execute(&state.db_pool)
        .await;

    match result {
        Ok(res) => {
            if res.rows_affected() == 0 {
                return ApiResponse::error(404, "Device ID not found".to_string());
            }
            ApiResponse::success(())
        }
        Err(e) => ApiResponse::error(500, format!("Failed to delete device: {}", e)),
    }
}

pub fn usb_routes() -> Router<AppState> {
    Router::new()
        .route("/api/usb/devices", get(list_devices))
        .route("/api/usb/devices/connected", get(list_connected_devices))
        .route(
            "/api/usb/config",
            post(create_device).put(update_device).delete(delete_device),
        )
}
