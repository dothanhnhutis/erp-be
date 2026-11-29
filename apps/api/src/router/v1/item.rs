use application::services::catalog::item_file::{MAX_DOCUMENT_BYTES, MAX_IMAGE_BYTES};
use axum::{
    Router,
    extract::{DefaultBodyLimit, FromRef},
    middleware::from_fn_with_state,
    routing::{delete, get, patch, post, put},
};

use crate::{
    handler::{
        catalog::{
            item::{
                create_item_handler, delete_conversion_handler, delete_item_handler,
                get_item_handler, list_items_handler, put_conversion_handler, update_item_handler,
            },
            item_file::{
                delete_item_document_handler, delete_item_image_handler,
                download_item_document_handler, list_item_documents_handler,
                set_primary_item_image_handler, update_item_document_handler,
                upload_item_document_handler, upload_item_image_handler,
            },
            uom::{
                create_uom_handler, delete_uom_handler, get_uom_handler, list_uoms_handler,
                update_uom_handler,
            },
        },
        upload::MULTIPART_OVERHEAD,
    },
    middlewares::route_limit::{RouteLimit, policy, route_limit},
    state::AppState,
};

/// `/uoms`: đơn vị tính.
pub fn create_uom_routes<S>() -> Router<S>
where
    S: Clone + Send + Sync + 'static,
    AppState: FromRef<S>,
{
    Router::new()
        .route("/", get(list_uoms_handler).post(create_uom_handler))
        .route(
            "/{id}",
            get(get_uom_handler)
                .patch(update_uom_handler)
                .delete(delete_uom_handler),
        )
}

/// `/items`: hàng hoá + quy đổi theo từng hàng hoá + ảnh + tài liệu.
pub fn create_item_routes<S>(state: AppState) -> Router<S>
where
    S: Clone + Send + Sync + 'static,
    AppState: FromRef<S>,
{
    // Route upload: chặn body lớn ở tầng dưới (413) + giới hạn số lần upload mỗi user.
    let upload_limit = from_fn_with_state(
        RouteLimit::new(state, &policy::ITEM_FILE_UPLOAD),
        route_limit,
    );
    Router::new()
        .route("/", get(list_items_handler).post(create_item_handler))
        .route(
            "/{id}",
            get(get_item_handler)
                .patch(update_item_handler)
                .delete(delete_item_handler),
        )
        .route(
            "/{id}/conversions/{uom_id}",
            put(put_conversion_handler).delete(delete_conversion_handler),
        )
        .route(
            "/{id}/images",
            post(upload_item_image_handler)
                .layer(DefaultBodyLimit::max(MAX_IMAGE_BYTES + MULTIPART_OVERHEAD))
                .layer(upload_limit.clone()),
        )
        .route("/{id}/images/{image_id}", delete(delete_item_image_handler))
        .route(
            "/{id}/images/{image_id}/primary",
            put(set_primary_item_image_handler),
        )
        .route(
            "/{id}/documents",
            // `.layer` chỉ bọc các method đã thêm trước nó → GET danh sách không bị tính lượt.
            post(upload_item_document_handler)
                .layer(DefaultBodyLimit::max(
                    MAX_DOCUMENT_BYTES + MULTIPART_OVERHEAD,
                ))
                .layer(upload_limit)
                .get(list_item_documents_handler),
        )
        .route(
            "/{id}/documents/{document_id}",
            patch(update_item_document_handler).delete(delete_item_document_handler),
        )
        .route(
            "/{id}/documents/{document_id}/download",
            get(download_item_document_handler),
        )
}
