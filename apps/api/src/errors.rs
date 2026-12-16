use application::errors::AppError;
use axum::{
    Json,
    extract::{
        multipart::{MultipartError, MultipartRejection},
        rejection::{JsonRejection, PathRejection, QueryRejection},
    },
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};
use domain::errors::DomainError;
use serde_json::json;
use thiserror::Error;
use validator::{ValidationError, ValidationErrors, ValidationErrorsKind};

#[derive(Debug, Error)]
pub enum ApiError {
    #[error(transparent)]
    JsonRejection(#[from] JsonRejection),

    #[error(transparent)]
    PathRejection(#[from] PathRejection),

    #[error(transparent)]
    QueryRejection(#[from] QueryRejection),

    #[error(transparent)]
    MultipartRejection(#[from] MultipartRejection),

    #[error(transparent)]
    Multipart(#[from] MultipartError),

    #[error(transparent)]
    Validation(#[from] ValidationErrors),

    #[error(transparent)]
    Domain(#[from] AppError),
}

impl From<DomainError> for ApiError {
    fn from(e: DomainError) -> Self {
        ApiError::Domain(AppError::from(e))
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        match self {
            ApiError::JsonRejection(rejection) => {
                let status = rejection.status();
                (status, Json(json!({ "error": rejection.body_text() }))).into_response()
            }
            ApiError::PathRejection(rejection) => {
                let status = rejection.status();
                (status, Json(json!({ "error": rejection.body_text() }))).into_response()
            }
            ApiError::QueryRejection(rejection) => {
                let status = rejection.status();
                (status, Json(json!({ "error": rejection.body_text() }))).into_response()
            }
            ApiError::MultipartRejection(rejection) => {
                let status = rejection.status();
                (status, Json(json!({ "error": rejection.body_text() }))).into_response()
            }
            ApiError::Multipart(err) => {
                let status = err.status();
                let message = if status == StatusCode::PAYLOAD_TOO_LARGE {
                    "File quá lớn".to_owned()
                } else {
                    err.body_text()
                };
                (status, Json(json!({ "error": message }))).into_response()
            }
            ApiError::Validation(errors) => (
                StatusCode::UNPROCESSABLE_ENTITY,
                Json(json!({ "errors": fields_to_json(&errors) })),
            )
                .into_response(),

            ApiError::Domain(err) => domain_to_response(err),
        }
    }
}

fn fields_to_json(errors: &ValidationErrors) -> serde_json::Value {
    let mut map = serde_json::Map::new();
    collect_fields(errors, "", &mut map);
    json!(map)
}

fn collect_fields(
    errors: &ValidationErrors,
    prefix: &str,
    out: &mut serde_json::Map<String, serde_json::Value>,
) {
    for (field, kind) in errors.errors() {
        let path = if prefix.is_empty() {
            field.to_string()
        } else {
            format!("{prefix}.{field}")
        };
        match kind {
            ValidationErrorsKind::Field(errs) => {
                let messages: Vec<String> = errs.iter().map(|e| field_message(field, e)).collect();
                out.insert(path, json!(messages));
            }
            ValidationErrorsKind::Struct(nested) => collect_fields(nested, &path, out),
            ValidationErrorsKind::List(items) => {
                for (i, nested) in items {
                    collect_fields(nested, &format!("{path}[{i}]"), out);
                }
            }
        }
    }
}

fn field_message(field: &str, error: &ValidationError) -> String {
    error
        .message
        .as_ref()
        .map(|m| m.to_string())
        .unwrap_or_else(|| format!("{field} không hợp lệ"))
}

fn domain_to_response(err: AppError) -> Response {
    let (status, msg) = match err {
        AppError::TooManyRequests {
            message,
            retry_after_secs,
        } => {
            return (
                StatusCode::TOO_MANY_REQUESTS,
                [(header::RETRY_AFTER, retry_after_secs.to_string())],
                Json(json!({ "error": message })),
            )
                .into_response();
        }
        AppError::Stale(msg) => {
            return (
                StatusCode::CONFLICT,
                Json(json!({ "error": msg, "code": "STALE" })),
            )
                .into_response();
        }
        AppError::NotFound(msg) => (StatusCode::NOT_FOUND, msg),
        AppError::Validation(msg) => (StatusCode::UNPROCESSABLE_ENTITY, msg),
        AppError::Unauthorized(msg) => (StatusCode::UNAUTHORIZED, msg),
        AppError::Internal(msg) => {
            tracing::error!("Internal error: {msg}");
            (StatusCode::INTERNAL_SERVER_ERROR, "Lỗi hệ thống".to_owned())
        }
        AppError::Forbidden(msg) => (StatusCode::FORBIDDEN, msg),

        AppError::Conflict(msg) => (StatusCode::CONFLICT, msg),
    };
    (status, Json(json!({ "error": msg }))).into_response()
}

#[cfg(test)]
mod tests {
    use validator::Validate;

    use super::*;

    #[derive(Validate)]
    struct Line {
        #[validate(length(max = 3, message = "Ghi chú tối đa 3 ký tự"))]
        notes: String,
        #[validate(range(min = 1))]
        count: i32,
    }

    #[derive(Validate)]
    struct Body {
        #[validate(length(min = 1, message = "Vui lòng nhập tên"))]
        name: String,
        #[validate(nested)]
        header: Line,
        #[validate(nested)]
        lines: Vec<Line>,
    }

    fn line(notes: &str, count: i32) -> Line {
        Line {
            notes: notes.into(),
            count,
        }
    }

    #[test]
    fn nested_errors_keep_their_path() {
        let body = Body {
            name: String::new(),
            header: line("dài quá", 1),
            lines: vec![line("ok", 1), line("dài quá", 0)],
        };
        assert_eq!(
            fields_to_json(&body.validate().unwrap_err()),
            json!({
                "name": ["Vui lòng nhập tên"],
                "header.notes": ["Ghi chú tối đa 3 ký tự"],
                "lines[1].notes": ["Ghi chú tối đa 3 ký tự"],
                "lines[1].count": ["count không hợp lệ"],
            })
        );
    }
}
