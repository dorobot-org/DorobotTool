//! 统一 API 响应结构

use axum::{http::StatusCode, response::IntoResponse, Json};
use serde::Serialize;

/// 统一 API 响应结构
#[derive(Debug, Serialize)]
pub struct ApiResponse<T> {
    pub code: i32,
    pub msg: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<T>,

    /// HTTP 状态码，不序列化到 JSON body 中，只用于控制 HTTP header
    #[serde(skip)]
    pub http_status: StatusCode,
}

impl<T> IntoResponse for ApiResponse<T>
where
    T: Serialize,
{
    fn into_response(self) -> axum::response::Response {
        (self.http_status, Json(self)).into_response()
    }
}

impl<T> ApiResponse<T> {
    /// 成功响应（带数据）
    pub fn success(data: T) -> Self {
        Self {
            code: 0,
            msg: "ok".to_string(),
            data: Some(data),
            http_status: StatusCode::OK,
        }
    }

    /// 错误响应
    pub fn error(code: i32, msg: String) -> Self {
        Self {
            code,
            msg,
            data: None,
            http_status: StatusCode::OK,
        }
    }

    /// 简单成功响应（无数据）
    pub fn ok() -> Self {
        Self {
            code: 0,
            msg: "ok".to_string(),
            data: None,
            http_status: StatusCode::OK,
        }
    }

    /// 服务器错误响应
    pub fn server_error(msg: String) -> Self {
        Self {
            code: 500,
            msg,
            data: None,
            http_status: StatusCode::INTERNAL_SERVER_ERROR,
        }
    }

    /// 链式调用：设置 HTTP 状态码
    pub fn status(mut self, status: StatusCode) -> Self {
        self.http_status = status;
        self
    }
}

impl Default for ApiResponse<()> {
    fn default() -> Self {
        Self::ok()
    }
}

/// 应用统一返回类型
/// T 默认为 ()，这样不需要返回值时可以直接写 ApiResult
pub type ApiResult<T = ()> = Result<ApiResponse<T>, super::error::ApiError>;
