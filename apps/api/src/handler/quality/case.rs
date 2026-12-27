use application::{
    dto::{
        production::ReasonRequest,
        quality::{RevisionRequest, case::UpdateCaseRequest},
    },
    services::quality::case::{CaseService, CaseSpec},
};
use axum::{Json, extract::State, http::StatusCode, response::IntoResponse};
use domain::{
    entities::quality::{
        complaint::Complaints, deviation::Deviations, document::ControlledDocuments,
        internal_audit::InternalAudits, training::Trainings,
    },
    permissions::{LotQc, StockView},
};
use infrastructure::repositories::quality::case::{PgCase, PgCaseRepo};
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

pub trait ApiCase: CaseSpec + PgCase {
    fn service(state: &AppState) -> &CaseService<Self, PgCaseRepo<Self>>
    where
        Self: Sized;
}

macro_rules! api_case {
    ($($case:ty => $service:ident),* $(,)?) => {
        $(
            impl ApiCase for $case {
                fn service(state: &AppState) -> &CaseService<Self, PgCaseRepo<Self>> {
                    &state.$service
                }
            }
        )*
    };
}

api_case! {
    Deviations => deviation_service,
    Complaints => complaint_service,
    ControlledDocuments => document_service,
    Trainings => training_service,
    InternalAudits => internal_audit_service,
}

pub async fn list_cases_handler<C: ApiCase>(
    State(state): State<AppState>,
    Require(granted): Require<StockView>,
    ValidQuery(query): ValidQuery<C::Query>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(C::service(&state).list(granted, query).await?))
}

pub async fn get_case_handler<C: ApiCase>(
    State(state): State<AppState>,
    Require(granted): Require<StockView>,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(C::service(&state).get(granted, id).await?))
}

pub async fn create_case_handler<C: ApiCase>(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    ValidatedBodyJson(body): ValidatedBodyJson<C::Request>,
) -> Result<impl IntoResponse, ApiError> {
    Ok((
        StatusCode::CREATED,
        Json(C::service(&state).create(&actor, body).await?),
    ))
}

pub async fn update_case_handler<C: ApiCase>(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<UpdateCaseRequest<C::Request>>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(C::service(&state).update(&actor, id, body).await?))
}

pub async fn submit_case_handler<C: ApiCase>(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    ValidPath(id): ValidPath<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(C::service(&state).submit(&actor, id).await?))
}

pub async fn approve_case_handler<C: ApiCase>(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<LotQc>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<RevisionRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        C::service(&state)
            .approve(granted, &actor, id, body)
            .await?,
    ))
}

pub async fn reject_case_handler<C: ApiCase>(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<LotQc>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<ReasonRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        C::service(&state).reject(granted, &actor, id, body).await?,
    ))
}

pub async fn cancel_case_handler<C: ApiCase>(
    State(state): State<AppState>,
    CurrentActor(actor): CurrentActor,
    Require(granted): Require<LotQc>,
    ValidPath(id): ValidPath<Uuid>,
    ValidatedBodyJson(body): ValidatedBodyJson<ReasonRequest>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(
        C::service(&state).cancel(granted, &actor, id, body).await?,
    ))
}
