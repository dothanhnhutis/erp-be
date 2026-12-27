use application::media::coa::MAX_COA_BYTES;
use axum::{
    Router,
    extract::{DefaultBodyLimit, FromRef},
    middleware::from_fn_with_state,
    routing::{get, post, put},
};

use crate::{
    handler::{
        quality::{
            batch_record::{
                add_batch_step_handler, approve_batch_record_handler, check_batch_step_handler,
                create_batch_record_handler, get_batch_record_handler, list_batch_records_handler,
                record_batch_step_handler, reject_batch_record_handler, remove_batch_step_handler,
                submit_batch_record_handler, update_batch_record_handler,
            },
            case::{
                ApiCase, approve_case_handler, cancel_case_handler, create_case_handler,
                get_case_handler, list_cases_handler, reject_case_handler, submit_case_handler,
                update_case_handler,
            },
            equipment::{
                add_equipment_log_handler, check_equipment_log_handler, create_equipment_handler,
                get_equipment_handler, list_equipment_handler, list_equipment_logs_handler,
                update_equipment_handler,
            },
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

pub fn create_batch_record_routes<S>() -> Router<S>
where
    S: Clone + Send + Sync + 'static,
    AppState: FromRef<S>,
{
    Router::new()
        .route(
            "/",
            get(list_batch_records_handler).post(create_batch_record_handler),
        )
        .route(
            "/{id}",
            get(get_batch_record_handler).put(update_batch_record_handler),
        )
        .route("/{id}/steps", post(add_batch_step_handler))
        .route(
            "/{id}/steps/{step_id}",
            put(record_batch_step_handler).delete(remove_batch_step_handler),
        )
        .route(
            "/{id}/steps/{step_id}/check",
            post(check_batch_step_handler),
        )
        .route("/{id}/submit", post(submit_batch_record_handler))
        .route("/{id}/approve", post(approve_batch_record_handler))
        .route("/{id}/reject", post(reject_batch_record_handler))
}

pub fn create_equipment_routes<S>() -> Router<S>
where
    S: Clone + Send + Sync + 'static,
    AppState: FromRef<S>,
{
    Router::new()
        .route(
            "/",
            get(list_equipment_handler).post(create_equipment_handler),
        )
        .route(
            "/{id}",
            get(get_equipment_handler).put(update_equipment_handler),
        )
        .route(
            "/{id}/logs",
            get(list_equipment_logs_handler).post(add_equipment_log_handler),
        )
        .route(
            "/{id}/logs/{log_id}/check",
            post(check_equipment_log_handler),
        )
}

pub fn create_case_routes<C, S>() -> Router<S>
where
    C: ApiCase,
    S: Clone + Send + Sync + 'static,
    AppState: FromRef<S>,
{
    Router::new()
        .route(
            "/",
            get(list_cases_handler::<C>).post(create_case_handler::<C>),
        )
        .route(
            "/{id}",
            get(get_case_handler::<C>).put(update_case_handler::<C>),
        )
        .route("/{id}/submit", post(submit_case_handler::<C>))
        .route("/{id}/approve", post(approve_case_handler::<C>))
        .route("/{id}/reject", post(reject_case_handler::<C>))
        .route("/{id}/cancel", post(cancel_case_handler::<C>))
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
