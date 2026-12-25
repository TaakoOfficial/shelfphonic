use axum::Json;
use axum::extract::rejection::{JsonRejection, PathRejection, QueryRejection};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use utoipa::ToSchema;

pub type Result<T, E = AppError> = std::result::Result<T, E>;

/// An error a client may see. Internal causes are logged, never returned.
#[derive(Debug)]
pub struct AppError {
    status: StatusCode,
    code: &'static str,
    message: String,
}

/// The code of a response that is an error, noted on it for the record of failures.
#[derive(Debug, Clone, Copy)]
pub struct ErrorCode(pub &'static str);

#[derive(Serialize, ToSchema)]
pub struct ErrorBody {
    error: ErrorDetail,
}

#[derive(Serialize, ToSchema)]
struct ErrorDetail {
    /// Stable identifier for programs.
    code: &'static str,
    /// Explanation for people.
    message: String,
}

impl AppError {
    fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
        Self { status, code, message: message.into() }
    }

    pub fn invalid(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(StatusCode::UNPROCESSABLE_ENTITY, code, message)
    }

    pub fn conflict(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(StatusCode::CONFLICT, code, message)
    }

    pub fn not_found(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(StatusCode::NOT_FOUND, code, message)
    }

    /// Another service that was asked for something didn't give a usable answer.
    pub fn upstream(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_GATEWAY, code, message)
    }

    pub fn unavailable(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(StatusCode::SERVICE_UNAVAILABLE, code, message)
    }

    pub fn unauthorized() -> Self {
        Self::new(StatusCode::UNAUTHORIZED, "unauthorized", "Sign in to continue.")
    }

    pub fn bad_credentials() -> Self {
        Self::new(StatusCode::UNAUTHORIZED, "bad_credentials", "That username and password don't match.")
    }

    /// Who the caller says they are was not accepted.
    pub fn refused(code: &'static str, message: &str) -> Self {
        Self::new(StatusCode::UNAUTHORIZED, code, message)
    }

    pub fn account_off() -> Self {
        Self::refused("account_off", "This account is turned off. Ask an administrator.")
    }

    pub fn code_required(message: &str) -> Self {
        Self::new(StatusCode::UNAUTHORIZED, "code_required", message)
    }

    pub fn wrong_code() -> Self {
        Self::new(
            StatusCode::UNAUTHORIZED,
            "wrong_code",
            "That code isn't right, or it has been used. Wait for the next one and try again.",
        )
    }

    pub fn too_many_codes() -> Self {
        Self::new(
            StatusCode::TOO_MANY_REQUESTS,
            "too_many_codes",
            "Too many wrong codes. Wait before trying again, or use a recovery code.",
        )
    }

    pub fn unreadable_authenticator() -> Self {
        Self::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "two_factor_unreadable",
            "The server can no longer check authenticator codes. Use a recovery code, \
             or ask an administrator to reset two-step sign-in.",
        )
    }

    pub fn forbidden() -> Self {
        Self::new(StatusCode::FORBIDDEN, "forbidden", "Your account isn't allowed to do that.")
    }

    /// A good API key, used for something keys don't do.
    pub fn refused_key(code: &'static str, message: &str) -> Self {
        Self::new(StatusCode::FORBIDDEN, code, message)
    }

    /// An administrator on a server that asks more of them.
    pub fn two_factor_needed() -> Self {
        Self::new(
            StatusCode::FORBIDDEN,
            "two_factor_needed",
            "This server asks administrators for a second step. Turn on two-step sign-in, \
             or sign in with a passkey.",
        )
    }

    pub fn too_many_attempts() -> Self {
        Self::new(
            StatusCode::TOO_MANY_REQUESTS,
            "too_many_attempts",
            "Too many failed attempts. Wait ten minutes and try again.",
        )
    }

    /// Something that may only be done so often.
    pub fn too_many(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(StatusCode::TOO_MANY_REQUESTS, code, message)
    }

    pub fn busy() -> Self {
        Self::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "busy",
            "The server is converting as much audio as it can. Try again shortly.",
        )
    }

    pub fn storage_unavailable() -> Self {
        Self::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "storage_unavailable",
            "The storage holding this file can't be reached right now.",
        )
    }

    /// Storage that kept failing is not asked again for a while.
    pub fn storage_resting(retry_in: std::time::Duration) -> Self {
        let wait = match retry_in.as_secs().div_ceil(60) {
            0 | 1 => "a minute".to_owned(),
            minutes => format!("{minutes} minutes"),
        };
        Self::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "storage_resting",
            format!(
                "The storage holding this file has failed several times in a row, so it is being left \
                 alone for now. Try again in {wait}."
            ),
        )
    }

    /// Nothing but health and management answers while a server is suspended.
    pub fn suspended(message: Option<&str>) -> Self {
        Self::new(
            StatusCode::FORBIDDEN,
            "instance_suspended",
            message.unwrap_or("This server is suspended. Ask whoever provides it."),
        )
    }

    pub fn transfer_limit() -> Self {
        Self::new(
            StatusCode::FORBIDDEN,
            "transfer_limit",
            "This server has used its data transfer for the month, so books and audio can't be sent \
             until next month.",
        )
    }

    pub fn storage_limit() -> Self {
        Self::conflict(
            "storage_limit",
            "This server's storage limit is reached. Remove something, or ask your provider for more.",
        )
    }

    pub fn internal(cause: impl std::fmt::Display) -> Self {
        tracing::error!(%cause, "internal error");
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "Something went wrong on the server. The server log has the details.",
        )
    }

    pub fn status(&self) -> StatusCode {
        self.status
    }

    pub fn code(&self) -> &'static str {
        self.code
    }
}

impl std::fmt::Display for AppError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for AppError {}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let body = ErrorBody { error: ErrorDetail { code: self.code, message: self.message } };
        let mut response = (self.status, Json(body)).into_response();
        response.extensions_mut().insert(ErrorCode(self.code));
        response
    }
}

impl From<sqlx::Error> for AppError {
    fn from(error: sqlx::Error) -> Self {
        Self::internal(format_args!("database: {error}"))
    }
}

impl From<std::io::Error> for AppError {
    fn from(error: std::io::Error) -> Self {
        Self::internal(format_args!("i/o: {error}"))
    }
}

impl From<JsonRejection> for AppError {
    fn from(rejection: JsonRejection) -> Self {
        Self::new(rejection.status(), "invalid_request", rejection.body_text())
    }
}

impl From<QueryRejection> for AppError {
    fn from(rejection: QueryRejection) -> Self {
        Self::new(rejection.status(), "invalid_request", rejection.body_text())
    }
}

impl From<PathRejection> for AppError {
    fn from(rejection: PathRejection) -> Self {
        Self::new(rejection.status(), "invalid_request", rejection.body_text())
    }
}
