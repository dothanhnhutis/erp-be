use application::{
    authz::{Actor, Granted},
    dto::{
        lot_trace::{LotMovementsQuery, LotTraceQuery, MarketLotListQuery, MarketLotQuery},
        stock::{
            LotDatesRequest, LotDetailResponse, LotListQuery, LotQcRequest, MarketLotCodeRequest,
            RecordLotTestRequest, ReevaluateLotRequest, RetestDateRequest, UpdateLotRequest,
        },
    },
    media::coa::MAX_COA_BYTES,
    services::stock::{
        lot_reevaluation::REEVALUATION_FILE_TOO_LARGE, lot_test::TEST_FILE_TOO_LARGE,
    },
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

pub async fn list_lots_handler(
    State(state): State<AppState>,
    Require(granted): Require<StockView>,
    ValidQuery(query): ValidQuery<LotListQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.lot_service.list(granted, query).await?))
}

pub async fn get_lot_handler(
    State(state): State<AppState>,
    Require(granted): Require<StockView>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.lot_service.get(granted, id).await?))
}

pub async fn trace_lot_handler(
    State(state): State<AppState>,
    Require(granted): Require<StockView>,
    ValidPath(id): ValidPath<Uuid>,
    ValidQuery(query): ValidQuery<LotTraceQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.lot_service.trace(granted, id, query).await?))
}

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

pub async fn release_lot_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<LotQc>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<LotQcRequest>,
) -> Result<impl IntoResponse, ApiError> {
    qc(state, actor, granted, id, QcAction::Release, body).await
}

pub async fn reject_lot_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<LotQc>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<LotQcRequest>,
) -> Result<impl IntoResponse, ApiError> {
    qc(state, actor, granted, id, QcAction::Reject, body).await
}

pub async fn hold_lot_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<LotQc>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<LotQcRequest>,
) -> Result<impl IntoResponse, ApiError> {
    qc(state, actor, granted, id, QcAction::Hold, body).await
}

pub async fn retest_lot_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<LotQc>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<LotQcRequest>,
) -> Result<impl IntoResponse, ApiError> {
    qc(state, actor, granted, id, QcAction::Retest, body).await
}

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

pub async fn list_market_lots_handler(
    State(state): State<AppState>,
    Require(granted): Require<StockView>,
    ValidQuery(query): ValidQuery<MarketLotListQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.lot_service.market_lots(granted, query).await?))
}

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

pub async fn recall_lot_handler(
    State(state): State<AppState>,
    Require(granted): Require<StockView>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.lot_service.recall(granted, id).await?))
}

pub async fn recall_market_lot_handler(
    State(state): State<AppState>,
    Require(granted): Require<StockView>,
    ValidPath(code): ValidPath<String>,
    ValidQuery(query): ValidQuery<MarketLotQuery>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .lot_service
            .market_lot_recall(granted, &code, query)
            .await?,
    ))
}

const REEVALUATION_TEXT_BYTES: usize = 4 * 1024;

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

const TEST_TEXT_BYTES: usize = 4 * 1024;

pub async fn record_lot_test_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<LotQc>,
    ValidPath(id): ValidPath<Uuid>,
    mut multipart: Multipart,
) -> Result<impl IntoResponse, ApiError> {
    let upload = read_upload_with_text_limit(
        &mut multipart,
        MAX_COA_BYTES,
        TEST_FILE_TOO_LARGE,
        TEST_TEXT_BYTES,
    )
    .await?;
    let req: RecordLotTestRequest = upload.fields()?;
    req.validate()?;
    Ok(Json(
        state
            .lot_test_service
            .record(granted, &actor, id, upload.file_name, upload.bytes, req)
            .await?,
    ))
}

pub async fn download_lot_test_file_handler(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<StockView>,
    ValidPath((id, test_id)): ValidPath<(Uuid, Uuid)>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        state
            .lot_test_service
            .download_file(granted, &actor, id, test_id)
            .await?,
    ))
}
