//! Web 模块
//!
//! 基于 axum 的 HTTP 服务

pub mod assets;
pub mod error;
pub mod response;
pub mod routes;
mod server;
mod state;
pub mod ws;

pub use error::ApiError;
pub use response::{ApiResponse, ApiResult};
pub use server::run_server;
pub use state::AppState;
