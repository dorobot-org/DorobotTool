//! 统一错误处理

use super::response::ApiResponse;
use axum::{
    http::StatusCode,
    response::{IntoResponse, Response},
};

/// 定义 API 错误宏
macro_rules! define_api_error {
    (
        $(
            $(#[$docs:meta])*
            ($variant:ident, $code:expr, $msg:expr, $status:expr);
        )+
    ) => {
        /// 全局应用错误枚举
        #[derive(Debug, Clone)]
        pub enum ApiError {
            $(
                $(#[$docs])*
                $variant,
            )+
            /// 自定义错误（用于动态错误信息）
            Custom(i32, String, StatusCode),
        }

        impl ApiError {
            /// 获取业务错误码
            pub fn code(&self) -> i32 {
                match self {
                    $(
                        Self::$variant => $code,
                    )+
                    Self::Custom(code, _, _) => *code,
                }
            }

            /// 获取错误信息
            pub fn msg(&self) -> String {
                match self {
                    $(
                        Self::$variant => $msg.to_string(),
                    )+
                    Self::Custom(_, msg, _) => msg.clone(),
                }
            }

            /// 获取 HTTP 状态码
            pub fn status(&self) -> StatusCode {
                match self {
                    $(
                        Self::$variant => $status,
                    )+
                    Self::Custom(_, _, status) => *status,
                }
            }
        }

        /// 实现 IntoResponse
        /// 这意味着 Result<T, ApiError> 可以直接作为 Handler 的返回值
        impl IntoResponse for ApiError {
            fn into_response(self) -> Response {
                ApiResponse::<()>::error(self.code(), self.msg())
                    .status(self.status())
                    .into_response()
            }
        }
    };
}

// --- 统一配置错误码的地方 ---
define_api_error! {
    /// 成功
    (Success, 0, "Success", StatusCode::OK);

    /// 400 参数错误
    (InvalidParam, 1001, "Invalid Parameters", StatusCode::BAD_REQUEST);

    /// 400 请求格式错误
    (BadRequest, 1002, "Bad Request", StatusCode::BAD_REQUEST);

    /// 401 未授权/未登录
    (Unauthorized, 1003, "Unauthorized Access", StatusCode::UNAUTHORIZED);

    /// 403 权限不足
    (PermissionDenied, 1004, "Permission Denied", StatusCode::FORBIDDEN);

    /// 404 资源不存在
    (NotFound, 1005, "Resource Not Found", StatusCode::NOT_FOUND);

    /// 409 资源冲突
    (Conflict, 1006, "Resource Already Exists", StatusCode::CONFLICT);

    /// 500 内部错误
    (InternalError, 5000, "Internal Server Error", StatusCode::INTERNAL_SERVER_ERROR);

    /// 500 数据库错误
    (DbError, 5001, "Database Error", StatusCode::INTERNAL_SERVER_ERROR);

    /// 500 IO 错误
    (IoError, 5002, "IO Error", StatusCode::INTERNAL_SERVER_ERROR);

    /// 503 服务不可用
    (ServiceUnavailable, 5003, "Service Unavailable", StatusCode::SERVICE_UNAVAILABLE);

    /// 500 未知错误
    (Unknown, 9999, "Unknown Server Error", StatusCode::INTERNAL_SERVER_ERROR);
}

impl ApiError {
    /// 创建自定义错误
    pub fn custom(code: i32, msg: impl Into<String>, status: StatusCode) -> Self {
        Self::Custom(code, msg.into(), status)
    }

    /// 从 anyhow::Error 转换
    pub fn from_anyhow(err: anyhow::Error) -> Self {
        Self::custom(5000, err.to_string(), StatusCode::INTERNAL_SERVER_ERROR)
    }
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "[{}] {}", self.code(), self.msg())
    }
}

impl std::error::Error for ApiError {}

/// 从 anyhow::Error 转换
impl From<anyhow::Error> for ApiError {
    fn from(err: anyhow::Error) -> Self {
        Self::from_anyhow(err)
    }
}
