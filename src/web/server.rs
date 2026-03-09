//! HTTP 服务器

use super::routes;
use super::state::AppState;
use crate::features::UsbMonitorHandle;
use anyhow::Result;
use axum::Router;
use log::info;
use sqlx::SqlitePool;
use std::net::SocketAddr;
use tokio::net::TcpListener;
use tower_http::cors::{Any, CorsLayer};
use tower_http::trace::TraceLayer;

/// HTTP 服务端口
const HTTP_PORT: u16 = 3000;

/// 运行 HTTP 服务器
pub async fn run_server(usb_monitor: UsbMonitorHandle, db_pool: SqlitePool) -> Result<()> {
    let state = AppState::new(usb_monitor, db_pool);

    // CORS 配置
    let cors = CorsLayer::new()
        .allow_origin(Any)
        .allow_methods(Any)
        .allow_headers(Any);

    // 构建路由
    let app = Router::new()
        .merge(routes::health_routes())
        .merge(routes::usb_routes())
        .fallback(super::assets::static_handler)
        .layer(cors)
        .layer(TraceLayer::new_for_http())
        .with_state(state);

    // 绑定地址
    let addr = SocketAddr::from(([0, 0, 0, 0], HTTP_PORT));
    let listener = TcpListener::bind(addr).await?;

    info!("HTTP server listening on http://{}", addr);

    // 启动服务
    axum::serve(listener, app).await?;

    Ok(())
}
