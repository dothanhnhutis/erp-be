use axum::{
    Router,
    extract::FromRef,
    routing::{get, patch, post, put},
};

use crate::{
    handler::sales::{
        customer::{
            add_customer_address_handler, create_customer_handler, delete_customer_address_handler,
            delete_customer_handler, get_customer_handler, list_customer_addresses_handler,
            list_customers_handler, update_customer_address_handler, update_customer_handler,
        },
        customer_invoice::{
            add_customer_invoice_line_handler, cancel_customer_invoice_handler,
            create_customer_invoice_handler, creditable_lines_handler,
            delete_customer_invoice_handler, delete_customer_invoice_line_handler,
            export_customer_invoices_handler, get_customer_invoice_handler,
            invoiceable_lines_handler, list_customer_invoices_handler,
            post_customer_invoice_handler, reorder_customer_invoice_lines_handler,
            settle_credit_note_handler, update_customer_invoice_handler,
            update_customer_invoice_line_handler,
        },
        customer_receipt::{
            add_receipt_allocations_handler, approve_customer_receipt_handler,
            cancel_customer_receipt_handler, create_customer_receipt_handler,
            customer_statement_handler, delete_customer_receipt_handler,
            export_customer_statement_handler, export_receivable_invoices_handler,
            export_receivable_summary_handler, get_customer_receipt_handler,
            list_customer_receipts_handler, receivable_invoices_handler,
            receivable_summary_handler, reject_customer_receipt_handler,
            replace_receipt_allocations_handler, submit_customer_receipt_handler,
            update_customer_receipt_handler,
        },
        customer_return::{
            add_customer_return_line_handler, cancel_customer_return_handler,
            create_customer_return_handler, decide_customer_return_line_handler,
            delete_customer_return_handler, delete_customer_return_line_handler,
            get_customer_return_handler, list_customer_returns_handler,
            post_customer_return_handler, reorder_customer_return_lines_handler,
            returnable_lines_handler, update_customer_return_handler,
            update_customer_return_line_handler,
        },
        sales_order::{
            add_sales_order_line_handler, cancel_sales_order_handler, close_sales_order_handler,
            confirm_sales_order_handler, create_sales_order_handler, delete_sales_order_handler,
            delete_sales_order_line_handler, export_sales_orders_handler, get_sales_order_handler,
            list_sales_orders_handler, reopen_sales_order_handler,
            reorder_sales_order_lines_handler, sales_order_availability_handler,
            update_sales_order_handler, update_sales_order_line_handler,
        },
    },
    state::AppState,
};

pub fn create_customer_routes<S>() -> Router<S>
where
    S: Clone + Send + Sync + 'static,
    AppState: FromRef<S>,
{
    Router::new()
        .route(
            "/",
            get(list_customers_handler).post(create_customer_handler),
        )
        .route(
            "/{id}",
            get(get_customer_handler)
                .patch(update_customer_handler)
                .delete(delete_customer_handler),
        )
        .route(
            "/{id}/addresses",
            get(list_customer_addresses_handler).post(add_customer_address_handler),
        )
        .route(
            "/{id}/addresses/{address_id}",
            patch(update_customer_address_handler).delete(delete_customer_address_handler),
        )
        .route("/{id}/statement", get(customer_statement_handler))
        .route(
            "/{id}/statement/export",
            get(export_customer_statement_handler),
        )
}

pub fn create_customer_receipt_routes<S>() -> Router<S>
where
    S: Clone + Send + Sync + 'static,
    AppState: FromRef<S>,
{
    Router::new()
        .route(
            "/",
            get(list_customer_receipts_handler).post(create_customer_receipt_handler),
        )
        .route(
            "/{id}",
            get(get_customer_receipt_handler)
                .patch(update_customer_receipt_handler)
                .delete(delete_customer_receipt_handler),
        )
        .route(
            "/{id}/allocations",
            put(replace_receipt_allocations_handler).post(add_receipt_allocations_handler),
        )
        .route("/{id}/submit", post(submit_customer_receipt_handler))
        .route("/{id}/approve", post(approve_customer_receipt_handler))
        .route("/{id}/reject", post(reject_customer_receipt_handler))
        .route("/{id}/cancel", post(cancel_customer_receipt_handler))
}

pub fn create_receivable_routes<S>() -> Router<S>
where
    S: Clone + Send + Sync + 'static,
    AppState: FromRef<S>,
{
    Router::new()
        .route("/summary", get(receivable_summary_handler))
        .route("/invoices", get(receivable_invoices_handler))
        .route("/summary/export", get(export_receivable_summary_handler))
        .route("/invoices/export", get(export_receivable_invoices_handler))
}

pub fn create_sales_order_routes<S>() -> Router<S>
where
    S: Clone + Send + Sync + 'static,
    AppState: FromRef<S>,
{
    Router::new()
        .route(
            "/",
            get(list_sales_orders_handler).post(create_sales_order_handler),
        )
        .route("/export", get(export_sales_orders_handler))
        .route(
            "/{id}",
            get(get_sales_order_handler)
                .patch(update_sales_order_handler)
                .delete(delete_sales_order_handler),
        )
        .route("/{id}/availability", get(sales_order_availability_handler))
        .route("/{id}/lines", post(add_sales_order_line_handler))
        .route("/{id}/lines/order", put(reorder_sales_order_lines_handler))
        .route(
            "/{id}/lines/{line_id}",
            patch(update_sales_order_line_handler).delete(delete_sales_order_line_handler),
        )
        .route("/{id}/confirm", post(confirm_sales_order_handler))
        .route("/{id}/cancel", post(cancel_sales_order_handler))
        .route("/{id}/close", post(close_sales_order_handler))
        .route("/{id}/reopen", post(reopen_sales_order_handler))
}

pub fn create_customer_return_routes<S>() -> Router<S>
where
    S: Clone + Send + Sync + 'static,
    AppState: FromRef<S>,
{
    Router::new()
        .route(
            "/",
            get(list_customer_returns_handler).post(create_customer_return_handler),
        )
        .route("/returnable", get(returnable_lines_handler))
        .route(
            "/{id}",
            get(get_customer_return_handler)
                .patch(update_customer_return_handler)
                .delete(delete_customer_return_handler),
        )
        .route("/{id}/lines", post(add_customer_return_line_handler))
        .route(
            "/{id}/lines/order",
            put(reorder_customer_return_lines_handler),
        )
        .route(
            "/{id}/lines/{line_id}",
            patch(update_customer_return_line_handler).delete(delete_customer_return_line_handler),
        )
        .route(
            "/{id}/lines/{line_id}/decision",
            post(decide_customer_return_line_handler),
        )
        .route("/{id}/post", post(post_customer_return_handler))
        .route("/{id}/cancel", post(cancel_customer_return_handler))
}

pub fn create_customer_invoice_routes<S>() -> Router<S>
where
    S: Clone + Send + Sync + 'static,
    AppState: FromRef<S>,
{
    Router::new()
        .route(
            "/",
            get(list_customer_invoices_handler).post(create_customer_invoice_handler),
        )
        .route("/export", get(export_customer_invoices_handler))
        .route("/invoiceable", get(invoiceable_lines_handler))
        .route("/creditable", get(creditable_lines_handler))
        .route(
            "/{id}",
            get(get_customer_invoice_handler)
                .patch(update_customer_invoice_handler)
                .delete(delete_customer_invoice_handler),
        )
        .route("/{id}/lines", post(add_customer_invoice_line_handler))
        .route(
            "/{id}/lines/order",
            put(reorder_customer_invoice_lines_handler),
        )
        .route(
            "/{id}/lines/{line_id}",
            patch(update_customer_invoice_line_handler)
                .delete(delete_customer_invoice_line_handler),
        )
        .route("/{id}/post", post(post_customer_invoice_handler))
        .route("/{id}/cancel", post(cancel_customer_invoice_handler))
        .route("/{id}/settlements", post(settle_credit_note_handler))
}
