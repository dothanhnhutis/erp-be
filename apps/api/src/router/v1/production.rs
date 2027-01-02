use axum::{
    Router,
    extract::FromRef,
    middleware::from_fn_with_state,
    routing::{delete, get, post, put},
};

use crate::{
    handler::production::{
        bom::{
            approve_bom_handler, copy_bom_handler, create_bom_handler, delete_bom_handler,
            get_bom_handler, list_boms_handler, obsolete_bom_handler, reject_bom_handler,
            replace_bom_content_handler, submit_bom_handler, update_bom_handler,
        },
        dossier::{download_dossier_handler, get_dossier_handler},
        order::{
            cancel_production_order_handler, cancel_production_return_handler,
            complete_production_order_handler, create_production_order_handler,
            create_production_return_handler, delete_production_order_handler,
            get_production_order_handler, list_production_orders_handler,
            production_order_completion_defaults_handler, production_order_materials_handler,
            release_production_order_handler, reserve_production_order_handler,
            unreserve_production_order_handler, update_production_order_handler,
        },
        plan::{
            cancel_production_plan_handler, confirm_production_plan_handler,
            create_plan_purchase_orders_handler, create_production_plan_handler,
            delete_production_plan_handler, export_production_plan_handler,
            get_production_plan_handler, list_production_plans_handler,
            production_plan_requirements_handler, update_production_plan_handler,
        },
        weighing::{
            abort_production_order_handler, add_weighing_handler, close_weighing_handler,
            get_weighing_handler, undo_weighing_handler,
        },
    },
    middlewares::route_limit::{RouteLimit, policy, route_limit},
    state::AppState,
};

pub fn create_bom_routes<S>() -> Router<S>
where
    S: Clone + Send + Sync + 'static,
    AppState: FromRef<S>,
{
    Router::new()
        .route("/", get(list_boms_handler).post(create_bom_handler))
        .route(
            "/{id}",
            get(get_bom_handler)
                .patch(update_bom_handler)
                .delete(delete_bom_handler),
        )
        .route("/{id}/content", put(replace_bom_content_handler))
        .route("/{id}/submit", post(submit_bom_handler))
        .route("/{id}/approve", post(approve_bom_handler))
        .route("/{id}/reject", post(reject_bom_handler))
        .route("/{id}/obsolete", post(obsolete_bom_handler))
        .route("/{id}/copy", post(copy_bom_handler))
}

pub fn create_production_plan_routes<S>() -> Router<S>
where
    S: Clone + Send + Sync + 'static,
    AppState: FromRef<S>,
{
    Router::new()
        .route(
            "/",
            get(list_production_plans_handler).post(create_production_plan_handler),
        )
        .route(
            "/{id}",
            get(get_production_plan_handler)
                .put(update_production_plan_handler)
                .delete(delete_production_plan_handler),
        )
        .route(
            "/{id}/requirements",
            get(production_plan_requirements_handler),
        )
        .route("/{id}/export", get(export_production_plan_handler))
        .route("/{id}/confirm", post(confirm_production_plan_handler))
        .route("/{id}/cancel", post(cancel_production_plan_handler))
        .route(
            "/{id}/purchase-orders",
            post(create_plan_purchase_orders_handler),
        )
}

pub fn create_production_order_routes<S>(state: AppState) -> Router<S>
where
    S: Clone + Send + Sync + 'static,
    AppState: FromRef<S>,
{
    let download_limit = from_fn_with_state(
        RouteLimit::new(state, &policy::DOSSIER_DOWNLOAD),
        route_limit,
    );
    Router::new()
        .route(
            "/",
            get(list_production_orders_handler).post(create_production_order_handler),
        )
        .route(
            "/{id}",
            get(get_production_order_handler)
                .patch(update_production_order_handler)
                .delete(delete_production_order_handler),
        )
        .route("/{id}/materials", get(production_order_materials_handler))
        .route("/{id}/dossier", get(get_dossier_handler))
        .route(
            "/{id}/dossier/download",
            get(download_dossier_handler).layer(download_limit),
        )
        .route("/{id}/release", post(release_production_order_handler))
        .route("/{id}/reservations", post(reserve_production_order_handler))
        .route(
            "/{id}/reservations/{reservation_id}",
            delete(unreserve_production_order_handler),
        )
        .route("/{id}/returns", post(create_production_return_handler))
        .route(
            "/{id}/returns/{return_id}/cancel",
            post(cancel_production_return_handler),
        )
        .route(
            "/{id}/completion-defaults",
            get(production_order_completion_defaults_handler),
        )
        .route("/{id}/complete", post(complete_production_order_handler))
        .route("/{id}/cancel", post(cancel_production_order_handler))
        .route("/{id}/weighing", get(get_weighing_handler))
        .route("/{id}/weighing/lines", post(add_weighing_handler))
        .route(
            "/{id}/weighing/lines/{line_id}",
            delete(undo_weighing_handler),
        )
        .route("/{id}/weighing/close", post(close_weighing_handler))
        .route("/{id}/abort", post(abort_production_order_handler))
}
