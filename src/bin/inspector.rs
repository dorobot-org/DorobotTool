use anyhow::{Context, Result};
use log::{error, info, warn};
use serde::{Deserialize, Serialize};
use std::fs;
use zenoh::config::Config as ZenohConfig;

/// 同步桥接节点结构的双臂定义
#[derive(Debug, Serialize, Deserialize)]
pub struct DualArmState {
    pub timestamp: u64,
    pub left_angles: [f32; 6],
    pub right_angles: [f32; 6],
}

/// 配置加载器
#[derive(Deserialize)]
pub struct AppConfig {
    pub zenoh_router_url: Option<String>,
    pub username: Option<String>,
    pub password: Option<String>,
    pub topic_name: String,
}

impl AppConfig {
    pub fn load(path: &str) -> Result<Self> {
        let content = fs::read_to_string(path)
            .with_context(|| format!("[Inspector] 读取配置文件失败: {}", path))?;
        let config: AppConfig = toml::from_str(&content).context("解析 TOML 语法失败")?;
        Ok(config)
    }
}

/// 打印浮点格式辅助工具 (定长对齐，防止数字跳动)
fn format_array(arr: &[f32; 6]) -> String {
    format!(
        "[{:>6.2}, {:>6.2}, {:>6.2}, {:>6.2}, {:>6.2}, {:>6.2}]",
        arr[0], arr[1], arr[2], arr[3], arr[4], arr[5]
    )
}

#[tokio::main]
async fn main() -> Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    info!("Starting Zenoh Arm Inspector...");

    // 1. 加载配置（同 Bridge 通用一份配置）
    let app_config = AppConfig::load("config.toml")?;
    info!("Targeting subscription to Topic: {}", app_config.topic_name);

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

    // 2. 建立会话与 Subscriber
    info!("[Inspector] 正在连接到 Zenoh 网络...");
    let session = zenoh::open(z_config)
        .await
        .map_err(|e| anyhow::anyhow!("打开 Zenoh 会话失败: {:?}", e))?;

    let subscriber = session
        .declare_subscriber(&app_config.topic_name)
        .await
        .map_err(|e| anyhow::anyhow!("声明订阅者失败: {:?}", e))?;

    info!("[Inspector] Zenoh 订阅挂载成功，等待数据包...");

    // 3. 截获系统的中断注册
    let mut sigterm = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;

    // 4. 事件监听阻塞轮询
    loop {
        tokio::select! {
            sample = subscriber.recv_async() => {
                match sample {
                    Ok(data) => {
                        let payload = data.payload().to_bytes();

                        match bincode::deserialize::<DualArmState>(&payload) {
                            Ok(state) => {
                                let now_micros = chrono::Utc::now().timestamp_micros() as u64;
                                let latency_ms = if now_micros >= state.timestamp {
                                    (now_micros - state.timestamp) as f64 / 1000.0
                                } else {
                                    0.0 // Clock sync drift fallback protections
                                };

                                let f_time = state.timestamp as f64 / 1_000_000.0;

                                // 使用 ANSI escape codes 清屏并把光标移至左上角实现原位刷新
                                print!("{esc}[2J{esc}[1;1H", esc = 27 as char);
                                println!("=== DoRobot Zenoh Joint Inspector ===");
                                println!("[RECEIVE] Time: {:.3}s | Latency: {:.2}ms", f_time, latency_ms);
                                println!("------------------------------------------");
                                println!("L-Arm: {}", format_array(&state.left_angles));
                                println!("R-Arm: {}", format_array(&state.right_angles));
                                println!("==========================================");
                            }
                            Err(e) => {
                                warn!("收到大小异常的无法反序列化的非法数据: {:?}", e);
                            }
                        }
                    }
                    Err(e) => {
                        error!("Zenoh 网络读取管道崩溃: {:?}", e);
                        break;
                    }
                }
            }
            _ = tokio::signal::ctrl_c() => {
                info!("收到 SIGINT 终端退出信号.");
                break;
            }
            _ = sigterm.recv() => {
                info!("收到 SIGTERM 后台退出信号.");
                break;
            }
        }
    }

    // 5. 优雅清理
    info!("拆除 Zenoh Subscriber.. 断开 Zenoh 网络连接...");
    drop(subscriber);
    session
        .close()
        .await
        .map_err(|e| anyhow::anyhow!("干净关闭 Zenoh 会话失败 {:?}", e))?;
    info!("已安全关闭节点.");

    Ok(())
}
