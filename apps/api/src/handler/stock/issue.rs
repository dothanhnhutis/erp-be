//! Phiếu xuất kho + dòng + gợi ý lô. Thứ tự extractor: `Require<P>` trước path/query/body →
//! thiếu quyền nhận 403 trước 400/422.

use application::dto::{
    stock::CancelStockDocRequest,
    stock_issue::{
        AddIssueLinesRequest, CreateStockIssueRequest, IssueLineRequest, PickSuggestionRequest,
        StockIssueListQuery, UpdateIssueLineRequest, UpdateStockIssueRequest,
        WeighIssueLineRequest,
    },
};
use axum::{Json, extract::State, http::StatusCode, response::IntoResponse};
use domain::permissions::{
    StockIssueCreate, StockIssueDelete, StockIssuePost, StockIssueUpdate, StockIssueView,
    StockIssueWeigh, StockView,
};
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

/// `GET /stock-issues?page=&page_size=&q=&status=&issue_type=&vendor_id=&production_order_id=&item_id=&lot_id=&location_id=&date_from=&date_to=&sort=`
pub async fn list_stock_issues_handler(
    State(state): State<AppState>,
    Require(granted): Require<StockIssueView>,
    ValidQuery(query): ValidQuery<StockIssueListQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.stock_issue_service.list(granted, query).await?))
}

/// `GET /stock-issues/{id}` — phần đầu phiếu + các dòng.
pub async fn get_stock_issue_handler(
    State(state): State<AppState>,
    Require(granted): Require<StockIssueView>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.stock_issue_service.get(granted, id).await?))
}

/// `POST /stock-issues` → 201. Dòng sai (lô không được xuất, thiếu tồn…) → 422 liệt kê từng dòng.
pub async fn create_stock_issue_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<StockIssueCreate>,
    ValidatedBodyJson(body): ValidatedBodyJson<CreateStockIssueRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let created = state
        .stock_issue_service
        .create(granted, &actor, body)
        .await?;
    Ok((StatusCode::CREATED, Json(created)))
}

/// `PATCH /stock-issues/{id}` — chỉ phiếu nháp (khác → 409).
pub async fn update_stock_issue_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<StockIssueUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<UpdateStockIssueRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .stock_issue_service
            .update(granted, &actor, id, body)
            .await?,
    ))
}

/// `DELETE /stock-issues/{id}` — chỉ phiếu nháp → 204.
pub async fn delete_stock_issue_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<StockIssueDelete>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    state
        .stock_issue_service
        .delete(granted, &actor, id)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /stock-issues/{id}/lines` → 201 (chi tiết phiếu; một dòng gửi lên có thể thành nhiều
/// dòng theo lô).
pub async fn add_stock_issue_line_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<StockIssueUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<IssueLineRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let detail = state
        .stock_issue_service
        .add_line(granted, &actor, id, body)
        .await?;
    Ok((StatusCode::CREATED, Json(detail)))
}

/// `POST /stock-issues/{id}/lines/bulk` → 201 + chi tiết phiếu. Một dòng sai → 422, không thêm gì.
pub async fn add_stock_issue_lines_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<StockIssueUpdate>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<AddIssueLinesRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let detail = state
        .stock_issue_service
        .add_lines(granted, &actor, id, body)
        .await?;
    Ok((StatusCode::CREATED, Json(detail)))
}

/// `POST /stock-issues/{id}/lines/{line_id}/weigh` `{"qty"}` — người cân nhập số cân thực tế.
pub async fn weigh_stock_issue_line_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<StockIssueWeigh>,
    ValidPath((id, line_id)): ValidPath<(Uuid, Uuid)>,
    ValidatedBodyJson(body): ValidatedBodyJson<WeighIssueLineRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .stock_issue_service
            .weigh_line(granted, &actor, id, line_id, body)
            .await?,
    ))
}

/// `PATCH /stock-issues/{id}/lines/{line_id}` → chi tiết phiếu.
pub async fn update_stock_issue_line_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<StockIssueUpdate>,
    ValidPath((id, line_id)): ValidPath<(Uuid, Uuid)>,
    ValidatedBodyJson(body): ValidatedBodyJson<UpdateIssueLineRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .stock_issue_service
            .update_line(granted, &actor, id, line_id, body)
            .await?,
    ))
}

/// `DELETE /stock-issues/{id}/lines/{line_id}` → 204.
pub async fn delete_stock_issue_line_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<StockIssueUpdate>,
    ValidPath((id, line_id)): ValidPath<(Uuid, Uuid)>,
) -> Result<impl IntoResponse, ApiError> {
    state
        .stock_issue_service
        .delete_line(granted, &actor, id, line_id)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /stock-issues/{id}/lines/{line_id}/verify` — người kiểm cân xác nhận dòng (phiếu nháp;
/// khác người lập phiếu → không thì 422). Sửa dòng sau đó phải kiểm lại.
pub async fn verify_stock_issue_line_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<StockIssueWeigh>,
    ValidPath((id, line_id)): ValidPath<(Uuid, Uuid)>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .stock_issue_service
            .verify_line(granted, &actor, id, line_id)
            .await?,
    ))
}

/// `POST /stock-issues/{id}/post` — DRAFT → POSTED (trừ tồn). Lô / vị trí không còn hợp luật →
/// 422; không đủ tồn → 409.
pub async fn post_stock_issue_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<StockIssuePost>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state.stock_issue_service.post(granted, &actor, id).await?,
    ))
}

/// `POST /stock-issues/{id}/cancel` — `{reason}`; POSTED → CANCELLED (hàng về lại lô + vị trí).
pub async fn cancel_stock_issue_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<StockIssuePost>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<CancelStockDocRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .stock_issue_service
            .cancel(granted, &actor, id, body)
            .await?,
    ))
}

/// `POST /stock/pick-suggestions` — `{issue_type, issued_at?, lines}`: gợi ý lô FEFO cho từng
/// dòng, không ghi gì.
pub async fn pick_suggestions_handler(
    State(state): State<AppState>,
    Require(granted): Require<StockView>,
    ValidatedBodyJson(body): ValidatedBodyJson<PickSuggestionRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state.stock_issue_service.suggest(granted, body).await?,
    ))
}
