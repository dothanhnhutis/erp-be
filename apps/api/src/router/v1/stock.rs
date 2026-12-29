use application::media::coa::MAX_COA_BYTES;
use axum::{
    Router,
    extract::{DefaultBodyLimit, FromRef},
    middleware::from_fn_with_state,
    routing::{get, patch, post, put},
};

use crate::{
    handler::{
        purchasing::vendor_invoice::uninvoiced_receipts_handler,
        stock::{
            adjustment::{
                add_stock_adjustment_line_handler, cancel_stock_adjustment_handler,
                create_stock_adjustment_handler, delete_stock_adjustment_handler,
                delete_stock_adjustment_line_handler, get_stock_adjustment_handler,
                list_stock_adjustments_handler, post_stock_adjustment_handler,
                reorder_stock_adjustment_lines_handler, update_stock_adjustment_handler,
                update_stock_adjustment_line_handler,
            },
            alert::{
                alert_summary_handler, expiring_alerts_handler, low_stock_alerts_handler,
                retest_due_alerts_handler,
            },
            count::{
                add_stock_count_line_handler, cancel_stock_count_handler,
                create_stock_count_handler, delete_stock_count_handler, get_stock_count_handler,
                list_stock_counts_handler, post_stock_count_handler,
                scan_stock_count_package_handler, start_stock_count_handler,
                update_stock_count_handler, update_stock_count_line_handler,
            },
            delivery::{confirm_delivery_handler, delivery_note_handler, public_delivery_handler},
            issue::{
                add_stock_issue_line_handler, add_stock_issue_lines_handler,
                allow_expired_stock_issue_line_handler, allow_substitute_stock_issue_line_handler,
                cancel_stock_issue_handler, create_stock_issue_handler, delete_stock_issue_handler,
                delete_stock_issue_line_handler, get_stock_issue_handler,
                list_stock_issues_handler, pick_suggestions_handler, post_stock_issue_handler,
                reorder_stock_issue_lines_handler, update_stock_issue_handler,
                update_stock_issue_line_handler, verify_stock_issue_line_handler,
                weigh_stock_issue_line_handler,
            },
            lot::{
                download_lot_test_file_handler, download_reevaluation_file_handler,
                get_lot_handler, get_market_lot_handler, hold_lot_handler, list_lots_handler,
                list_market_lots_handler, lot_movements_handler, recall_lot_handler,
                recall_market_lot_handler, record_lot_test_handler, reevaluate_lot_handler,
                reject_lot_handler, release_lot_handler, retest_lot_handler, set_lot_dates_handler,
                set_lot_market_lot_code_handler, set_lot_retest_date_handler, trace_lot_handler,
                update_lot_handler,
            },
            material_receipt::{
                get_report_signers_handler, material_receipts_docx_handler,
                material_receipts_handler, material_receipts_xlsx_handler,
                save_report_signers_handler,
            },
            opening::{
                add_stock_opening_line_handler, cancel_stock_opening_handler,
                create_stock_opening_handler, delete_stock_opening_handler,
                delete_stock_opening_line_handler, get_stock_opening_handler,
                list_stock_openings_handler, post_stock_opening_handler,
                reorder_stock_opening_lines_handler, update_stock_opening_handler,
                update_stock_opening_line_handler,
            },
            package::{
                list_lot_packages_handler, print_labels_handler, replace_lot_packages_handler,
                resolve_scan_handler, scan_package_handler,
            },
            period::{
                close_inventory_period_handler, get_inventory_period_handler,
                list_inventory_periods_handler, reopen_inventory_period_handler,
            },
            query::{
                export_balances_handler, export_movements_handler, export_stock_card_handler,
                export_stock_summary_handler, list_balances_handler, list_movements_handler,
                stock_card_handler, stock_summary_handler,
            },
            receipt::{
                add_goods_receipt_line_handler, cancel_goods_receipt_handler,
                create_goods_receipt_handler, delete_goods_receipt_handler,
                delete_goods_receipt_line_handler, download_invoice_file_handler,
                get_goods_receipt_handler, list_goods_receipts_handler, post_goods_receipt_handler,
                remove_invoice_file_handler, reorder_goods_receipt_lines_handler,
                update_goods_receipt_handler, update_goods_receipt_line_handler,
                upload_invoice_file_handler,
            },
            transfer::{
                add_stock_transfer_line_handler, cancel_stock_transfer_handler,
                create_stock_transfer_handler, delete_stock_transfer_handler,
                delete_stock_transfer_line_handler, get_stock_transfer_handler,
                list_stock_transfers_handler, post_stock_transfer_handler,
                reorder_stock_transfer_lines_handler, update_stock_transfer_handler,
                update_stock_transfer_line_handler,
            },
            vendor_lot::{
                create_vendor_lot_handler, delete_vendor_lot_handler, download_coa_handler,
                get_vendor_lot_handler, list_vendor_lots_handler, remove_coa_handler,
                suggest_coa_name_handler, update_vendor_lot_handler, upload_coa_handler,
            },
        },
        upload::MULTIPART_OVERHEAD,
    },
    middlewares::route_limit::{RouteLimit, policy, route_limit},
    state::AppState,
};

pub fn create_stock_routes<S>() -> Router<S>
where
    S: Clone + Send + Sync + 'static,
    AppState: FromRef<S>,
{
    Router::new()
        .route("/balances", get(list_balances_handler))
        .route("/balances/export", get(export_balances_handler))
        .route("/movements", get(list_movements_handler))
        .route("/movements/export", get(export_movements_handler))
        .route("/items/{item_id}/card", get(stock_card_handler))
        .route(
            "/items/{item_id}/card/export",
            get(export_stock_card_handler),
        )
        .route("/summary", get(stock_summary_handler))
        .route("/summary/export", get(export_stock_summary_handler))
        .route("/pick-suggestions", post(pick_suggestions_handler))
        .route("/alerts/expiring", get(expiring_alerts_handler))
        .route("/alerts/retest-due", get(retest_due_alerts_handler))
        .route("/alerts/low-stock", get(low_stock_alerts_handler))
        .route("/alerts/summary", get(alert_summary_handler))
}

pub fn create_lot_routes<S>(state: AppState) -> Router<S>
where
    S: Clone + Send + Sync + 'static,
    AppState: FromRef<S>,
{
    let upload_limit = from_fn_with_state(RouteLimit::new(state, &policy::COA_UPLOAD), route_limit);
    Router::new()
        .route("/", get(list_lots_handler))
        .route("/{id}", get(get_lot_handler).patch(update_lot_handler))
        .route("/{id}/release", post(release_lot_handler))
        .route("/{id}/reject", post(reject_lot_handler))
        .route("/{id}/hold", post(hold_lot_handler))
        .route("/{id}/retest", post(retest_lot_handler))
        .route("/{id}/retest-date", put(set_lot_retest_date_handler))
        .route(
            "/{id}/reevaluations",
            post(reevaluate_lot_handler)
                .layer(DefaultBodyLimit::max(MAX_COA_BYTES + MULTIPART_OVERHEAD))
                .layer(upload_limit.clone()),
        )
        .route(
            "/{id}/reevaluations/{reevaluation_id}/file",
            get(download_reevaluation_file_handler),
        )
        .route(
            "/{id}/tests",
            post(record_lot_test_handler)
                .layer(DefaultBodyLimit::max(MAX_COA_BYTES + MULTIPART_OVERHEAD))
                .layer(upload_limit),
        )
        .route(
            "/{id}/tests/{test_id}/file",
            get(download_lot_test_file_handler),
        )
        .route("/{id}/dates", put(set_lot_dates_handler))
        .route(
            "/{id}/market-lot-code",
            put(set_lot_market_lot_code_handler),
        )
        .route("/{id}/trace", get(trace_lot_handler))
        .route("/{id}/recall", get(recall_lot_handler))
        .route("/{id}/movements", get(lot_movements_handler))
        .route(
            "/{id}/packages",
            get(list_lot_packages_handler).put(replace_lot_packages_handler),
        )
}

pub fn create_package_routes<S>() -> Router<S>
where
    S: Clone + Send + Sync + 'static,
    AppState: FromRef<S>,
{
    Router::new().route("/{code}", get(scan_package_handler))
}

pub fn create_scan_routes<S>() -> Router<S>
where
    S: Clone + Send + Sync + 'static,
    AppState: FromRef<S>,
{
    Router::new().route("/{code}", get(resolve_scan_handler))
}

pub fn create_market_lot_routes<S>() -> Router<S>
where
    S: Clone + Send + Sync + 'static,
    AppState: FromRef<S>,
{
    Router::new()
        .route("/", get(list_market_lots_handler))
        .route("/{code}", get(get_market_lot_handler))
        .route("/{code}/recall", get(recall_market_lot_handler))
}

pub fn create_label_routes<S>() -> Router<S>
where
    S: Clone + Send + Sync + 'static,
    AppState: FromRef<S>,
{
    Router::new().route("/print", post(print_labels_handler))
}

pub fn create_vendor_lot_routes<S>(state: AppState) -> Router<S>
where
    S: Clone + Send + Sync + 'static,
    AppState: FromRef<S>,
{
    let upload_limit = from_fn_with_state(RouteLimit::new(state, &policy::COA_UPLOAD), route_limit);
    Router::new()
        .route(
            "/",
            get(list_vendor_lots_handler).post(create_vendor_lot_handler),
        )
        .route("/coa-name-suggestion", get(suggest_coa_name_handler))
        .route(
            "/{id}",
            get(get_vendor_lot_handler)
                .patch(update_vendor_lot_handler)
                .delete(delete_vendor_lot_handler),
        )
        .route(
            "/{id}/coa",
            put(upload_coa_handler)
                .layer(DefaultBodyLimit::max(MAX_COA_BYTES + MULTIPART_OVERHEAD))
                .layer(upload_limit)
                .get(download_coa_handler)
                .delete(remove_coa_handler),
        )
}

pub fn create_material_receipt_routes<S>() -> Router<S>
where
    S: Clone + Send + Sync + 'static,
    AppState: FromRef<S>,
{
    Router::new()
        .route("/", get(material_receipts_handler))
        .route("/docx", get(material_receipts_docx_handler))
        .route("/xlsx", get(material_receipts_xlsx_handler))
        .route(
            "/signers",
            get(get_report_signers_handler).put(save_report_signers_handler),
        )
}

pub fn create_stock_opening_routes<S>() -> Router<S>
where
    S: Clone + Send + Sync + 'static,
    AppState: FromRef<S>,
{
    Router::new()
        .route(
            "/",
            get(list_stock_openings_handler).post(create_stock_opening_handler),
        )
        .route(
            "/{id}",
            get(get_stock_opening_handler)
                .patch(update_stock_opening_handler)
                .delete(delete_stock_opening_handler),
        )
        .route("/{id}/lines", post(add_stock_opening_line_handler))
        .route(
            "/{id}/lines/order",
            put(reorder_stock_opening_lines_handler),
        )
        .route(
            "/{id}/lines/{line_id}",
            patch(update_stock_opening_line_handler).delete(delete_stock_opening_line_handler),
        )
        .route("/{id}/post", post(post_stock_opening_handler))
        .route("/{id}/cancel", post(cancel_stock_opening_handler))
}

pub fn create_stock_transfer_routes<S>() -> Router<S>
where
    S: Clone + Send + Sync + 'static,
    AppState: FromRef<S>,
{
    Router::new()
        .route(
            "/",
            get(list_stock_transfers_handler).post(create_stock_transfer_handler),
        )
        .route(
            "/{id}",
            get(get_stock_transfer_handler)
                .patch(update_stock_transfer_handler)
                .delete(delete_stock_transfer_handler),
        )
        .route("/{id}/lines", post(add_stock_transfer_line_handler))
        .route(
            "/{id}/lines/order",
            put(reorder_stock_transfer_lines_handler),
        )
        .route(
            "/{id}/lines/{line_id}",
            patch(update_stock_transfer_line_handler).delete(delete_stock_transfer_line_handler),
        )
        .route("/{id}/post", post(post_stock_transfer_handler))
        .route("/{id}/cancel", post(cancel_stock_transfer_handler))
}

pub fn create_stock_issue_routes<S>() -> Router<S>
where
    S: Clone + Send + Sync + 'static,
    AppState: FromRef<S>,
{
    Router::new()
        .route(
            "/",
            get(list_stock_issues_handler).post(create_stock_issue_handler),
        )
        .route(
            "/{id}",
            get(get_stock_issue_handler)
                .patch(update_stock_issue_handler)
                .delete(delete_stock_issue_handler),
        )
        .route("/{id}/delivery-note", get(delivery_note_handler))
        .route("/{id}/lines", post(add_stock_issue_line_handler))
        .route("/{id}/lines/order", put(reorder_stock_issue_lines_handler))
        .route("/{id}/lines/bulk", post(add_stock_issue_lines_handler))
        .route(
            "/{id}/lines/{line_id}",
            patch(update_stock_issue_line_handler).delete(delete_stock_issue_line_handler),
        )
        .route(
            "/{id}/lines/{line_id}/weigh",
            post(weigh_stock_issue_line_handler),
        )
        .route(
            "/{id}/lines/{line_id}/verify",
            post(verify_stock_issue_line_handler),
        )
        .route(
            "/{id}/lines/{line_id}/allow-expired",
            post(allow_expired_stock_issue_line_handler),
        )
        .route(
            "/{id}/lines/{line_id}/allow-substitute",
            post(allow_substitute_stock_issue_line_handler),
        )
        .route("/{id}/post", post(post_stock_issue_handler))
        .route("/{id}/cancel", post(cancel_stock_issue_handler))
}

pub fn create_stock_adjustment_routes<S>() -> Router<S>
where
    S: Clone + Send + Sync + 'static,
    AppState: FromRef<S>,
{
    Router::new()
        .route(
            "/",
            get(list_stock_adjustments_handler).post(create_stock_adjustment_handler),
        )
        .route(
            "/{id}",
            get(get_stock_adjustment_handler)
                .patch(update_stock_adjustment_handler)
                .delete(delete_stock_adjustment_handler),
        )
        .route("/{id}/lines", post(add_stock_adjustment_line_handler))
        .route(
            "/{id}/lines/order",
            put(reorder_stock_adjustment_lines_handler),
        )
        .route(
            "/{id}/lines/{line_id}",
            patch(update_stock_adjustment_line_handler)
                .delete(delete_stock_adjustment_line_handler),
        )
        .route("/{id}/post", post(post_stock_adjustment_handler))
        .route("/{id}/cancel", post(cancel_stock_adjustment_handler))
}

pub fn create_stock_count_routes<S>() -> Router<S>
where
    S: Clone + Send + Sync + 'static,
    AppState: FromRef<S>,
{
    Router::new()
        .route(
            "/",
            get(list_stock_counts_handler).post(create_stock_count_handler),
        )
        .route(
            "/{id}",
            get(get_stock_count_handler)
                .patch(update_stock_count_handler)
                .delete(delete_stock_count_handler),
        )
        .route("/{id}/start", post(start_stock_count_handler))
        .route("/{id}/lines", post(add_stock_count_line_handler))
        .route(
            "/{id}/lines/{line_id}",
            patch(update_stock_count_line_handler),
        )
        .route("/{id}/scans", post(scan_stock_count_package_handler))
        .route("/{id}/post", post(post_stock_count_handler))
        .route("/{id}/cancel", post(cancel_stock_count_handler))
}

pub fn create_inventory_period_routes<S>() -> Router<S>
where
    S: Clone + Send + Sync + 'static,
    AppState: FromRef<S>,
{
    Router::new()
        .route("/", get(list_inventory_periods_handler))
        .route("/{period}", get(get_inventory_period_handler))
        .route("/{period}/close", post(close_inventory_period_handler))
        .route("/{period}/reopen", post(reopen_inventory_period_handler))
}

pub fn create_goods_receipt_routes<S>(state: AppState) -> Router<S>
where
    S: Clone + Send + Sync + 'static,
    AppState: FromRef<S>,
{
    let upload_limit = from_fn_with_state(
        RouteLimit::new(state, &policy::INVOICE_FILE_UPLOAD),
        route_limit,
    );
    Router::new()
        .route(
            "/",
            get(list_goods_receipts_handler).post(create_goods_receipt_handler),
        )
        .route("/uninvoiced", get(uninvoiced_receipts_handler))
        .route(
            "/{id}",
            get(get_goods_receipt_handler)
                .patch(update_goods_receipt_handler)
                .delete(delete_goods_receipt_handler),
        )
        .route("/{id}/lines", post(add_goods_receipt_line_handler))
        .route(
            "/{id}/lines/order",
            put(reorder_goods_receipt_lines_handler),
        )
        .route(
            "/{id}/lines/{line_id}",
            patch(update_goods_receipt_line_handler).delete(delete_goods_receipt_line_handler),
        )
        .route("/{id}/post", post(post_goods_receipt_handler))
        .route("/{id}/cancel", post(cancel_goods_receipt_handler))
        .route(
            "/{id}/invoice-file",
            put(upload_invoice_file_handler)
                .layer(DefaultBodyLimit::max(MAX_COA_BYTES + MULTIPART_OVERHEAD))
                .layer(upload_limit)
                .get(download_invoice_file_handler)
                .delete(remove_invoice_file_handler),
        )
}

pub fn create_public_delivery_routes<S>(state: AppState) -> Router<S>
where
    S: Clone + Send + Sync + 'static,
    AppState: FromRef<S>,
{
    let limit = from_fn_with_state(RouteLimit::new(state, &policy::DELIVERY_LINK), route_limit);
    Router::new()
        .route("/{token}", get(public_delivery_handler))
        .route("/{token}/confirm", post(confirm_delivery_handler))
        .layer(limit)
}
