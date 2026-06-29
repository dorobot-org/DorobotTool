//! HTTP 服务器

use super::routes;
use super::state::AppState;
use super::ws;
use crate::features::UsbMonitorHandle;
use crate::followers::FollowerManager;
use anyhow::Result;
use axum::routing::get;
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
pub async fn run_server(
    usb_monitor: UsbMonitorHandle,
    db_pool: SqlitePool,
    follower_manager: FollowerManager,
) -> Result<()> {
    let state = AppState::new(usb_monitor, db_pool, follower_manager);

    // CORS 配置
    let cors = CorsLayer::new()
        .allow_origin(Any)
        .allow_methods(Any)
        .allow_headers(Any);

    // 构建路由
    let app = Router::new()
        .merge(routes::health_routes())
        .merge(routes::usb_routes())
        .merge(routes::followers_routes())
        .route("/ws/followers", get(ws::followers::ws_handler))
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
