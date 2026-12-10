//! Lô nội bộ: xem (quyền `STOCK_VIEW`), gắn / gỡ lô NCC (quyền `LOT_UPDATE`), duyệt / loại /
//! tạm giữ (quyền `LOT_QC`).

use application::{
    authz::{Actor, Granted},
    dto::{
        lot_trace::{LotMovementsQuery, LotTraceQuery, MarketLotListQuery, MarketLotQuery},
        stock::{
            LotDatesRequest, LotDetailResponse, LotListQuery, LotQcRequest, MarketLotCodeRequest,
            ReevaluateLotRequest, RetestDateRequest, UpdateLotRequest,
        },
    },
    media::coa::MAX_COA_BYTES,
    services::stock::lot_reevaluation::REEVALUATION_FILE_TOO_LARGE,
};
use axum::{
    Json,
    extract::{Multipart, State},
    response::IntoResponse,
};
use domain::{
    entities::stock::QcAction,
    permissions::{LotQc, LotUpdate, StockView},
};
use uuid::Uuid;
use validator::Validate;

use crate::{
    errors::ApiError,
    extractors::{
        path::ValidPath,
        permission::{CurrentActor, Require},
        query::ValidQuery,
        validate::ValidatedBodyJson,
    },
    handler::upload::read_upload_with_text_limit,
    state::AppState,
};

/// `GET /lots?page=&page_size=&q=&item_id=&status=&vendor_lot_id=&has_stock=&bin_type=&expired=&sort=`
pub async fn list_lots_handler(
    State(state): State<AppState>,
    Require(granted): Require<StockView>,
    ValidQuery(query): ValidQuery<LotListQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.lot_service.list(granted, query).await?))
}

/// `GET /lots/{id}` — lô + tồn theo vị trí (sổ của lô: `GET /stock/movements?lot_id=`).
pub async fn get_lot_handler(
    State(state): State<AppState>,
    Require(granted): Require<StockView>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.lot_service.get(granted, id).await?))
}

/// `GET /lots/{id}/trace?direction=backward|forward` — truy vết lô qua lệnh sản xuất.
/// Ngược: thành phẩm → lô nguyên liệu + nguồn nhập. Xuôi: nguyên liệu → lô thành phẩm + đã xuất
/// cho ai + tồn còn lại (thu hồi).
pub async fn trace_lot_handler(
    State(state): State<AppState>,
    Require(granted): Require<StockView>,
    ValidPath(id): ValidPath<Uuid>,
    ValidQuery(query): ValidQuery<LotTraceQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.lot_service.trace(granted, id, query).await?))
}

/// `GET /lots/{id}/movements?page=&page_size=` — thẻ kho của riêng lô (cũ trước, có tồn luỹ kế),
/// từ bút toán đầu tiên tới hôm nay.
pub async fn lot_movements_handler(
    State(state): State<AppState>,
    Require(granted): Require<StockView>,
    ValidPath(id): ValidPath<Uuid>,
    ValidQuery(query): ValidQuery<LotMovementsQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .stock_query_service
            .lot_movements(granted, id, query)
            .await?,
    ))
}

/// `PATCH /lots/{id}` `{"vendor_lot_id": "…" | null}` — lô đã qua QC chỉ gắn được lần đầu → 409.
pub async fn update_lot_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<LotUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<UpdateLotRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state.lot_service.update(granted, &actor, id, body).await?,
    ))
}

async fn qc(
    state: AppState,
    actor: Actor,
    granted: Granted<LotQc>,
    id: Uuid,
    action: QcAction,
    body: LotQcRequest,
) -> Result<Json<LotDetailResponse>, ApiError> {
    Ok(Json(
        state
            .lot_service
            .qc(granted, &actor, id, action, body)
            .await?,
    ))
}

/// `POST /lots/{id}/release` `{"notes": "…"?, "retest_date": "YYYY-MM-DD"?}` — chờ QC → đã
/// duyệt. Hàng quản lý theo lô phải có lô NCC kèm COA; lô hết hạn không duyệt được (409).
/// Ngày kiểm lại phải sau hôm nay; vắng = lô không có ngày kiểm lại.
pub async fn release_lot_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<LotQc>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<LotQcRequest>,
) -> Result<impl IntoResponse, ApiError> {
    qc(state, actor, granted, id, QcAction::Release, body).await
}

/// `POST /lots/{id}/reject` `{"notes": "lý do"}` — chờ QC / đã duyệt → không đạt.
pub async fn reject_lot_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<LotQc>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<LotQcRequest>,
) -> Result<impl IntoResponse, ApiError> {
    qc(state, actor, granted, id, QcAction::Reject, body).await
}

/// `POST /lots/{id}/hold` `{"notes": "lý do"}` — đã duyệt / không đạt → chờ QC (khiếu nại,
/// kiểm lại).
pub async fn hold_lot_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<LotQc>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<LotQcRequest>,
) -> Result<impl IntoResponse, ApiError> {
    qc(state, actor, granted, id, QcAction::Hold, body).await
}

/// `POST /lots/{id}/retest` `{"notes": "tuỳ chọn"}` — đã duyệt → chờ kiểm nghiệm lại (kiểm lại
/// định kỳ trước ngày kiểm lại; tới ngày thì worker tự chuyển). Lô bị khoá xuất SX / bán, nằm
/// nguyên vị trí; QC duyệt (kèm ngày kiểm lại mới) hoặc loại.
pub async fn retest_lot_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<LotQc>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<LotQcRequest>,
) -> Result<impl IntoResponse, ApiError> {
    qc(state, actor, granted, id, QcAction::Retest, body).await
}

/// `PUT /lots/{id}/dates` `{"mfg_date", "expiry_date" | null}` — sửa NSX / HSD của lô tự sản xuất.
pub async fn set_lot_dates_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<LotQc>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<LotDatesRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .lot_service
            .set_dates(granted, &actor, id, body)
            .await?,
    ))
}

/// `PUT /lots/{id}/market-lot-code` `{"market_lot_code": "..." | null}` — lô tự sản xuất, chưa
/// xuất bán.
pub async fn set_lot_market_lot_code_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<LotUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<MarketLotCodeRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .lot_service
            .set_market_lot_code(granted, &actor, id, body)
            .await?,
    ))
}

/// `PUT /lots/{id}/retest-date` `{"retest_date": "YYYY-MM-DD" | null}` — đặt / bỏ ngày kiểm lại
/// của lô đã duyệt (lô khác → 409).
pub async fn set_lot_retest_date_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<LotQc>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<RetestDateRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .lot_service
            .set_retest_date(granted, &actor, id, body)
            .await?,
    ))
}

/// `GET /market-lots?page=&page_size=&q=&item_id=&from=&to=` — số lô thị trường gom theo
/// (số, hàng): số mẻ, lượng sản xuất, tồn, đã bán, ngày sản xuất đầu / cuối.
pub async fn list_market_lots_handler(
    State(state): State<AppState>,
    Require(granted): Require<StockView>,
    ValidQuery(query): ValidQuery<MarketLotListQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.lot_service.market_lots(granted, query).await?))
}

/// `GET /market-lots/{code}?item_id=` — các mẻ (lô nội bộ) dùng số lô thị trường, truy ngược
/// nguồn (mẻ pha chế, nguyên liệu) và nơi đã xuất bán.
pub async fn get_market_lot_handler(
    State(state): State<AppState>,
    Require(granted): Require<StockView>,
    ValidPath(code): ValidPath<String>,
    ValidQuery(query): ValidQuery<MarketLotQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state.lot_service.market_lot(granted, &code, query).await?,
    ))
}

/// Field text của đánh giá lại: ghi chú 1000 ký tự tiếng Việt (tối đa 4 byte / ký tự).
const REEVALUATION_TEXT_BYTES: usize = 4 * 1024;

/// `POST /lots/{id}/reevaluations` — multipart: `file` (bằng chứng: PDF hoặc ảnh JPG / PNG /
/// WebP, tối đa 20 MB) + `method` (VENDOR_COA | IN_HOUSE | EXTERNAL_LAB), `lab_name?`,
/// `report_no?`, `tested_on`, `result` (PASS | FAIL), `new_expiry_date?`, `new_retest_date?`,
/// `notes?`, `also_lot_ids?` (id cách nhau bằng dấu phẩy) → chi tiết lô sau khi chốt.
pub async fn reevaluate_lot_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<LotQc>,
    ValidPath(id): ValidPath<Uuid>,
    mut multipart: Multipart,
) -> Result<impl IntoResponse, ApiError> {
    let upload = read_upload_with_text_limit(
        &mut multipart,
        MAX_COA_BYTES,
        REEVALUATION_FILE_TOO_LARGE,
        REEVALUATION_TEXT_BYTES,
    )
    .await?;
    let req: ReevaluateLotRequest = upload.fields()?;
    req.validate()?;
    Ok(Json(
        state
            .lot_reevaluation_service
            .reevaluate(granted, &actor, id, upload.file_name, upload.bytes, req)
            .await?,
    ))
}

/// `GET /lots/{id}/reevaluations/{reevaluation_id}/file` → `{url, expires_at}`: link tải 5 phút.
pub async fn download_reevaluation_file_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<StockView>,
    ValidPath((id, reevaluation_id)): ValidPath<(Uuid, Uuid)>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .lot_reevaluation_service
            .download_file(granted, &actor, id, reevaluation_id)
            .await?,
    ))
}
