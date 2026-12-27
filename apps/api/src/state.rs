use std::sync::Arc;

use application::dto::customer_receipt::CompanyResponse;
use application::media::PublicUrls;
use application::services::{
    account_service::AccountService,
    activation_service::ActivationService,
    audit_log::AuditLogService,
    auth_service::{AuthService, AuthServiceInit},
    avatar_service::AvatarService,
    catalog::{item::ItemService, item_file::ItemFileService, uom::UomService},
    notification::NotificationService,
    operation_mode::OperationModeService,
    password_reset_service::PasswordResetService,
    production::{
        bom::BomService, dossier::DossierService, order::ProductionOrderService,
        plan::ProductionPlanService,
    },
    purchasing::{
        item_price::ItemPriceService,
        payable::PayableService,
        purchase_order::PurchaseOrderService,
        vendor::VendorService,
        vendor_invoice::{LotCostService, VendorInvoiceService},
        vendor_payment::VendorPaymentService,
    },
    quality::{
        batch_record::BatchRecordService, case::CaseService, equipment::EquipmentService,
        file::QualityFileService, spec::SpecService, test_report::TestReportService,
    },
    role_service::RoleService,
    sales::{
        customer::CustomerService, customer_invoice::CustomerInvoiceService,
        customer_receipt::CustomerReceiptService, customer_return::CustomerReturnService,
        receivable::ReceivableService, sales_order::SalesOrderService,
    },
    session_service::SessionService,
    stock::{
        adjustment::StockAdjustmentService,
        alert::{StockAlertService, alert_settings},
        count::StockCountService,
        delivery::DeliveryService,
        issue::StockIssueService,
        lot::LotService,
        lot_reevaluation::LotReevaluationService,
        lot_test::LotTestService,
        material_receipt::MaterialReceiptService,
        opening::StockOpeningService,
        package::PackageService,
        period::InventoryPeriodService,
        query::StockQueryService,
        receipt::GoodsReceiptService,
        transfer::StockTransferService,
        vendor_lot::VendorLotService,
    },
    user_service::UserService,
    warehouse::{bin::BinService, location::LocationService, zone::ZoneService},
};
use axum::extract::FromRef;
use domain::entities::quality::{
    complaint::Complaints, deviation::Deviations, document::ControlledDocuments,
    internal_audit::InternalAudits, training::Trainings,
};
use tokio::sync::watch;

use infrastructure::{
    cache::{
        connect::init_redis, permission::RedisPermissionCache, rate_limit::RedisRateLimiter,
        session::RedisSessionCache,
    },
    messaging::notification_bus::{RedisNotificationPublisher, spawn_subscriber},
    postgres::pool::create_db_pool,
    repositories::{
        audit_log::PgAuditLogRepo,
        avatar_repo::PgAvatarRepo,
        catalog::{item::PgItemRepo, item_file::PgItemFileRepo, uom::PgUomRepo},
        notification::PgNotificationRepo,
        operation_mode::PgOperationModeRepo,
        password_token_repo::PgPasswordTokenRepo,
        production::{
            bom::PgBomRepo, dossier::PgDossierRepo, order::PgProductionOrderRepo,
            plan::PgProductionPlanRepo,
        },
        purchasing::{
            item_price::PgItemPriceRepo, payable::PgPayableRepo,
            purchase_order::PgPurchaseOrderRepo, vendor::PgVendorRepo,
            vendor_invoice::PgVendorInvoiceRepo, vendor_payment::PgVendorPaymentRepo,
        },
        quality::{
            batch_record::PgBatchRecordRepo, case::PgCaseRepo, equipment::PgEquipmentRepo,
            file::PgQualityFileRepo, spec::PgSpecRepo, test_report::PgTestReportRepo,
        },
        role_repo::PgRoleRepo,
        sales::{
            customer::PgCustomerRepo, customer_invoice::PgCustomerInvoiceRepo,
            customer_receipt::PgCustomerReceiptRepo, customer_return::PgCustomerReturnRepo,
            receivable::PgReceivableRepo, sales_order::PgSalesOrderRepo,
        },
        session_repo::PgSessionRepo,
        stock::{
            adjustment::PgStockAdjustmentRepo, alert::PgStockAlertRepo, count::PgStockCountRepo,
            delivery::PgDeliveryRepo, issue::PgStockIssueRepo, lot::PgLotRepo,
            lot_cost::PgLotCostRepo, material_receipt::PgMaterialReceiptRepo,
            opening::PgStockOpeningRepo, package::PgPackageRepo, period::PgInventoryPeriodRepo,
            query::PgStockQueryRepo, receipt::PgGoodsReceiptRepo, transfer::PgStockTransferRepo,
            vendor_lot::PgVendorLotRepo,
        },
        user_repo::PgUserRepo,
        warehouse::{bin::PgBinRepo, location::PgLocationRepo, zone::PgZoneRepo},
    },
    storage::s3::S3Storage,
};
use redis::aio::ConnectionManager;
use shared::config::{AppConfig, SessionConfig, TokenConfig};
use sqlx::PgPool;

use crate::notifications::hub::NotificationHub;

pub type AppAuthService = AuthService<
    PgUserRepo,
    PgSessionRepo,
    PgRoleRepo,
    RedisSessionCache,
    RedisPermissionCache,
    RedisRateLimiter,
>;

pub type NotificationSvc = NotificationService<PgNotificationRepo, RedisNotificationPublisher>;

#[derive(Clone, FromRef)]
pub struct AppState {
    pub config: Arc<AppConfig>,
    pub auth_service: Arc<AppAuthService>,
    pub user_service: Arc<UserService<PgUserRepo, PgRoleRepo, RedisPermissionCache>>,
    pub account_service: Arc<AccountService<PgUserRepo, RedisRateLimiter>>,
    pub session_service: Arc<SessionService<PgSessionRepo, PgUserRepo, PgRoleRepo>>,
    pub avatar_service: Arc<AvatarService<PgAvatarRepo, S3Storage>>,
    pub role_service: Arc<RoleService<PgRoleRepo, RedisPermissionCache>>,
    pub activation_service: Arc<ActivationService<PgUserRepo, PgPasswordTokenRepo>>,
    pub password_reset_service: Arc<PasswordResetService<PgUserRepo, PgPasswordTokenRepo>>,
    pub location_service: Arc<LocationService<PgLocationRepo>>,
    pub zone_service: Arc<ZoneService<PgZoneRepo>>,
    pub bin_service: Arc<BinService<PgBinRepo>>,
    pub uom_service: Arc<UomService<PgUomRepo>>,
    pub item_service: Arc<ItemService<PgItemRepo>>,
    pub item_file_service: Arc<ItemFileService<PgItemFileRepo, S3Storage>>,
    pub vendor_service: Arc<VendorService<PgVendorRepo>>,
    pub purchase_order_service: Arc<PurchaseOrderService<PgPurchaseOrderRepo>>,
    pub customer_service: Arc<CustomerService<PgCustomerRepo>>,
    pub sales_order_service: Arc<SalesOrderService<PgSalesOrderRepo>>,
    pub customer_return_service: Arc<CustomerReturnService<PgCustomerReturnRepo>>,
    pub customer_invoice_service: Arc<CustomerInvoiceService<PgCustomerInvoiceRepo>>,
    pub customer_receipt_service: Arc<CustomerReceiptService<PgCustomerReceiptRepo>>,
    pub receivable_service: Arc<ReceivableService<PgReceivableRepo>>,
    pub vendor_invoice_service: Arc<VendorInvoiceService<PgVendorInvoiceRepo, S3Storage>>,
    pub vendor_payment_service: Arc<VendorPaymentService<PgVendorPaymentRepo>>,
    pub payable_service: Arc<PayableService<PgPayableRepo>>,
    pub item_price_service: Arc<ItemPriceService<PgItemPriceRepo>>,
    pub delivery_service: Arc<DeliveryService<PgDeliveryRepo>>,
    pub lot_cost_service: Arc<LotCostService<PgLotCostRepo>>,
    pub stock_query_service: Arc<StockQueryService<PgStockQueryRepo>>,
    pub lot_service: Arc<LotService<PgLotRepo>>,
    pub lot_reevaluation_service: Arc<LotReevaluationService<PgLotRepo, S3Storage>>,
    pub lot_test_service: Arc<LotTestService<PgLotRepo, S3Storage>>,
    pub spec_service: Arc<SpecService<PgSpecRepo>>,
    pub test_report_service: Arc<TestReportService<PgTestReportRepo>>,
    pub batch_record_service: Arc<BatchRecordService<PgBatchRecordRepo>>,
    pub deviation_service: Arc<CaseService<Deviations, PgCaseRepo<Deviations>>>,
    pub complaint_service: Arc<CaseService<Complaints, PgCaseRepo<Complaints>>>,
    pub document_service: Arc<CaseService<ControlledDocuments, PgCaseRepo<ControlledDocuments>>>,
    pub training_service: Arc<CaseService<Trainings, PgCaseRepo<Trainings>>>,
    pub internal_audit_service: Arc<CaseService<InternalAudits, PgCaseRepo<InternalAudits>>>,
    pub equipment_service: Arc<EquipmentService<PgEquipmentRepo>>,
    pub quality_file_service: Arc<QualityFileService<PgQualityFileRepo, S3Storage>>,
    pub company: Arc<CompanyResponse>,
    pub operation_mode_service: Arc<OperationModeService<PgOperationModeRepo>>,
    pub vendor_lot_service: Arc<VendorLotService<PgVendorLotRepo, S3Storage>>,
    pub stock_opening_service: Arc<StockOpeningService<PgStockOpeningRepo>>,
    pub stock_transfer_service: Arc<StockTransferService<PgStockTransferRepo>>,
    pub package_service: Arc<PackageService<PgPackageRepo>>,
    pub stock_issue_service: Arc<StockIssueService<PgStockIssueRepo>>,
    pub stock_adjustment_service: Arc<StockAdjustmentService<PgStockAdjustmentRepo>>,
    pub stock_count_service: Arc<StockCountService<PgStockCountRepo>>,
    pub inventory_period_service: Arc<InventoryPeriodService<PgInventoryPeriodRepo>>,
    pub stock_alert_service: Arc<StockAlertService<PgStockAlertRepo>>,
    pub bom_service: Arc<BomService<PgBomRepo>>,
    pub production_plan_service: Arc<ProductionPlanService<PgProductionPlanRepo>>,
    pub production_order_service: Arc<ProductionOrderService<PgProductionOrderRepo>>,
    pub dossier_service: Arc<DossierService<PgDossierRepo, S3Storage>>,
    pub goods_receipt_service: Arc<GoodsReceiptService<PgGoodsReceiptRepo, S3Storage>>,
    pub material_receipt_service: Arc<MaterialReceiptService<PgMaterialReceiptRepo>>,
    pub audit_log_service: Arc<AuditLogService<PgAuditLogRepo>>,
    pub notification_service: Arc<NotificationSvc>,
    pub notification_hub: NotificationHub,
    pub shutdown: watch::Receiver<bool>,
    pub pg_pool: PgPool,
    pub redis: ConnectionManager,
    pub rate_limiter: RedisRateLimiter,
}

impl AppState {
    pub async fn new(config: &AppConfig, shutdown: watch::Receiver<bool>) -> Self {
        let pg_pool = create_db_pool(&config.db_url)
            .await
            .expect("không kết nối được database");
        Self::with_pool(config, pg_pool, shutdown).await
    }

    pub async fn with_pool(
        config: &AppConfig,
        pg_pool: PgPool,
        shutdown: watch::Receiver<bool>,
    ) -> Self {
        let redis_conn = init_redis(&config.redis_url)
            .await
            .expect("Failed to connect to Redis");

        let user_repo = PgUserRepo::new(pg_pool.clone());
        let session_repo = PgSessionRepo::new(pg_pool.clone());
        let role_repo = PgRoleRepo::new(pg_pool.clone());

        let session_cache = RedisSessionCache::new(redis_conn.clone());
        let perm_cache = RedisPermissionCache::new(redis_conn.clone());
        let admin_perm_cache = perm_cache.clone();
        let rate_limiter = RedisRateLimiter::new(redis_conn.clone());

        let auth_service = Arc::new(AuthService::new(AuthServiceInit {
            user_repo,
            session_repo,
            role_repo,
            session_cache,
            perm_cache,
            rate_limiter: rate_limiter.clone(),
            token: TokenConfig::from(config),
            session: SessionConfig::from(config),
        }));

        let public_urls = PublicUrls::new(&config.storage.public_base_url);
        let user_service = Arc::new(UserService::new(
            PgUserRepo::new(pg_pool.clone()),
            PgRoleRepo::new(pg_pool.clone()),
            admin_perm_cache.clone(),
            public_urls.clone(),
        ));
        let avatar_service = Arc::new(AvatarService::new(
            PgAvatarRepo::new(pg_pool.clone()),
            S3Storage::new(&config.storage),
            public_urls.clone(),
            config.avatar_delete_delay_secs,
        ));
        let account_service = Arc::new(AccountService::new(
            PgUserRepo::new(pg_pool.clone()),
            rate_limiter.clone(),
        ));
        let session_service = Arc::new(SessionService::new(
            PgSessionRepo::new(pg_pool.clone()),
            PgUserRepo::new(pg_pool.clone()),
            PgRoleRepo::new(pg_pool.clone()),
        ));
        let role_service = Arc::new(RoleService::new(
            PgRoleRepo::new(pg_pool.clone()),
            admin_perm_cache,
        ));
        let activation_service = Arc::new(ActivationService::new(
            PgUserRepo::new(pg_pool.clone()),
            PgPasswordTokenRepo::new(pg_pool.clone()),
        ));
        let password_reset_service = Arc::new(PasswordResetService::new(
            PgUserRepo::new(pg_pool.clone()),
            PgPasswordTokenRepo::new(pg_pool.clone()),
        ));
        let location_service = Arc::new(LocationService::new(PgLocationRepo::new(pg_pool.clone())));
        let zone_service = Arc::new(ZoneService::new(PgZoneRepo::new(pg_pool.clone())));
        let bin_service = Arc::new(BinService::new(PgBinRepo::new(pg_pool.clone())));
        let uom_service = Arc::new(UomService::new(PgUomRepo::new(pg_pool.clone())));
        let item_service = Arc::new(ItemService::new(
            PgItemRepo::new(pg_pool.clone()),
            public_urls.clone(),
        ));
        let item_file_service = Arc::new(ItemFileService::new(
            PgItemFileRepo::new(pg_pool.clone()),
            S3Storage::new(&config.storage),
            public_urls,
        ));
        let vendor_service = Arc::new(VendorService::new(PgVendorRepo::new(pg_pool.clone())));
        let purchase_order_service = Arc::new(PurchaseOrderService::new(PgPurchaseOrderRepo::new(
            pg_pool.clone(),
        )));
        let customer_service = Arc::new(CustomerService::new(PgCustomerRepo::new(pg_pool.clone())));
        let sales_order_service = Arc::new(SalesOrderService::new(PgSalesOrderRepo::new(
            pg_pool.clone(),
        )));
        let customer_return_service = Arc::new(CustomerReturnService::new(
            PgCustomerReturnRepo::new(pg_pool.clone()),
        ));
        let customer_invoice_service = Arc::new(CustomerInvoiceService::new(
            PgCustomerInvoiceRepo::new(pg_pool.clone()),
        ));
        let customer_receipt_service = Arc::new(CustomerReceiptService::new(
            PgCustomerReceiptRepo::new(pg_pool.clone()),
        ));
        let receivable_service = Arc::new(ReceivableService::new(
            PgReceivableRepo::new(pg_pool.clone()),
            config.company.clone(),
        ));
        let stock_query_service = Arc::new(StockQueryService::new(PgStockQueryRepo::new(
            pg_pool.clone(),
        )));
        let lot_service = Arc::new(LotService::new(PgLotRepo::new(pg_pool.clone())));
        let lot_reevaluation_service = Arc::new(LotReevaluationService::new(
            PgLotRepo::new(pg_pool.clone()),
            S3Storage::new(&config.storage),
        ));
        let lot_test_service = Arc::new(LotTestService::new(
            PgLotRepo::new(pg_pool.clone()),
            S3Storage::new(&config.storage),
        ));
        let spec_service = Arc::new(SpecService::new(PgSpecRepo::new(pg_pool.clone())));
        let test_report_service = Arc::new(TestReportService::new(PgTestReportRepo::new(
            pg_pool.clone(),
        )));
        let batch_record_service = Arc::new(BatchRecordService::new(PgBatchRecordRepo::new(
            pg_pool.clone(),
        )));
        let deviation_service = Arc::new(CaseService::new(PgCaseRepo::new(pg_pool.clone())));
        let complaint_service = Arc::new(CaseService::new(PgCaseRepo::new(pg_pool.clone())));
        let document_service = Arc::new(CaseService::new(PgCaseRepo::new(pg_pool.clone())));
        let training_service = Arc::new(CaseService::new(PgCaseRepo::new(pg_pool.clone())));
        let internal_audit_service = Arc::new(CaseService::new(PgCaseRepo::new(pg_pool.clone())));
        let equipment_service =
            Arc::new(EquipmentService::new(PgEquipmentRepo::new(pg_pool.clone())));
        let quality_file_service = Arc::new(QualityFileService::new(
            PgQualityFileRepo::new(pg_pool.clone()),
            S3Storage::new(&config.storage),
        ));
        let operation_mode_service = Arc::new(OperationModeService::new(PgOperationModeRepo::new(
            pg_pool.clone(),
        )));
        let vendor_lot_service = Arc::new(VendorLotService::new(
            PgVendorLotRepo::new(pg_pool.clone()),
            S3Storage::new(&config.storage),
        ));
        let stock_opening_service = Arc::new(StockOpeningService::new(PgStockOpeningRepo::new(
            pg_pool.clone(),
        )));
        let stock_transfer_service = Arc::new(StockTransferService::new(PgStockTransferRepo::new(
            pg_pool.clone(),
        )));
        let package_service = Arc::new(PackageService::new(PgPackageRepo::new(pg_pool.clone())));
        let stock_issue_service = Arc::new(StockIssueService::new(PgStockIssueRepo::new(
            pg_pool.clone(),
        )));
        let stock_adjustment_service = Arc::new(StockAdjustmentService::new(
            PgStockAdjustmentRepo::new(pg_pool.clone()),
        ));
        let stock_count_service = Arc::new(StockCountService::new(PgStockCountRepo::new(
            pg_pool.clone(),
        )));
        let inventory_period_service = Arc::new(InventoryPeriodService::new(
            PgInventoryPeriodRepo::new(pg_pool.clone()),
        ));
        let stock_alert_service = Arc::new(StockAlertService::new(
            PgStockAlertRepo::new(pg_pool.clone()),
            alert_settings(&config.stock_alerts),
        ));
        let bom_service = Arc::new(BomService::new(PgBomRepo::new(pg_pool.clone())));
        let production_plan_service = Arc::new(ProductionPlanService::new(
            PgProductionPlanRepo::new(pg_pool.clone()),
        ));
        let production_order_service = Arc::new(ProductionOrderService::new(
            PgProductionOrderRepo::new(pg_pool.clone()),
        ));
        let vendor_invoice_service = Arc::new(VendorInvoiceService::new(
            PgVendorInvoiceRepo::new(
                pg_pool.clone(),
                config.vendor_invoice_price_tolerance_pct,
                config.vendor_invoice_qty_tolerance_pct,
            ),
            S3Storage::new(&config.storage),
        ));
        let vendor_payment_service = Arc::new(VendorPaymentService::new(PgVendorPaymentRepo::new(
            pg_pool.clone(),
        )));
        let payable_service = Arc::new(PayableService::new(PgPayableRepo::new(pg_pool.clone())));
        let item_price_service =
            Arc::new(ItemPriceService::new(PgItemPriceRepo::new(pg_pool.clone())));
        let delivery_service = Arc::new(DeliveryService::new(
            PgDeliveryRepo::new(pg_pool.clone()),
            &config.company,
            config.web_app_url.clone(),
        ));
        let lot_cost_service = Arc::new(LotCostService::new(PgLotCostRepo::new(pg_pool.clone())));
        let dossier_service = Arc::new(DossierService::new(
            PgDossierRepo::new(pg_pool.clone()),
            S3Storage::new(&config.storage),
        ));
        let goods_receipt_service = Arc::new(GoodsReceiptService::new(
            PgGoodsReceiptRepo::new(pg_pool.clone(), config.gr_over_receipt_pct),
            S3Storage::new(&config.storage),
        ));
        let material_receipt_service = Arc::new(MaterialReceiptService::new(
            PgMaterialReceiptRepo::new(pg_pool.clone()),
        ));
        let audit_log_service =
            Arc::new(AuditLogService::new(PgAuditLogRepo::new(pg_pool.clone())));
        let notification_service = Arc::new(NotificationService::new(
            PgNotificationRepo::new(pg_pool.clone()),
            RedisNotificationPublisher::new(redis_conn.clone()),
        ));
        let signals =
            spawn_subscriber(&config.redis_url, shutdown.clone()).expect("REDIS_URL không hợp lệ");
        let notification_hub = NotificationHub::start(notification_service.clone(), signals);

        Self {
            config: Arc::new(config.to_owned()),
            auth_service,
            user_service,
            account_service,
            session_service,
            avatar_service,
            role_service,
            activation_service,
            password_reset_service,
            location_service,
            zone_service,
            bin_service,
            uom_service,
            item_service,
            item_file_service,
            vendor_service,
            purchase_order_service,
            customer_service,
            sales_order_service,
            customer_return_service,
            customer_invoice_service,
            customer_receipt_service,
            receivable_service,
            vendor_invoice_service,
            vendor_payment_service,
            payable_service,
            item_price_service,
            delivery_service,
            lot_cost_service,
            stock_query_service,
            lot_service,
            lot_reevaluation_service,
            lot_test_service,
            spec_service,
            test_report_service,
            batch_record_service,
            deviation_service,
            complaint_service,
            document_service,
            training_service,
            internal_audit_service,
            equipment_service,
            quality_file_service,
            company: Arc::new((&config.company).into()),
            operation_mode_service,
            vendor_lot_service,
            stock_opening_service,
            stock_transfer_service,
            package_service,
            stock_issue_service,
            stock_adjustment_service,
            stock_count_service,
            inventory_period_service,
            stock_alert_service,
            bom_service,
            production_plan_service,
            production_order_service,
            dossier_service,
            goods_receipt_service,
            material_receipt_service,
            audit_log_service,
            notification_service,
            notification_hub,
            shutdown,
            pg_pool,
            redis: redis_conn,
            rate_limiter,
        }
    }
}
