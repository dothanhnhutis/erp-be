use application::media::{coa::MAX_COA_BYTES, xml::MAX_XML_BYTES};
use axum::{
    Router,
    extract::{DefaultBodyLimit, FromRef},
    middleware::from_fn_with_state,
    routing::{get, patch, post, put},
};

use crate::{
    handler::purchasing::{
        item_price::{
            export_item_prices_handler, item_price_history_handler, last_order_price_handler,
            list_item_prices_handler,
        },
        purchase_order::{
            add_purchase_order_line_handler, cancel_purchase_order_handler,
            close_purchase_order_handler, confirm_purchase_order_handler,
            create_purchase_order_handler, delete_purchase_order_handler,
            delete_purchase_order_line_handler, export_purchase_orders_handler,
            get_purchase_order_handler, list_purchase_orders_handler,
            reopen_purchase_order_handler, reorder_purchase_order_lines_handler,
            update_purchase_order_handler, update_purchase_order_line_handler,
        },
        vendor::{
            create_vendor_handler, delete_vendor_handler, delete_vendor_item_handler,
            get_vendor_handler, list_vendor_items_handler, list_vendors_handler,
            put_vendor_item_handler, update_vendor_handler,
        },
        vendor_invoice::{
            add_vendor_invoice_line_handler, apply_vendor_invoice_xml_handler,
            approve_vendor_invoice_handler, cancel_vendor_invoice_handler,
            create_vendor_invoice_handler, delete_vendor_invoice_handler,
            delete_vendor_invoice_line_handler, download_vendor_invoice_file_handler,
            download_vendor_invoice_xml_handler, get_cost_adjustment_handler,
            get_vendor_invoice_handler, list_cost_adjustments_handler,
            list_vendor_invoices_handler, match_vendor_invoice_handler,
            post_vendor_invoice_handler, reject_vendor_invoice_handler,
            remove_vendor_invoice_file_handler, remove_vendor_invoice_xml_handler,
            reorder_vendor_invoice_lines_handler, update_vendor_invoice_handler,
            update_vendor_invoice_line_handler, upload_vendor_invoice_file_handler,
            upload_vendor_invoice_xml_handler,
        },
        vendor_payment::{
            add_payment_allocations_handler, approve_vendor_payment_handler,
            cancel_vendor_payment_handler, create_vendor_payment_handler,
            delete_vendor_payment_handler, export_payable_invoices_handler,
            export_payable_summary_handler, get_vendor_payment_handler, invoice_payments_handler,
            list_vendor_payments_handler, payable_invoices_handler, payable_summary_handler,
            reject_vendor_payment_handler, replace_payment_allocations_handler,
            submit_vendor_payment_handler, update_vendor_payment_handler,
        },
    },
    handler::upload::MULTIPART_OVERHEAD,
    middlewares::route_limit::{RouteLimit, policy, route_limit},
    state::AppState,
};

pub fn create_vendor_routes<S>() -> Router<S>
where
    S: Clone + Send + Sync + 'static,
    AppState: FromRef<S>,
{
    Router::new()
        .route("/", get(list_vendors_handler).post(create_vendor_handler))
        .route(
            "/{id}",
            get(get_vendor_handler)
                .patch(update_vendor_handler)
                .delete(delete_vendor_handler),
        )
        .route("/{id}/items", get(list_vendor_items_handler))
        .route(
            "/{id}/items/{item_id}",
            put(put_vendor_item_handler).delete(delete_vendor_item_handler),
        )
}

pub fn create_purchase_order_routes<S>() -> Router<S>
where
    S: Clone + Send + Sync + 'static,
    AppState: FromRef<S>,
{
    Router::new()
        .route(
            "/",
            get(list_purchase_orders_handler).post(create_purchase_order_handler),
        )
        .route("/export", get(export_purchase_orders_handler))
        .route(
            "/{id}",
            get(get_purchase_order_handler)
                .patch(update_purchase_order_handler)
                .delete(delete_purchase_order_handler),
        )
        .route("/{id}/lines", post(add_purchase_order_line_handler))
        .route(
            "/{id}/lines/order",
            put(reorder_purchase_order_lines_handler),
        )
        .route(
            "/{id}/lines/{line_id}",
            patch(update_purchase_order_line_handler).delete(delete_purchase_order_line_handler),
        )
        .route("/{id}/confirm", post(confirm_purchase_order_handler))
        .route("/{id}/cancel", post(cancel_purchase_order_handler))
        .route("/{id}/close", post(close_purchase_order_handler))
        .route("/{id}/reopen", post(reopen_purchase_order_handler))
}

pub fn create_vendor_invoice_routes<S>(state: AppState) -> Router<S>
where
    S: Clone + Send + Sync + 'static,
    AppState: FromRef<S>,
{
    let limit = || {
        from_fn_with_state(
            RouteLimit::new(state.clone(), &policy::INVOICE_FILE_UPLOAD),
            route_limit,
        )
    };
    Router::new()
        .route(
            "/",
            get(list_vendor_invoices_handler).post(create_vendor_invoice_handler),
        )
        .route(
            "/{id}",
            get(get_vendor_invoice_handler)
                .patch(update_vendor_invoice_handler)
                .delete(delete_vendor_invoice_handler),
        )
        .route("/{id}/match", get(match_vendor_invoice_handler))
        .route("/{id}/payments", get(invoice_payments_handler))
        .route("/{id}/lines", post(add_vendor_invoice_line_handler))
        .route(
            "/{id}/lines/order",
            put(reorder_vendor_invoice_lines_handler),
        )
        .route(
            "/{id}/lines/{line_id}",
            patch(update_vendor_invoice_line_handler).delete(delete_vendor_invoice_line_handler),
        )
        .route("/{id}/apply-xml", post(apply_vendor_invoice_xml_handler))
        .route("/{id}/post", post(post_vendor_invoice_handler))
        .route("/{id}/approve", post(approve_vendor_invoice_handler))
        .route("/{id}/reject", post(reject_vendor_invoice_handler))
        .route("/{id}/cancel", post(cancel_vendor_invoice_handler))
        .route(
            "/{id}/invoice-file",
            put(upload_vendor_invoice_file_handler)
                .layer(DefaultBodyLimit::max(MAX_COA_BYTES + MULTIPART_OVERHEAD))
                .layer(limit())
                .get(download_vendor_invoice_file_handler)
                .delete(remove_vendor_invoice_file_handler),
        )
        .route(
            "/{id}/xml-file",
            put(upload_vendor_invoice_xml_handler)
                .layer(DefaultBodyLimit::max(MAX_XML_BYTES + MULTIPART_OVERHEAD))
                .layer(limit())
                .get(download_vendor_invoice_xml_handler)
                .delete(remove_vendor_invoice_xml_handler),
        )
}

pub fn create_vendor_payment_routes<S>() -> Router<S>
where
    S: Clone + Send + Sync + 'static,
    AppState: FromRef<S>,
{
    Router::new()
        .route(
            "/",
            get(list_vendor_payments_handler).post(create_vendor_payment_handler),
        )
        .route(
            "/{id}",
            get(get_vendor_payment_handler)
                .patch(update_vendor_payment_handler)
                .delete(delete_vendor_payment_handler),
        )
        .route(
            "/{id}/allocations",
            put(replace_payment_allocations_handler).post(add_payment_allocations_handler),
        )
        .route("/{id}/submit", post(submit_vendor_payment_handler))
        .route("/{id}/approve", post(approve_vendor_payment_handler))
        .route("/{id}/reject", post(reject_vendor_payment_handler))
        .route("/{id}/cancel", post(cancel_vendor_payment_handler))
}

pub fn create_payable_routes<S>() -> Router<S>
where
    S: Clone + Send + Sync + 'static,
    AppState: FromRef<S>,
{
    Router::new()
        .route("/summary", get(payable_summary_handler))
        .route("/invoices", get(payable_invoices_handler))
        .route("/summary/export", get(export_payable_summary_handler))
        .route("/invoices/export", get(export_payable_invoices_handler))
}

pub fn create_cost_adjustment_routes<S>() -> Router<S>
where
    S: Clone + Send + Sync + 'static,
    AppState: FromRef<S>,
{
    Router::new()
        .route("/", get(list_cost_adjustments_handler))
        .route("/{id}", get(get_cost_adjustment_handler))
}

pub fn create_item_price_routes<S>() -> Router<S>
where
    S: Clone + Send + Sync + 'static,
    AppState: FromRef<S>,
{
    Router::new()
        .route("/", get(list_item_prices_handler))
        .route("/export", get(export_item_prices_handler))
        .route("/last-order", get(last_order_price_handler))
        .route("/{item_id}/history", get(item_price_history_handler))
}
