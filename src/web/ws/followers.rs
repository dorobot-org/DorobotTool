//! 从臂列表 WebSocket 推送
//!
//! 路由 `/ws/followers`：
//! - 连接建立后立即发送 `{"type": "discovering"}` 初始消息
//! - 随后订阅 FollowerManager 的 broadcast 通道，实时推送从臂列表

use axum::{
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        State,
    },
    response::IntoResponse,
};
use log::debug;
use tokio::sync::broadcast::error::RecvError;

use crate::web::AppState;

/// WebSocket 升级入口
pub async fn ws_handler(ws: WebSocketUpgrade, State(state): State<AppState>) -> impl IntoResponse {
    ws.on_upgrade(move |socket| handle_socket(socket, state))
}

/// 处理单个 WebSocket 连接
async fn handle_socket(mut socket: WebSocket, state: AppState) {
    // 1. 连接建立后立即发送 discovering 初始状态
    let init = serde_json::json!({ "type": "discovering" }).to_string();
    if socket.send(Message::Text(init.into())).await.is_err() {
        return;
    }

    // 2. 订阅从臂列表广播
    let mut rx = state.follower_manager.subscribe();

    loop {
        tokio::select! {
            // 从广播通道接收从臂列表更新
            recv = rx.recv() => {
                match recv {
                    Ok(followers) => {
                        let payload = match serde_json::to_string(&followers) {
                            Ok(p) => p,
                            Err(e) => {
                                debug!("failed to serialize follower list: {}", e);
                                continue;
                            }
                        };
                        if socket.send(Message::Text(payload.into())).await.is_err() {
                            break;
                        }
                    }
                    // 落后于广播：跳过丢失的消息继续接收
                    Err(RecvError::Lagged(_)) => continue,
                    // 发送端已关闭：结束循环
                    Err(RecvError::Closed) => break,
                }
            }
            // 监听客户端消息以便优雅处理断开
            msg = socket.recv() => {
                match msg {
                    Some(Ok(Message::Close(_))) | None => break,
                    Some(Err(_)) => break,
                    Some(Ok(_)) => {}
                }
            }
        }
    }
}
