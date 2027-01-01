use axum::Json;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::json;

#[derive(Clone, Debug, thiserror::Error)]
pub enum UpstreamError {
    #[error("上游网络请求失败")]
    Network,
    #[error("上游请求超时")]
    Timeout,
    #[error("上游返回 HTTP {0}")]
    Http(u16),
    #[error("上游返回了无效响应")]
    InvalidResponse,
    #[error("上游鉴权失败")]
    Authentication,
    #[error("上游业务请求失败")]
    Business,
    #[error("上游返回的直播地址无效")]
    InvalidStreamUrl,
    #[error("请求被取消")]
    Cancelled,
}

impl UpstreamError {
    pub fn public_message(&self) -> String {
        match self {
            Self::Network => "连接上游服务失败，请检查网络".to_owned(),
            Self::Timeout => "上游服务响应超时".to_owned(),
            Self::Http(status) => format!("上游服务返回 HTTP {status}"),
            Self::InvalidResponse => "上游服务返回了无法解析的响应".to_owned(),
            Self::Authentication => {
                "账号鉴权无效或已过期，请更新该账号的网页令牌和 deviceId".to_owned()
            }
            Self::Business => "上游服务拒绝了请求，请稍后重试".to_owned(),
            Self::InvalidStreamUrl => "上游返回的直播地址不可用".to_owned(),
            Self::Cancelled => "操作已取消".to_owned(),
        }
    }
}

#[derive(Debug)]
pub struct ApiError {
    pub status: StatusCode,
    pub code: &'static str,
    pub message: String,
}

impl ApiError {
    pub fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: message.into(),
        }
    }

    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "bad_request", message)
    }

    pub fn unauthorized() -> Self {
        Self::new(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "需要登录密码或有效 Token",
        )
    }

    pub fn forbidden(message: impl Into<String>) -> Self {
        Self::new(StatusCode::FORBIDDEN, "forbidden", message)
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(StatusCode::NOT_FOUND, "not_found", message)
    }

    pub fn conflict(message: impl Into<String>) -> Self {
        Self::new(StatusCode::CONFLICT, "conflict", message)
    }

    pub fn bad_gateway(error: UpstreamError) -> Self {
        Self::new(
            StatusCode::BAD_GATEWAY,
            "upstream_error",
            error.public_message(),
        )
    }

    pub fn internal() -> Self {
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            "服务器内部错误",
        )
    }

    pub fn service_unavailable(message: impl Into<String>) -> Self {
        Self::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "service_unavailable",
            message,
        )
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let body = Json(json!({
            "error": self.code,
            "message": self.message,
        }));
        let mut response = (self.status, body).into_response();
        response
            .headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        response
    }
}
