mod audit_log;
mod auth;
mod item;
mod notification;
mod operation_mode;
mod production;
mod purchasing;
mod quality;
mod role;
mod sales;
mod stock;
mod user;
mod warehouse;

use crate::{handler::company::get_company_handler, middlewares::auth_middleware, state::AppState};
use axum::{Router, extract::FromRef, middleware::from_fn_with_state, routing::get};
use domain::entities::quality::{
    complaint::Complaints, deviation::Deviations, document::ControlledDocuments,
    internal_audit::InternalAudits, training::Trainings,
};

pub fn router_v1<S>(state: AppState) -> Router<S>
where
    S: Clone + Send + Sync + 'static,
    AppState: FromRef<S>,
{
    let public_route = Router::new()
        .nest("/auth", auth::create_public_routes(state.clone()))
        .nest(
            "/deliveries",
            stock::create_public_delivery_routes(state.clone()),
        );

    let private_route = Router::new()
        .nest("/users", user::create_routes(state.clone()))
        .nest("/roles", role::create_routes())
        .nest("/permissions", role::create_permission_routes())
        .nest("/warehouse", warehouse::create_routes())
        .nest("/uoms", item::create_uom_routes())
        .nest("/items", item::create_item_routes(state.clone()))
        .nest("/vendors", purchasing::create_vendor_routes())
        .nest(
            "/purchase-orders",
            purchasing::create_purchase_order_routes(),
        )
        .nest(
            "/vendor-invoices",
            purchasing::create_vendor_invoice_routes(state.clone()),
        )
        .nest(
            "/vendor-payments",
            purchasing::create_vendor_payment_routes(),
        )
        .nest("/payables", purchasing::create_payable_routes())
        .nest("/item-prices", purchasing::create_item_price_routes())
        .nest(
            "/cost-adjustments",
            purchasing::create_cost_adjustment_routes(),
        )
        .nest("/customers", sales::create_customer_routes())
        .nest("/sales-orders", sales::create_sales_order_routes())
        .nest("/customer-returns", sales::create_customer_return_routes())
        .nest(
            "/customer-invoices",
            sales::create_customer_invoice_routes(),
        )
        .nest(
            "/customer-receipts",
            sales::create_customer_receipt_routes(),
        )
        .nest("/receivables", sales::create_receivable_routes())
        .nest("/stock", stock::create_stock_routes())
        .nest(
            "/reports/material-receipts",
            stock::create_material_receipt_routes(),
        )
        .nest("/lots", stock::create_lot_routes(state.clone()))
        .nest(
            "/vendor-lots",
            stock::create_vendor_lot_routes(state.clone()),
        )
        .nest("/stock-openings", stock::create_stock_opening_routes())
        .nest("/stock-transfers", stock::create_stock_transfer_routes())
        .nest("/stock-issues", stock::create_stock_issue_routes())
        .nest(
            "/stock-adjustments",
            stock::create_stock_adjustment_routes(),
        )
        .nest("/stock-counts", stock::create_stock_count_routes())
        .nest(
            "/inventory-periods",
            stock::create_inventory_period_routes(),
        )
        .nest("/packages", stock::create_package_routes())
        .nest("/market-lots", stock::create_market_lot_routes())
        .nest("/scan", stock::create_scan_routes())
        .nest("/labels", stock::create_label_routes())
        .nest(
            "/goods-receipts",
            stock::create_goods_receipt_routes(state.clone()),
        )
        .nest("/boms", production::create_bom_routes())
        .nest(
            "/production-plans",
            production::create_production_plan_routes(),
        )
        .nest(
            "/production-orders",
            production::create_production_order_routes(state.clone()),
        )
        .route("/company", get(get_company_handler))
        .nest("/item-specs", quality::create_item_spec_routes())
        .nest("/test-reports", quality::create_test_report_routes())
        .nest("/batch-records", quality::create_batch_record_routes())
        .nest(
            "/deviations",
            quality::create_case_routes::<Deviations, _>(),
        )
        .nest(
            "/complaints",
            quality::create_case_routes::<Complaints, _>(),
        )
        .nest(
            "/documents",
            quality::create_case_routes::<ControlledDocuments, _>(),
        )
        .nest("/trainings", quality::create_case_routes::<Trainings, _>())
        .nest(
            "/internal-audits",
            quality::create_case_routes::<InternalAudits, _>(),
        )
        .nest("/equipment", quality::create_equipment_routes())
        .nest(
            "/quality-files",
            quality::create_quality_file_routes(state.clone()),
        )
        .nest("/audit-logs", audit_log::create_audit_log_routes())
        .nest("/notifications", notification::create_notification_routes())
        .nest(
            "/operation-mode",
            operation_mode::create_operation_mode_routes(),
        )
        .nest("/auth", auth::create_private_routes())
        .route_layer(from_fn_with_state(state, auth_middleware::require_auth));

    public_route.merge(private_route)
}
