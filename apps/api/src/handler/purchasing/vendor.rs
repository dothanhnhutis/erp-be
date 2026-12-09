//! Nhà cung cấp + danh sách hàng. Thứ tự extractor: `Require<P>` trước path/query/body → thiếu
//! quyền nhận 403 trước 400/422.

use application::dto::purchasing::{
    CreateVendorRequest, PutVendorItemRequest, UpdateVendorRequest, VendorItemListQuery,
    VendorListQuery,
};
use axum::{Json, extract::State, http::StatusCode, response::IntoResponse};
use domain::permissions::{VendorCreate, VendorDelete, VendorUpdate, VendorView};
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

/// `GET /vendors?page=&page_size=&q=&is_active=&item_id=&sort=`
pub async fn list_vendors_handler(
    State(state): State<AppState>,
    Require(granted): Require<VendorView>,
    ValidQuery(query): ValidQuery<VendorListQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.vendor_service.list(granted, query).await?))
}

/// `GET /vendors/{id}`
pub async fn get_vendor_handler(
    State(state): State<AppState>,
    Require(granted): Require<VendorView>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.vendor_service.get(granted, id).await?))
}

/// `POST /vendors` → 201. Mã trùng → 409.
pub async fn create_vendor_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<VendorCreate>,
    ValidatedBodyJson(body): ValidatedBodyJson<CreateVendorRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let created = state.vendor_service.create(granted, &actor, body).await?;
    Ok((StatusCode::CREATED, Json(created)))
}

/// `PATCH /vendors/{id}` — `{code?, name?, alias?, tax_code?, address?, phone?, email?, notes?,
/// is_active?}`; văn bản `""` = xoá giá trị.
pub async fn update_vendor_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<VendorUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<UpdateVendorRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .vendor_service
            .update(granted, &actor, id, body)
            .await?,
    ))
}

/// `DELETE /vendors/{id}` — xoá thật kèm danh sách hàng → 204; đã có phiếu mua hàng → 409.
pub async fn delete_vendor_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<VendorDelete>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    state.vendor_service.delete(granted, &actor, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /vendors/{id}/items?page=&page_size=&q=&is_active=` — sắp theo mã hàng.
pub async fn list_vendor_items_handler(
    State(state): State<AppState>,
    Require(granted): Require<VendorView>,
    ValidPath(id): ValidPath<Uuid>,
    ValidQuery(query): ValidQuery<VendorItemListQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state.vendor_service.list_items(granted, id, query).await?,
    ))
}

/// `PUT /vendors/{id}/items/{item_id}` — `{vendor_item_code?, vendor_item_name?}`.
/// Thêm → 201, đã có → 200 (thay mã / tên của NCC). Thêm hàng đang tắt / mã NCC trùng → 409.
pub async fn put_vendor_item_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<VendorUpdate>,
    ValidPath((vendor_id, item_id)): ValidPath<(Uuid, Uuid)>,
    ValidatedBodyJson(body): ValidatedBodyJson<PutVendorItemRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let (record, created) = state
        .vendor_service
        .put_item(granted, &actor, vendor_id, item_id, body)
        .await?;
    let status = if created {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    Ok((status, Json(record)))
}

/// `DELETE /vendors/{id}/items/{item_id}` → 204.
pub async fn delete_vendor_item_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<VendorUpdate>,
    ValidPath((vendor_id, item_id)): ValidPath<(Uuid, Uuid)>,
) -> Result<impl IntoResponse, ApiError> {
    state
        .vendor_service
        .delete_item(granted, &actor, vendor_id, item_id)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}
