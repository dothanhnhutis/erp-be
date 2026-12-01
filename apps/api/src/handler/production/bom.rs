//! Công thức (BOM). Thứ tự extractor: `Require<P>` trước path/query/body → thiếu quyền nhận 403
//! trước 400/422.

use application::dto::production::{
    BomContentRequest, BomListQuery, CopyBomRequest, CreateBomRequest, ReasonRequest,
    UpdateBomRequest,
};
use axum::{Json, extract::State, http::StatusCode, response::IntoResponse};
use domain::permissions::{BomApprove, BomCreate, BomDelete, BomUpdate, BomView};
use uuid::Uuid;

use crate::{
    errors::ApiError,
    extractors::{
        path::ValidPath,
        permission::{CurrentActor, Require},
        query::ValidQuery,
        validate::ValidatedBodyJson,
    },
    state::AppState,
};

/// `GET /boms?page=&page_size=&q=&item_id=&component_item_id=&production_type=&status=&submitted=&effective_on=&sort=`
pub async fn list_boms_handler(
    State(state): State<AppState>,
    Require(granted): Require<BomView>,
    ValidQuery(query): ValidQuery<BomListQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.bom_service.list(granted, query).await?))
}

/// `GET /boms/{id}` — đầu công thức + pha + dòng.
pub async fn get_bom_handler(
    State(state): State<AppState>,
    Require(granted): Require<BomView>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.bom_service.get(granted, id).await?))
}

/// `POST /boms` → 201 (nháp). Nội dung sai luật pha / thành phần → 422 liệt kê từng lỗi.
pub async fn create_bom_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<BomCreate>,
    ValidatedBodyJson(body): ValidatedBodyJson<CreateBomRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let created = state.bom_service.create(granted, &actor, body).await?;
    Ok((StatusCode::CREATED, Json(created)))
}

/// `PATCH /boms/{id}` — chỉ nháp.
pub async fn update_bom_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<BomUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<UpdateBomRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state.bom_service.update(granted, &actor, id, body).await?,
    ))
}

/// `PUT /boms/{id}/content` — chỉ nháp: thay toàn bộ pha + dòng.
pub async fn replace_bom_content_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<BomUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<BomContentRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .bom_service
            .replace_content(granted, &actor, id, body)
            .await?,
    ))
}

/// `DELETE /boms/{id}` — chỉ nháp → 204.
pub async fn delete_bom_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<BomDelete>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    state.bom_service.delete(granted, &actor, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /boms/{id}/submit` — gửi duyệt (thông báo người có quyền duyệt).
pub async fn submit_bom_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<BomUpdate>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.bom_service.submit(granted, &actor, id).await?))
}

/// `POST /boms/{id}/approve` — người duyệt khác người lập; cắt hiệu lực bản đang dùng trước.
pub async fn approve_bom_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<BomApprove>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.bom_service.approve(granted, &actor, id).await?))
}

/// `POST /boms/{id}/reject {reason}` — trả lại nháp đã gửi.
pub async fn reject_bom_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<BomApprove>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<ReasonRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state.bom_service.reject(granted, &actor, id, body).await?,
    ))
}

/// `POST /boms/{id}/obsolete` — ngưng công thức đang dùng.
pub async fn obsolete_bom_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<BomApprove>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.bom_service.obsolete(granted, &actor, id).await?))
}

/// `POST /boms/{id}/copy {effective_from}` → 201: version mới (nháp) cùng nội dung.
pub async fn copy_bom_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<BomCreate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<CopyBomRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let created = state.bom_service.copy(granted, &actor, id, body).await?;
    Ok((StatusCode::CREATED, Json(created)))
}
