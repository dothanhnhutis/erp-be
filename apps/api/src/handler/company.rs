use axum::{Json, extract::State, response::IntoResponse};

use crate::{errors::ApiError, extractors::permission::CurrentActor, state::AppState};

pub async fn get_company_handler(
    State(state): State<AppState>,
    CurrentActor(_): CurrentActor,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.company.as_ref().clone()))
}
