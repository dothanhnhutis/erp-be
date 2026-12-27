use application::media::coa::MAX_COA_BYTES;
use axum::{
    Router,
    extract::{DefaultBodyLimit, FromRef},
    middleware::from_fn_with_state,
    routing::{get, post},
};

use crate::{
    handler::{
        quality::{
            file::{
                attach_quality_file_handler, download_quality_file_handler,
                list_quality_files_handler,
            },
            spec::{
                approve_item_spec_handler, copy_item_spec_handler, create_item_spec_handler,
                delete_item_spec_handler, get_item_spec_handler, list_item_specs_handler,
                obsolete_item_spec_handler, reject_item_spec_handler, submit_item_spec_handler,
                update_item_spec_handler,
            },
            test_report::{
                approve_test_report_handler, cancel_test_report_handler,
                create_test_report_handler, get_test_report_handler, list_test_reports_handler,
                reject_test_report_handler, submit_test_report_handler, update_test_report_handler,
            },
        },
        upload::MULTIPART_OVERHEAD,
    },
    middlewares::route_limit::{RouteLimit, policy, route_limit},
    state::AppState,
};

pub fn create_item_spec_routes<S>() -> Router<S>
where
    S: Clone + Send + Sync + 'static,
    AppState: FromRef<S>,
{
    Router::new()
        .route(
            "/",
            get(list_item_specs_handler).post(create_item_spec_handler),
        )
        .route(
            "/{id}",
            get(get_item_spec_handler)
                .put(update_item_spec_handler)
                .delete(delete_item_spec_handler),
        )
        .route("/{id}/copy", post(copy_item_spec_handler))
        .route("/{id}/submit", post(submit_item_spec_handler))
        .route("/{id}/approve", post(approve_item_spec_handler))
        .route("/{id}/reject", post(reject_item_spec_handler))
        .route("/{id}/obsolete", post(obsolete_item_spec_handler))
}

pub fn create_test_report_routes<S>() -> Router<S>
where
    S: Clone + Send + Sync + 'static,
    AppState: FromRef<S>,
{
    Router::new()
        .route(
            "/",
            get(list_test_reports_handler).post(create_test_report_handler),
        )
        .route(
            "/{id}",
            get(get_test_report_handler).put(update_test_report_handler),
        )
        .route("/{id}/submit", post(submit_test_report_handler))
        .route("/{id}/approve", post(approve_test_report_handler))
        .route("/{id}/reject", post(reject_test_report_handler))
        .route("/{id}/cancel", post(cancel_test_report_handler))
}

pub fn create_quality_file_routes<S>(state: AppState) -> Router<S>
where
    S: Clone + Send + Sync + 'static,
    AppState: FromRef<S>,
{
    let upload_limit = from_fn_with_state(RouteLimit::new(state, &policy::COA_UPLOAD), route_limit);
    Router::new()
        .route(
            "/{doc}/{id}",
            get(list_quality_files_handler).merge(
                post(attach_quality_file_handler)
                    .layer(DefaultBodyLimit::max(MAX_COA_BYTES + MULTIPART_OVERHEAD))
                    .layer(upload_limit),
            ),
        )
        .route("/{doc}/{id}/{file_id}", get(download_quality_file_handler))
}
