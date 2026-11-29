use axum::Json;
use axum::extract::rejection::{JsonRejection, PathRejection, QueryRejection};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::json;

#[derive(Debug)]
pub struct ApiError {
    pub status: StatusCode,
    pub code: String,
    pub message: String,
}

impl ApiError {
    pub fn new(status: StatusCode, code: &str, message: impl Into<String>) -> Self {
        Self {
            status,
            code: code.into(),
            message: message.into(),
        }
    }

    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new(StatusCode::UNPROCESSABLE_ENTITY, "invalid_input", message)
    }

    pub fn from_anki(error: anki_proto::backend::BackendError) -> Self {
        use anki_proto::backend::backend_error::Kind;
        let (status, code) = match error.kind() {
            Kind::InvalidInput
            | Kind::SearchError
            | Kind::FilteredDeckError
            | Kind::CardTypeError
            | Kind::TemplateParse => (StatusCode::UNPROCESSABLE_ENTITY, "invalid_input"),
            Kind::NotFoundError | Kind::Deleted => (StatusCode::NOT_FOUND, "not_found"),
            Kind::Exists => (StatusCode::CONFLICT, "already_exists"),
            Kind::SyncAuthError => (StatusCode::BAD_GATEWAY, "sync_auth_failed"),
            Kind::NetworkError | Kind::SyncOtherError | Kind::SyncServerMessage => {
                (StatusCode::BAD_GATEWAY, "sync_failed")
            }
            _ => (StatusCode::INTERNAL_SERVER_ERROR, "anki_error"),
        };
        Self::new(status, code, error.message)
    }
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for ApiError {}

macro_rules! impl_rejection {
    ($($ty:ty => $code:literal),+ $(,)?) => {
        $(impl From<$ty> for ApiError {
            fn from(error: $ty) -> Self {
                Self::new(error.status(), $code, error.body_text())
            }
        })+
    };
}

impl_rejection!(
    JsonRejection => "invalid_json",
    PathRejection => "invalid_path",
    QueryRejection => "invalid_query",
);

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let error = json!({"code": self.code, "message": self.message});
        (self.status, Json(json!({"error": error}))).into_response()
    }
}

impl From<anki::sync::error::HttpError> for ApiError {
    fn from(mut error: anki::sync::error::HttpError) -> Self {
        if let Some(source) = error.source.take() {
            match source.downcast::<ApiError>() {
                Ok(error) => return *error,
                Err(source)
                    if source
                        .downcast_ref::<anki::error::AnkiError>()
                        .is_some_and(|error| {
                            matches!(error, anki::error::AnkiError::NotFound { .. })
                        }) =>
                {
                    return ApiError::new(StatusCode::NOT_FOUND, "not_found", error.context);
                }
                _ => (),
            }
        }
        let code = match error.code {
            StatusCode::CONFLICT if error.context == "sync_in_progress" => "sync_in_progress",
            StatusCode::CONFLICT => "conflict",
            StatusCode::UNAUTHORIZED => "unauthorized",
            StatusCode::FORBIDDEN => "forbidden",
            StatusCode::SERVICE_UNAVAILABLE => "unavailable",
            StatusCode::NOT_FOUND => "not_found",
            StatusCode::BAD_REQUEST | StatusCode::UNPROCESSABLE_ENTITY => "invalid_input",
            _ => "operation_failed",
        };
        ApiError::new(error.code, code, error.context)
    }
}
