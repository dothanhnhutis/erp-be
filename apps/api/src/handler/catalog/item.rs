//! Hàng hoá + quy đổi. Thứ tự extractor: `Require<P>` trước path/query/body → thiếu quyền nhận 403 trước 400/422.

use application::dto::item::{
    CreateItemRequest, ItemListQuery, PutConversionRequest, UpdateItemRequest,
};
use axum::{Json, extract::State, http::StatusCode, response::IntoResponse};
use domain::permissions::{ItemCreate, ItemDelete, ItemUpdate, ItemView};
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

/// `GET /items?page=&page_size=&q=&item_type=&base_uom_id=&is_lot_managed=&requires_qc=&is_stock_tracked=&is_active=&sort=`
pub async fn list_items_handler(
    State(state): State<AppState>,
    Require(granted): Require<ItemView>,
    ValidQuery(query): ValidQuery<ItemListQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.item_service.list(granted, query).await?))
}

/// `GET /items/{id}` — kèm `units`: mọi đơn vị nhập số lượng được, với hệ số về đơn vị chính.
pub async fn get_item_handler(
    State(state): State<AppState>,
    Require(granted): Require<ItemView>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.item_service.get(granted, id).await?))
}

/// `POST /items` → 201. Đơn vị chính không tồn tại → 422; đang tắt → 409.
/// `is_stock_tracked: false` (vd nước RO tự sản xuất): không lô, không kiểm nhập, không mua; không
/// đổi được sau khi tạo.
pub async fn create_item_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<ItemCreate>,
    ValidatedBodyJson(body): ValidatedBodyJson<CreateItemRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let created = state.item_service.create(granted, &actor, body).await?;
    Ok((StatusCode::CREATED, Json(created)))
}

/// `PATCH /items/{id}` — `{code?, name?, alias?, item_type?, is_lot_managed?, requires_qc?,
/// is_active?}`. Không đổi được đơn vị chính và `is_stock_tracked`; bật lô / kiểm nhập cho hàng
/// không quản lý tồn kho → 422.
pub async fn update_item_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<ItemUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<UpdateItemRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state.item_service.update(granted, &actor, id, body).await?,
    ))
}

/// `DELETE /items/{id}` — xoá thật kèm quy đổi → 204; đã được sử dụng → 409.
pub async fn delete_item_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<ItemDelete>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    state.item_service.delete(granted, &actor, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `PUT /items/{id}/conversions/{uom_id}` — `{factor_to_base}`: thêm → 201, sửa hệ số → 200.
/// Đơn vị cùng nhóm với đơn vị chính (tự quy đổi) / chính là đơn vị chính → 422.
pub async fn put_conversion_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<ItemUpdate>,
    ValidPath((item_id, uom_id)): ValidPath<(Uuid, Uuid)>,
    ValidatedBodyJson(body): ValidatedBodyJson<PutConversionRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let (conversion, created) = state
        .item_service
        .put_conversion(granted, &actor, item_id, uom_id, body)
        .await?;
    let status = if created {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    Ok((status, Json(conversion)))
}

/// `DELETE /items/{id}/conversions/{uom_id}` → 204.
pub async fn delete_conversion_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<ItemUpdate>,
    ValidPath((item_id, uom_id)): ValidPath<(Uuid, Uuid)>,
) -> Result<impl IntoResponse, ApiError> {
    state
        .item_service
        .delete_conversion(granted, &actor, item_id, uom_id)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}
