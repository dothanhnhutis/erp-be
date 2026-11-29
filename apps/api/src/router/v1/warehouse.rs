use axum::{Router, extract::FromRef, routing::get};

use crate::{
    handler::warehouse::{
        bin::{
            create_bin_handler, delete_bin_handler, get_bin_handler, list_bins_handler,
            update_bin_handler,
        },
        location::{
            create_location_handler, delete_location_handler, get_location_handler,
            list_locations_handler, update_location_handler,
        },
        zone::{
            create_zone_handler, delete_zone_handler, get_zone_handler, list_zones_handler,
            update_zone_handler,
        },
    },
    state::AppState,
};

/// `/warehouse`: kho (`/locations`) → khu vực (`/zones`) → vị trí (`/bins`).
pub fn create_routes<S>() -> Router<S>
where
    S: Clone + Send + Sync + 'static,
    AppState: FromRef<S>,
{
    Router::new()
        .route(
            "/locations",
            get(list_locations_handler).post(create_location_handler),
        )
        .route(
            "/locations/{id}",
            get(get_location_handler)
                .patch(update_location_handler)
                .delete(delete_location_handler),
        )
        .route("/zones", get(list_zones_handler).post(create_zone_handler))
        .route(
            "/zones/{id}",
            get(get_zone_handler)
                .patch(update_zone_handler)
                .delete(delete_zone_handler),
        )
        .route("/bins", get(list_bins_handler).post(create_bin_handler))
        .route(
            "/bins/{id}",
            get(get_bin_handler)
                .patch(update_bin_handler)
                .delete(delete_bin_handler),
        )
}
