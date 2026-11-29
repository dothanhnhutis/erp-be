use axum::{
    Router,
    extract::FromRef,
    routing::{get, patch, post, put},
};

use crate::{
    handler::purchasing::{
        purchase_order::{
            add_purchase_order_line_handler, cancel_purchase_order_handler,
            confirm_purchase_order_handler, create_purchase_order_handler,
            delete_purchase_order_handler, delete_purchase_order_line_handler,
            get_purchase_order_handler, list_purchase_orders_handler,
            update_purchase_order_handler, update_purchase_order_line_handler,
        },
        vendor::{
            create_vendor_handler, delete_vendor_handler, delete_vendor_item_handler,
            get_vendor_handler, list_vendor_items_handler, list_vendors_handler,
            put_vendor_item_handler, update_vendor_handler,
        },
    },
    state::AppState,
};

/// `/vendors`: nhà cung cấp + danh sách hàng được cung cấp.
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

/// `/purchase-orders`: phiếu mua hàng + dòng + xác nhận / huỷ.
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
        .route(
            "/{id}",
            get(get_purchase_order_handler)
                .patch(update_purchase_order_handler)
                .delete(delete_purchase_order_handler),
        )
        .route("/{id}/lines", post(add_purchase_order_line_handler))
        .route(
            "/{id}/lines/{line_id}",
            patch(update_purchase_order_line_handler).delete(delete_purchase_order_line_handler),
        )
        .route("/{id}/confirm", post(confirm_purchase_order_handler))
        .route("/{id}/cancel", post(cancel_purchase_order_handler))
}
