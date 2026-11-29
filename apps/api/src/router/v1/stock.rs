use application::media::coa::MAX_COA_BYTES;
use axum::{
    Router,
    extract::{DefaultBodyLimit, FromRef},
    middleware::from_fn_with_state,
    routing::{get, patch, post, put},
};

use crate::{
    handler::{
        stock::{
            lot::{get_lot_handler, list_lots_handler, update_lot_handler},
            opening::{
                add_stock_opening_line_handler, cancel_stock_opening_handler,
                create_stock_opening_handler, delete_stock_opening_handler,
                delete_stock_opening_line_handler, get_stock_opening_handler,
                list_stock_openings_handler, post_stock_opening_handler,
                update_stock_opening_handler, update_stock_opening_line_handler,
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

/// `/stock`: tồn hiện tại, sổ kho, thẻ kho, nhập – xuất – tồn (chỉ đọc).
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
}

/// `/lots`: lô nội bộ (sinh ra khi ghi sổ phiếu nhập / tồn đầu kỳ).
pub fn create_lot_routes<S>() -> Router<S>
where
    S: Clone + Send + Sync + 'static,
    AppState: FromRef<S>,
{
    Router::new()
        .route("/", get(list_lots_handler))
        .route("/{id}", get(get_lot_handler).patch(update_lot_handler))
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
