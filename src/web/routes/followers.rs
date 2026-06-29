//! 从臂管理路由

use axum::{
    extract::{Path, State},
    http::StatusCode,
    routing::{get, post},
    Router,
};
use serde_json::json;

use crate::web::{ApiResponse, AppState};

/// [GET] 列出所有从臂及其绑定/连接状态
async fn list_followers(State(state): State<AppState>) -> ApiResponse<serde_json::Value> {
    let followers = state.follower_manager.get_followers();
    let count = followers.len();
    ApiResponse::success(json!({
        "followers": followers,
        "count": count,
    }))
}

/// [POST] 连接从臂（未绑定时自动绑定）
///
/// 目前仅模拟连接成功（真实 Zenoh Queryable 后续接入）。
async fn connect_follower(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResponse<()> {
    match state.follower_manager.set_connected(&id) {
        Ok(()) => ApiResponse::ok(),
        Err(msg) => ApiResponse::error(409, msg).status(StatusCode::CONFLICT),
    }
}

/// [POST] 断开连接（保留绑定）
async fn disconnect_follower(
    State(state): State<AppState>,
    Path(_id): Path<String>,
) -> ApiResponse<()> {
    match state.follower_manager.set_disconnected() {
        Some(_) => ApiResponse::ok(),
        None => {
            ApiResponse::error(404, "not connected".to_string()).status(StatusCode::NOT_FOUND)
        }
    }
}

/// [POST] 解除绑定
async fn unbind_follower(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResponse<()> {
    let is_bound_to_us = state
        .follower_manager
        .get_followers()
        .into_iter()
        .find(|f| f.id == id)
        .map(|f| f.is_bound_to_us)
        .unwrap_or(false);

    if !is_bound_to_us {
        return ApiResponse::error(403, "not bound to us".to_string())
            .status(StatusCode::FORBIDDEN);
    }

    match state
        .follower_manager
        .mark_unbound_in_db(&state.db_pool, &id)
        .await
    {
        Ok(_) => {
            if state.follower_manager.get_connected_id().as_deref() == Some(id.as_str()) {
                state.follower_manager.set_disconnected();
            }
            ApiResponse::ok()
        }
        Err(e) => ApiResponse::server_error(e.to_string()),
    }
}

pub fn followers_routes() -> Router<AppState> {
    Router::new()
        .route("/api/followers", get(list_followers))
        .route("/api/followers/{id}/connect", post(connect_follower))
        .route("/api/followers/{id}/disconnect", post(disconnect_follower))
        .route("/api/followers/{id}/unbind", post(unbind_follower))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::followers::FollowerManager;
    use axum::{
        body::Body,
        http::{Request, StatusCode},
    };
    use tower::ServiceExt;

    async fn build_test_app() -> Router {
        let usb_monitor = crate::features::UsbMonitorHandle::new();
        let db_pool = crate::db::init_db(":memory:")
            .await
            .expect("failed to init test db");
        let follower_manager =
            FollowerManager::new("m1".to_string(), "Master 1".to_string());
        let state = AppState::new(usb_monitor, db_pool, follower_manager);
        followers_routes().with_state(state)
    }

    fn get_request(uri: &str) -> Request<Body> {
        Request::builder()
            .uri(uri)
            .body(Body::empty())
            .unwrap()
    }

    fn post_request(uri: &str) -> Request<Body> {
        Request::builder()
            .method("POST")
            .uri(uri)
            .body(Body::empty())
            .unwrap()
    }

    #[tokio::test]
    async fn test_list_followers_empty() {
        let app = build_test_app().await;
        let response = app
            .oneshot(get_request("/api/followers"))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);

        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["data"]["count"], 0);
        assert!(json["data"]["followers"].as_array().unwrap().is_empty());
    }

    #[tokio::test]
    async fn test_connect_follower() {
        let app = build_test_app().await;
        let response = app
            .oneshot(post_request("/api/followers/f1/connect"))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn test_connect_already_connected() {
        let app = build_test_app().await;

        let first = app
            .clone()
            .oneshot(post_request("/api/followers/f1/connect"))
            .await
            .unwrap();
        assert_eq!(first.status(), StatusCode::OK);

        let second = app
            .oneshot(post_request("/api/followers/f2/connect"))
            .await
            .unwrap();
        assert_eq!(second.status(), StatusCode::CONFLICT);
    }

    #[tokio::test]
    async fn test_disconnect_not_connected() {
        let app = build_test_app().await;
        let response = app
            .oneshot(post_request("/api/followers/f1/disconnect"))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }
}
