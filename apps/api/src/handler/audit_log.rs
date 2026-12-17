use application::dto::audit_log::{AuditLogKeyQuery, AuditLogListQuery};
use axum::{Json, extract::State, response::IntoResponse};
use domain::permissions::AuditLogView;
use uuid::Uuid;

use crate::{
    errors::ApiError,
    extractors::{path::ValidPath, permission::Require, query::ValidQuery},
    state::AppState,
};

pub async fn list_audit_logs_handler(
    State(state): State<AppState>,
    Require(granted): Require<AuditLogView>,
    ValidQuery(query): ValidQuery<AuditLogListQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.audit_log_service.list(granted, query).await?))
}

pub async fn list_audit_tables_handler(
    State(state): State<AppState>,
    Require(granted): Require<AuditLogView>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.audit_log_service.tables(granted)))
}

pub async fn get_audit_log_handler(
    State(state): State<AppState>,
    Require(granted): Require<AuditLogView>,
    ValidPath(id): ValidPath<Uuid>,
    ValidQuery(key): ValidQuery<AuditLogKeyQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .audit_log_service
            .get(granted, id, key.changed_at)
            .await?,
    ))
}
