//! Thùng của lô + quét mã thùng + in nhãn. Thứ tự extractor: `Require<P>` trước path / body →
//! thiếu quyền nhận 403 trước 400 / 422.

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

/// `GET /lots/{id}/packages` — mọi thùng của lô (kể cả đã huỷ) theo STT, kèm số lần in.
pub async fn list_lot_packages_handler(
    State(state): State<AppState>,
    Require(granted): Require<StockView>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.package_service.list(granted, id).await?))
}

/// `PUT /lots/{id}/packages` — `{"count": n}` hoặc `{"quantities": ["25", "25", "50"]}`; chỉ
/// trước lần in nhãn thùng đầu tiên (sau đó → 409).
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

/// `GET /packages/{code}` — quét mã thùng: thùng + lô (hàng, lô NCC, hạn, QC, tồn theo vị trí).
pub async fn scan_package_handler(
    State(state): State<AppState>,
    Require(granted): Require<StockView>,
    ValidPath(code): ValidPath<String>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.package_service.scan(granted, &code).await?))
}

/// `GET /scan/{code}` — quét mã bất kỳ trên nhãn (thùng, lô, vị trí `kho/khu/vị trí`, mã hàng);
/// `/` trong mã gửi dạng `%2F`. Không khớp → 404 "Không nhận ra mã …".
pub async fn resolve_scan_handler(
    State(state): State<AppState>,
    Require(granted): Require<StockView>,
    ValidPath(code): ValidPath<String>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.package_service.resolve(granted, &code).await?))
}

/// `POST /labels/print` — `{kind: PACKAGE | LOT_STATUS | BIN, ids, copies?, reason?}`: ghi nhật
/// ký in, trả dữ liệu nhãn theo thứ tự `ids`. Nhãn đã in mà thiếu lý do → 422.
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
