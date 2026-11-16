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
use validator::ValidationErrors;

#[derive(Debug, Error)]
pub enum ApiError {
    #[error(transparent)]
    JsonRejection(#[from] JsonRejection), // input: body hỏng / sai content-type / sai kiểu

    #[error(transparent)]
    PathRejection(#[from] PathRejection), // input: tham số path sai kiểu (vd id không phải UUID)

    #[error(transparent)]
    QueryRejection(#[from] QueryRejection), // input: query string sai kiểu (vd page=abc)

    #[error(transparent)]
    MultipartRejection(#[from] MultipartRejection), // input: không phải multipart/form-data

    #[error(transparent)]
    Multipart(#[from] MultipartError), // input: body multipart hỏng / vượt giới hạn (413)

    #[error(transparent)]
    Validation(#[from] ValidationErrors),

    #[error(transparent)]
    Domain(#[from] AppError), // nghiệp vụ bubble từ use case lên // input: fail rule validator (email, length...)
}

impl From<DomainError> for ApiError {
    fn from(e: DomainError) -> Self {
        ApiError::Domain(AppError::from(e))
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        match self {
            // JsonRejection tự biết status: 400 syntax / 415 content-type / 422 sai kiểu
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
            // field-level errors → FE map được vào từng input (kiểu Zod)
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
    let map: serde_json::Map<_, _> = errors
        .field_errors()
        .iter()
        .map(|(field, errs)| {
            let msgs: Vec<String> = errs
                .iter()
                .map(|e| {
                    e.message
                        .as_ref()
                        .map(|m| m.to_string())
                        .unwrap_or_else(|| format!("{field} không hợp lệ"))
                })
                .collect();
            (field.to_string(), json!(msgs))
        })
        .collect();
    json!(map)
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
        AppError::NotFound(msg) => (StatusCode::NOT_FOUND, msg),
        AppError::Validation(msg) => (StatusCode::UNPROCESSABLE_ENTITY, msg),
        AppError::Unauthorized(msg) => (StatusCode::UNAUTHORIZED, msg),
        AppError::Internal(msg) => {
            tracing::error!("Internal error: {msg}"); // log đầy đủ phía server
            (StatusCode::INTERNAL_SERVER_ERROR, "Lỗi hệ thống".to_owned()) // client nhận câu chung
        }
        AppError::Forbidden(msg) => (StatusCode::FORBIDDEN, msg),

        AppError::Conflict(msg) => (StatusCode::CONFLICT, msg),
    };
    (status, Json(json!({ "error": msg }))).into_response()
}
