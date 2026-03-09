//! 健康检查路由

use axum::{routing::get, Router};
use serde::Serialize;

use crate::web::{ApiResponse, AppState};

#[derive(Serialize)]
struct HealthData {
    status: &'static str,
    version: &'static str,
}

async fn health_check() -> ApiResponse<HealthData> {
    ApiResponse::success(HealthData {
        status: "ok",
        version: env!("CARGO_PKG_VERSION"),
    })
}

pub fn health_routes() -> Router<AppState> {
    Router::new().route("/health", get(health_check))
}
