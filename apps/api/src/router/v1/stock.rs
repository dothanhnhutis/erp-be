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
                update_stock_adjustment_handler, update_stock_adjustment_line_handler,
            },
            alert::{
                alert_summary_handler, expiring_alerts_handler, low_stock_alerts_handler,
                retest_due_alerts_handler,
            },
            count::{
                add_stock_count_line_handler, cancel_stock_count_handler,
                create_stock_count_handler, delete_stock_count_handler, get_stock_count_handler,
                list_stock_counts_handler, post_stock_count_handler, start_stock_count_handler,
                update_stock_count_handler, update_stock_count_line_handler,
            },
            issue::{
                add_stock_issue_line_handler, add_stock_issue_lines_handler,
                cancel_stock_issue_handler, create_stock_issue_handler, delete_stock_issue_handler,
                delete_stock_issue_line_handler, get_stock_issue_handler,
                list_stock_issues_handler, pick_suggestions_handler, post_stock_issue_handler,
                update_stock_issue_handler, update_stock_issue_line_handler,
                verify_stock_issue_line_handler, weigh_stock_issue_line_handler,
            },
            lot::{
                download_reevaluation_file_handler, get_lot_handler, get_market_lot_handler,
                hold_lot_handler, list_lots_handler, list_market_lots_handler,
                lot_movements_handler, reevaluate_lot_handler, reject_lot_handler,
                release_lot_handler, retest_lot_handler, set_lot_dates_handler,
                set_lot_market_lot_code_handler, set_lot_retest_date_handler, trace_lot_handler,
                update_lot_handler,
            },
            opening::{
                add_stock_opening_line_handler, cancel_stock_opening_handler,
                create_stock_opening_handler, delete_stock_opening_handler,
                delete_stock_opening_line_handler, get_stock_opening_handler,
                list_stock_openings_handler, post_stock_opening_handler,
                update_stock_opening_handler, update_stock_opening_line_handler,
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
                list_balances_handler, list_movements_handler, stock_card_handler,
                stock_summary_handler,
            },
            receipt::{
                add_goods_receipt_line_handler, cancel_goods_receipt_handler,
                create_goods_receipt_handler, delete_goods_receipt_handler,
                delete_goods_receipt_line_handler, download_invoice_file_handler,
                get_goods_receipt_handler, list_goods_receipts_handler, post_goods_receipt_handler,
                remove_invoice_file_handler, update_goods_receipt_handler,
                update_goods_receipt_line_handler, upload_invoice_file_handler,
            },
            transfer::{
                add_stock_transfer_line_handler, cancel_stock_transfer_handler,
                create_stock_transfer_handler, delete_stock_transfer_handler,
                delete_stock_transfer_line_handler, get_stock_transfer_handler,
                list_stock_transfers_handler, post_stock_transfer_handler,
                update_stock_transfer_handler, update_stock_transfer_line_handler,
            },
            vendor_lot::{
                create_vendor_lot_handler, delete_vendor_lot_handler, download_coa_handler,
                get_vendor_lot_handler, list_vendor_lots_handler, remove_coa_handler,
                update_vendor_lot_handler, upload_coa_handler,
            },
        },
        upload::MULTIPART_OVERHEAD,
    },
    middlewares::route_limit::{RouteLimit, policy, route_limit},
    state::AppState,
};

/// `/stock`: tồn hiện tại, sổ kho, thẻ kho, nhập – xuất – tồn, gợi ý lô xuất, cảnh báo kho
/// (chỉ đọc).
pub fn create_stock_routes<S>() -> Router<S>
where
    S: Clone + Send + Sync + 'static,
    AppState: FromRef<S>,
{
    Router::new()
        .route("/balances", get(list_balances_handler))
        .route("/movements", get(list_movements_handler))
        .route("/items/{item_id}/card", get(stock_card_handler))
        .route("/summary", get(stock_summary_handler))
        .route("/pick-suggestions", post(pick_suggestions_handler))
        .route("/alerts/expiring", get(expiring_alerts_handler))
        .route("/alerts/retest-due", get(retest_due_alerts_handler))
        .route("/alerts/low-stock", get(low_stock_alerts_handler))
        .route("/alerts/summary", get(alert_summary_handler))
}

/// `/lots`: lô nội bộ (sinh ra khi ghi sổ phiếu nhập / tồn đầu kỳ) + QC + đánh giá lại.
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
                .layer(upload_limit),
        )
        .route(
            "/{id}/reevaluations/{reevaluation_id}/file",
            get(download_reevaluation_file_handler),
        )
        .route("/{id}/dates", put(set_lot_dates_handler))
        .route(
            "/{id}/market-lot-code",
            put(set_lot_market_lot_code_handler),
        )
        .route("/{id}/trace", get(trace_lot_handler))
        .route("/{id}/movements", get(lot_movements_handler))
        .route(
            "/{id}/packages",
            get(list_lot_packages_handler).put(replace_lot_packages_handler),
        )
}

/// `/packages`: quét mã thùng.
pub fn create_package_routes<S>() -> Router<S>
where
    S: Clone + Send + Sync + 'static,
    AppState: FromRef<S>,
{
    Router::new().route("/{code}", get(scan_package_handler))
}

/// `/scan`: quét mã bất kỳ trên nhãn.
pub fn create_scan_routes<S>() -> Router<S>
where
    S: Clone + Send + Sync + 'static,
    AppState: FromRef<S>,
{
    Router::new().route("/{code}", get(resolve_scan_handler))
}

/// `/market-lots`: tra cứu số lô thị trường.
pub fn create_market_lot_routes<S>() -> Router<S>
where
    S: Clone + Send + Sync + 'static,
    AppState: FromRef<S>,
{
    Router::new()
        .route("/", get(list_market_lots_handler))
        .route("/{code}", get(get_market_lot_handler))
}

/// `/labels`: in nhãn (ghi nhật ký in, trả dữ liệu nhãn cho erp-web vẽ mã vạch).
pub fn create_label_routes<S>() -> Router<S>
where
    S: Clone + Send + Sync + 'static,
    AppState: FromRef<S>,
{
    Router::new().route("/print", post(print_labels_handler))
}

/// `/vendor-lots`: lô NCC + COA.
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
        .route(
            "/{id}",
            get(get_vendor_lot_handler)
                .patch(update_vendor_lot_handler)
                .delete(delete_vendor_lot_handler),
        )
        .route(
            "/{id}/coa",
            // `.layer` chỉ bọc các method đã thêm trước nó → GET / DELETE không bị tính lượt.
            put(upload_coa_handler)
                .layer(DefaultBodyLimit::max(MAX_COA_BYTES + MULTIPART_OVERHEAD))
                .layer(upload_limit)
                .get(download_coa_handler)
                .delete(remove_coa_handler),
        )
}

/// `/stock-openings`: phiếu tồn đầu kỳ + dòng + ghi sổ / huỷ.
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
            "/{id}/lines/{line_id}",
            patch(update_stock_opening_line_handler).delete(delete_stock_opening_line_handler),
        )
        .route("/{id}/post", post(post_stock_opening_handler))
        .route("/{id}/cancel", post(cancel_stock_opening_handler))
}

/// `/stock-transfers`: phiếu chuyển kho + dòng + ghi sổ / huỷ.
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
            "/{id}/lines/{line_id}",
            patch(update_stock_transfer_line_handler).delete(delete_stock_transfer_line_handler),
        )
        .route("/{id}/post", post(post_stock_transfer_handler))
        .route("/{id}/cancel", post(cancel_stock_transfer_handler))
}

/// `/stock-issues`: phiếu xuất kho + dòng + ghi sổ / huỷ.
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
        .route("/{id}/lines", post(add_stock_issue_line_handler))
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
        .route("/{id}/post", post(post_stock_issue_handler))
        .route("/{id}/cancel", post(cancel_stock_issue_handler))
}

/// `/stock-adjustments`: phiếu điều chỉnh tồn + dòng + ghi sổ / huỷ.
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
            "/{id}/lines/{line_id}",
            patch(update_stock_adjustment_line_handler)
                .delete(delete_stock_adjustment_line_handler),
        )
        .route("/{id}/post", post(post_stock_adjustment_handler))
        .route("/{id}/cancel", post(cancel_stock_adjustment_handler))
}

/// `/stock-counts`: phiếu kiểm kê — bắt đầu đếm, nhập số đếm, ghi sổ / huỷ.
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
        .route("/{id}/post", post(post_stock_count_handler))
        .route("/{id}/cancel", post(cancel_stock_count_handler))
}

/// `/inventory-periods`: khoá sổ kho theo tháng (`{period}` = `YYYY-MM`).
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

/// `/goods-receipts`: phiếu nhập kho (theo PO / mua trực tiếp) + dòng + ghi sổ / huỷ + file hoá đơn.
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
        // Trước `/{id}`: đường dẫn tĩnh, quyền `VENDOR_INVOICE_VIEW`.
        .route("/uninvoiced", get(uninvoiced_receipts_handler))
        .route(
            "/{id}",
            get(get_goods_receipt_handler)
                .patch(update_goods_receipt_handler)
                .delete(delete_goods_receipt_handler),
        )
        .route("/{id}/lines", post(add_goods_receipt_line_handler))
        .route(
            "/{id}/lines/{line_id}",
            patch(update_goods_receipt_line_handler).delete(delete_goods_receipt_line_handler),
        )
        .route("/{id}/post", post(post_goods_receipt_handler))
        .route("/{id}/cancel", post(cancel_goods_receipt_handler))
        .route(
            "/{id}/invoice-file",
            // `.layer` chỉ bọc các method đã thêm trước nó → GET / DELETE không bị tính lượt.
            put(upload_invoice_file_handler)
                .layer(DefaultBodyLimit::max(MAX_COA_BYTES + MULTIPART_OVERHEAD))
                .layer(upload_limit)
                .get(download_invoice_file_handler)
                .delete(remove_invoice_file_handler),
        )
}
