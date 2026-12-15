use application::dto::package::{PrintLabelsRequest, ReplacePackagesRequest};
use axum::{Json, extract::State, response::IntoResponse};
use domain::permissions::{LabelPrint, LotUpdate, StockView};
use uuid::Uuid;

use crate::{
    errors::ApiError,
    extractors::{
        path::ValidPath,
        permission::{CurrentActor, Require},
        validate::ValidatedBodyJson,
    },
    state::AppState,
};

pub async fn list_lot_packages_handler(
    State(state): State<AppState>,
    Require(granted): Require<StockView>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.package_service.list(granted, id).await?))
}

pub async fn replace_lot_packages_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<LotUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<ReplacePackagesRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .package_service
            .replace(granted, &actor, id, body)
            .await?,
    ))
}

pub async fn scan_package_handler(
    State(state): State<AppState>,
    Require(granted): Require<StockView>,
    ValidPath(code): ValidPath<String>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.package_service.scan(granted, &code).await?))
}

pub async fn resolve_scan_handler(
    State(state): State<AppState>,
    Require(granted): Require<StockView>,
    ValidPath(code): ValidPath<String>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.package_service.resolve(granted, &code).await?))
}

pub async fn print_labels_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<LabelPrint>,
    ValidatedBodyJson(body): ValidatedBodyJson<PrintLabelsRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state.package_service.print(granted, &actor, body).await?,
    ))
}
