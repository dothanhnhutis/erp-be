use domain::{
    errors::DomainError,
    repositories::{
        CHK_ROLE_GRANTABLE_ROLES_ACYCLIC, CHK_ROLE_GRANTABLE_ROLES_NOT_SELF,
        CHK_ROLE_GRANTABLE_ROLES_NOT_SYSTEM, CHK_ROLES_SYSTEM_PROTECTED,
        FK_ROLE_GRANTABLE_ROLES_GRANTABLE, FK_ROLE_PERMISSIONS_PERMISSION, FK_USER_ROLES_ROLE,
        RepoError,
        bom::{CHK_BOM_LINES_NO_CYCLE, CHK_BOMS_APPROVER, EX_BOMS_ACTIVE_PERIOD},
        customer_invoice::{
            CHK_CUSTOMER_INVOICES_DUE_DATE, CHK_CUSTOMER_INVOICES_NUMBER,
            CHK_CUSTOMER_INVOICES_VND_RATE, UIDX_CUSTOMER_INVOICES_SERIES_NUMBER,
            UQ_CUSTOMER_INVOICES_INVOICE_NUMBER,
        },
        customer_receipt::{
            CHK_CUSTOMER_RECEIPTS_APPROVER, CHK_CUSTOMER_RECEIPTS_VND_RATE,
            UQ_CUSTOMER_RECEIPTS_RECEIPT_NUMBER,
        },
        goods_receipt::{
            CHK_GOODS_RECEIPTS_INVOICE, CHK_GOODS_RECEIPTS_SELLER, CHK_GOODS_RECEIPTS_VND_RATE,
            UQ_GOODS_RECEIPTS_GR_NUMBER,
        },
        inventory_period::CHK_INVENTORY_MOVEMENTS_PERIOD_CLOSED,
        item::{
            CHK_ITEMS_UNTRACKED_NO_LOT_QC, CHK_ITEMS_UNTRACKED_NO_SHELF_LIFE,
            CHK_ITEMS_UNTRACKED_NO_STOCK_LEVELS, CHK_UOMS_SYSTEM_PROTECTED, FK_CONVERSIONS_ITEM,
            FK_CONVERSIONS_UOM, FK_ITEMS_BASE_UOM, UQ_ITEMS_CODE, UQ_UOMS_CODE,
        },
        item_file::{CHK_ITEM_DOCUMENTS_EXPIRES_ON, FK_ITEM_DOCUMENTS_VENDOR},
        production::{
            CHK_LOTS_OWN_DATES, CHK_STOCK_BALANCES_RESERVED, UQ_PRODUCTION_ORDERS_BATCH_NO,
        },
        purchasing::{
            CHK_PURCHASE_ORDERS_EXPECTED_DELIVERY_DATE, CHK_PURCHASE_ORDERS_VND_RATE,
            FK_PURCHASE_ORDER_LINES_ITEM, FK_PURCHASE_ORDER_LINES_UOM, FK_PURCHASE_ORDERS_VENDOR,
            FK_VENDOR_ITEMS_ITEM, FK_VENDOR_ITEMS_VENDOR, UQ_PURCHASE_ORDERS_PO_NUMBER,
            UQ_VENDOR_ITEMS_VENDOR_ITEM_CODE, UQ_VENDORS_CODE,
        },
        sales::{
            CHK_SALES_ORDER_LINES_DELIVERED, CHK_SALES_ORDER_LINES_RETURNED,
            CHK_SALES_ORDERS_EXPECTED_DELIVERY_DATE, CHK_SALES_ORDERS_VND_RATE,
            FK_SALES_ORDER_LINES_ITEM, FK_SALES_ORDER_LINES_UOM, FK_SALES_ORDERS_CUSTOMER,
            UIDX_CUSTOMER_ADDRESSES_DEFAULT, UQ_CUSTOMERS_CODE, UQ_SALES_ORDERS_SO_NUMBER,
        },
        stock::{
            CHK_INVENTORY_MOVEMENTS_STOCK_TRACKED, CHK_STOCK_BALANCES_QTY,
            CHK_VENDOR_LOTS_EXPIRY_AFTER_MFG, UQ_VENDOR_LOTS_ITEM_VENDOR_CODE_DATES,
        },
        stock_issue::{
            CHK_STOCK_ISSUES_PRODUCTION_ORDER, CHK_STOCK_ISSUES_RETURN_VENDOR,
            CHK_STOCK_ISSUES_SALE_FIELDS, FK_STOCK_ISSUES_PRODUCTION_ORDER, FK_STOCK_ISSUES_VENDOR,
        },
        stock_opening::UQ_LOTS_LOT_CODE,
        vendor_invoice::{
            CHK_LOT_COST_ADJUSTMENTS_COST, CHK_LOT_COST_ADJUSTMENTS_PERIOD_CLOSED,
            CHK_VENDOR_INVOICES_DUE_DATE, CHK_VENDOR_INVOICES_VND_RATE,
            UQ_VENDOR_INVOICES_INVOICE_NUMBER, UQ_VENDOR_INVOICES_VENDOR_NUMBER,
        },
        vendor_payment::{
            CHK_VENDOR_PAYMENTS_APPROVER, CHK_VENDOR_PAYMENTS_VND_RATE,
            UQ_VENDOR_PAYMENTS_PAYMENT_NUMBER,
        },
        warehouse::{
            FK_BINS_ZONE, FK_ZONES_LOCATION, UQ_BINS_ZONE_CODE, UQ_LOCATIONS_CODE,
            UQ_ZONES_LOCATION_CODE,
        },
    },
};
use thiserror::Error;

use crate::services::{
    purchasing::{
        vendor_invoice::{COST_BELOW_ZERO, DUE_BEFORE_INVOICE, DUPLICATE_SUPPLIER_NUMBER},
        vendor_payment::PAYMENT_SELF_APPROVAL,
    },
    sales::customer_invoice::{
        CI_DUE_BEFORE_INVOICE, CI_DUPLICATE_NUMBER, CI_SERIES_WITHOUT_NUMBER,
    },
    sales::customer_receipt::RECEIPT_SELF_APPROVAL,
    stock::{
        issue::{PRODUCTION_ORDER_RULE, RETURN_TARGET_REQUIRED, SALE_FIELDS_NOT_ALLOWED},
        receipt::{INVOICE_CHECK_FAILED, SELLER_REQUIRED},
        vendor_lot::EXPIRY_NOT_AFTER_MFG,
    },
};

pub const ROLE_NOT_ASSIGNABLE: &str = "Vai trò không tồn tại hoặc đã bị vô hiệu hoá";

pub const SYSTEM_ROLE_PROTECTED: &str =
    "Vai trò hệ thống chỉ được đổi tên và mô tả; không thể đổi quyền, vô hiệu hoá hoặc xoá";

pub const OVER_DELIVERY: &str = "Số lượng giao vượt số còn lại của đơn bán; hãy tải lại đơn";
pub const OVER_RETURN: &str = "Số lượng trả vượt số đã giao của đơn bán; hãy tải lại đơn";

pub const PERMISSION_NOT_FOUND: &str = "Quyền không tồn tại";

pub const SYSTEM_UOM_PROTECTED: &str = "Đơn vị tính chuẩn chỉ được đổi tên và bật/tắt; \
     không thể xoá hoặc đổi mã, nhóm, tỉ lệ";

pub const UOM_NOT_FOUND: &str = "Không tìm thấy đơn vị tính";

pub const UNTRACKED_NO_LOT_QC: &str = "Hàng không quản lý tồn kho không theo lô và không kiểm nhập";
pub const UNTRACKED_NO_STOCK_LEVELS: &str = "Hàng không quản lý tồn kho không đặt được tồn tối \
     thiểu, lượng đặt gợi ý, số ngày cảnh báo hạn dùng và số tháng hạn dùng";

pub const UNTRACKED_NO_SHELF_LIFE: &str =
    "Hàng không quản lý tồn kho không đặt được số tháng hạn dùng";
pub const STOCK_RESERVED: &str = "Hàng đang được giữ cho lệnh sản xuất (hoặc vừa bị chứng từ khác \
     lấy); nhả phần giữ ở lệnh sản xuất hoặc tải lại rồi thử lại";
pub const LOT_HAS_OWN_DATES: &str =
    "Lô tự sản xuất có NSX / hạn dùng riêng, không gắn lô nhà cung cấp được";
pub const BOM_CYCLE: &str =
    "Công thức tạo vòng lặp: một thành phần (ở cấp nào đó) lại dùng chính hàng ra";
pub const BOM_PERIOD_OVERLAP: &str = "Đã có công thức đang dùng của hàng này chồng khoảng hiệu \
     lực; ngưng công thức đó hoặc đổi ngày hiệu lực";
pub const BOM_SELF_APPROVAL: &str = "Người duyệt công thức phải khác người lập và người gửi duyệt";
pub const BATCH_NO_TAKEN: &str = "Số lô ra đã được dùng (lô có sẵn hoặc lệnh sản xuất khác)";

pub const NUMERIC_OVERFLOW: &str = "Số lượng hoặc số tiền vượt giới hạn cho phép";

pub const VND_RATE_MUST_BE_ONE: &str = "Tiền VND luôn có tỉ giá 1";
pub const EXPECTED_DATE_BEFORE_ORDER: &str = "Ngày giao dự kiến không được trước ngày đặt hàng";
pub const DOCUMENT_EXPIRES_BEFORE_ISSUED: &str =
    "Ngày hết hạn của tài liệu không được trước ngày ban hành";
pub const LINES_CHANGED: &str =
    "Các dòng của phiếu vừa thay đổi; hãy tải lại phiếu rồi sắp xếp lại";
pub const STOCK_INSUFFICIENT: &str =
    "Không đủ tồn kho (hàng vừa được chứng từ khác xuất / chuyển); hãy tải lại rồi thử lại";
pub const ITEM_NOT_STOCK_TRACKED: &str = "Hàng hoá không quản lý tồn kho, không ghi sổ kho được";
pub const PERIOD_CLOSED: &str = "Ngày chứng từ thuộc kỳ kho đã khoá sổ; chọn ngày trong kỳ đang \
     mở, hoặc nhờ kế toán mở lại kỳ";

#[derive(Debug, Error)]
pub enum AppError {
    #[error("Validation error: {0}")]
    Validation(String),

    #[error("Not found: {0}")]
    NotFound(String),

    #[error("Unauthorized: {0}")]
    Unauthorized(String),

    #[error("Forbidden: {0}")]
    Forbidden(String),

    #[error("Conflict error: {0}")]
    Conflict(String),

    #[error("Stale data: {0}")]
    Stale(String),

    #[error("Too many requests: {message}")]
    TooManyRequests {
        message: String,
        retry_after_secs: u64,
    },

    #[error("Internal error: {0}")]
    Internal(String),
}

impl From<DomainError> for AppError {
    fn from(e: DomainError) -> Self {
        match e {
            DomainError::InvalidEmail(m)
            | DomainError::InvalidUserStatus(m)
            | DomainError::InvalidDeviceType(m)
            | DomainError::InvalidRoleStatus(m)
            | DomainError::InvalidZoneType(m)
            | DomainError::InvalidBinType(m)
            | DomainError::InvalidUomDimension(m)
            | DomainError::InvalidItemType(m)
            | DomainError::InvalidPoStatus(m)
            | DomainError::InvalidSoStatus(m)
            | DomainError::InvalidCurrency(m)
            | DomainError::InvalidDocType(m)
            | DomainError::InvalidDatePrecision(m)
            | DomainError::InvalidPartialDate(m)
            | DomainError::InvalidLotStatus(m)
            | DomainError::InvalidMovementType(m)
            | DomainError::InvalidStockDocKind(m)
            | DomainError::InvalidStockDocStatus(m)
            | DomainError::InvalidGrSourceType(m)
            | DomainError::InvalidNotificationType(m)
            | DomainError::InvalidNotificationSeverity(m)
            | DomainError::InvalidNotificationEntity(m)
            | DomainError::InvalidPackageStatus(m)
            | DomainError::InvalidIssueType(m)
            | DomainError::InvalidOperationMode(m)
            | DomainError::InvalidReceiptCheck(m)
            | DomainError::InvalidAdjustmentReason(m)
            | DomainError::InvalidCountStatus(m)
            | DomainError::InvalidPeriodMonth(m)
            | DomainError::InvalidPeriodStatus(m)
            | DomainError::InvalidPeriodAction(m)
            | DomainError::InvalidDocumentAction(m)
            | DomainError::InvalidProductionType(m)
            | DomainError::InvalidBomStatus(m)
            | DomainError::InvalidProductionOrderStatus(m)
            | DomainError::InvalidReservationStatus(m)
            | DomainError::InvalidInvoiceStatus(m)
            | DomainError::InvalidMatchStatus(m)
            | DomainError::InvalidInvoiceLineType(m)
            | DomainError::InvalidPaymentStatus(m)
            | DomainError::InvalidPaymentMethod(m)
            | DomainError::InvalidReevaluation(m)
            | DomainError::InvalidAuditAction(m)
            | DomainError::InvalidReturnDecision(m)
            | DomainError::InvalidCustomerInvoiceKind(m)
            | DomainError::InvalidCustomerInvoiceStatus(m)
            | DomainError::InvalidSettlementSource(m)
            | DomainError::InvalidDeliveryStatus(m)
            | DomainError::InvalidPlanStatus(m)
            | DomainError::InvalidPlanAction(m)
            | DomainError::InvalidPasswordTokenType(m)
            | DomainError::RevokedPasswordToken(m) => AppError::Validation(m),
            DomainError::Conflict(m) => AppError::Conflict(m),
        }
    }
}

impl From<RepoError> for AppError {
    fn from(e: RepoError) -> Self {
        match e {
            RepoError::NotFound => AppError::NotFound("Không tìm thấy".into()),
            RepoError::UniqueViolation(c) => {
                let msg = match c.as_str() {
                    "idx_users_email_unique" => "Email đã được sử dụng",
                    "uq_roles_name" => "Tên vai trò đã tồn tại",
                    UQ_LOCATIONS_CODE => "Mã kho đã tồn tại",
                    UQ_ZONES_LOCATION_CODE => "Mã khu vực đã tồn tại trong kho này",
                    UQ_BINS_ZONE_CODE => "Mã vị trí đã tồn tại trong khu vực này",
                    UQ_UOMS_CODE => "Mã đơn vị tính đã tồn tại",
                    UQ_ITEMS_CODE => "Mã hàng hoá đã tồn tại",
                    UQ_VENDORS_CODE => "Mã nhà cung cấp đã tồn tại",
                    UQ_VENDOR_ITEMS_VENDOR_ITEM_CODE => {
                        "Mã hàng của NCC đã dùng cho hàng khác của nhà cung cấp này"
                    }
                    UQ_CUSTOMERS_CODE => "Mã khách hàng đã tồn tại",
                    UIDX_CUSTOMER_ADDRESSES_DEFAULT => {
                        "Khách hàng vừa có địa chỉ mặc định khác; hãy tải lại và thử lại"
                    }
                    UQ_SALES_ORDERS_SO_NUMBER => "Số đơn bán hàng đã tồn tại",
                    UQ_PURCHASE_ORDERS_PO_NUMBER => "Số phiếu mua hàng đã tồn tại",
                    UQ_GOODS_RECEIPTS_GR_NUMBER => "Số phiếu nhập kho đã tồn tại",
                    UQ_VENDOR_LOTS_ITEM_VENDOR_CODE_DATES => {
                        "Lô NCC cùng số lô, ngày sản xuất và hạn dùng đã được khai báo cho hàng \
                         hoá và nhà cung cấp này"
                    }
                    UQ_LOTS_LOT_CODE => {
                        "Mã lô vừa được chứng từ khác ghi sổ; hãy đổi mã lô hoặc tải lại phiếu"
                    }
                    UQ_PRODUCTION_ORDERS_BATCH_NO => BATCH_NO_TAKEN,
                    UQ_VENDOR_INVOICES_VENDOR_NUMBER => DUPLICATE_SUPPLIER_NUMBER,
                    UQ_VENDOR_INVOICES_INVOICE_NUMBER => "Số hoá đơn nội bộ đã tồn tại",
                    UQ_VENDOR_PAYMENTS_PAYMENT_NUMBER => "Số phiếu chi đã tồn tại",
                    UQ_CUSTOMER_INVOICES_INVOICE_NUMBER => "Số chứng từ hoá đơn bán đã tồn tại",
                    UIDX_CUSTOMER_INVOICES_SERIES_NUMBER => CI_DUPLICATE_NUMBER,
                    UQ_CUSTOMER_RECEIPTS_RECEIPT_NUMBER => "Số phiếu thu đã tồn tại",
                    _ => "Dữ liệu đã tồn tại",
                };
                AppError::Conflict(msg.into())
            }
            RepoError::ForeignKeyViolation(c) => {
                let msg = match c.as_str() {
                    FK_USER_ROLES_ROLE => ROLE_NOT_ASSIGNABLE,
                    FK_ROLE_PERMISSIONS_PERMISSION => PERMISSION_NOT_FOUND,
                    FK_ROLE_GRANTABLE_ROLES_GRANTABLE => {
                        "Vai trò được phép gán không tồn tại hoặc đã ngưng sử dụng"
                    }
                    FK_ZONES_LOCATION => "Kho không tồn tại",
                    FK_BINS_ZONE => "Khu vực không tồn tại",
                    FK_ITEMS_BASE_UOM | FK_CONVERSIONS_UOM => "Đơn vị tính không tồn tại",
                    FK_SALES_ORDERS_CUSTOMER => "Khách hàng không tồn tại",
                    FK_CONVERSIONS_ITEM
                    | FK_VENDOR_ITEMS_ITEM
                    | FK_PURCHASE_ORDER_LINES_ITEM
                    | FK_SALES_ORDER_LINES_ITEM => "Hàng hoá không tồn tại",
                    FK_PURCHASE_ORDER_LINES_UOM | FK_SALES_ORDER_LINES_UOM => {
                        "Đơn vị tính không tồn tại"
                    }
                    FK_VENDOR_ITEMS_VENDOR
                    | FK_PURCHASE_ORDERS_VENDOR
                    | FK_ITEM_DOCUMENTS_VENDOR
                    | FK_STOCK_ISSUES_VENDOR => "Nhà cung cấp không tồn tại",
                    FK_STOCK_ISSUES_PRODUCTION_ORDER => "Lệnh sản xuất không tồn tại",
                    _ => "Tham chiếu không hợp lệ",
                };
                AppError::Validation(msg.into())
            }
            RepoError::CheckViolation(c) if c == CHK_ROLES_SYSTEM_PROTECTED => {
                AppError::Conflict(SYSTEM_ROLE_PROTECTED.into())
            }
            RepoError::CheckViolation(c) if c == CHK_ROLE_GRANTABLE_ROLES_ACYCLIC => {
                AppError::Validation(
                    "Không thể cho phép gán vai trò này: sẽ tạo vòng (vai trò kia đã được gán \
                     vai trò này, trực tiếp hoặc gián tiếp)"
                        .into(),
                )
            }
            RepoError::CheckViolation(c) if c == CHK_ROLE_GRANTABLE_ROLES_NOT_SYSTEM => {
                AppError::Validation("Không thể cho phép gán vai trò hệ thống".into())
            }
            RepoError::CheckViolation(c) if c == CHK_ROLE_GRANTABLE_ROLES_NOT_SELF => {
                AppError::Validation("Vai trò không thể được phép gán chính nó".into())
            }
            RepoError::CheckViolation(c) if c == CHK_UOMS_SYSTEM_PROTECTED => {
                AppError::Conflict(SYSTEM_UOM_PROTECTED.into())
            }
            RepoError::CheckViolation(c) if c == CHK_ITEMS_UNTRACKED_NO_LOT_QC => {
                AppError::Validation(UNTRACKED_NO_LOT_QC.into())
            }
            RepoError::CheckViolation(c) if c == CHK_ITEMS_UNTRACKED_NO_STOCK_LEVELS => {
                AppError::Validation(UNTRACKED_NO_STOCK_LEVELS.into())
            }
            RepoError::CheckViolation(c) if c == CHK_ITEMS_UNTRACKED_NO_SHELF_LIFE => {
                AppError::Validation(UNTRACKED_NO_SHELF_LIFE.into())
            }
            RepoError::CheckViolation(c) if c == CHK_STOCK_BALANCES_RESERVED => {
                AppError::Conflict(STOCK_RESERVED.into())
            }
            RepoError::CheckViolation(c) if c == CHK_LOTS_OWN_DATES => {
                AppError::Validation(LOT_HAS_OWN_DATES.into())
            }
            RepoError::CheckViolation(c) if c == CHK_BOM_LINES_NO_CYCLE => {
                AppError::Validation(BOM_CYCLE.into())
            }
            RepoError::CheckViolation(c) if c == EX_BOMS_ACTIVE_PERIOD => {
                AppError::Conflict(BOM_PERIOD_OVERLAP.into())
            }
            RepoError::CheckViolation(c) if c == CHK_BOMS_APPROVER => {
                AppError::Conflict(BOM_SELF_APPROVAL.into())
            }
            RepoError::CheckViolation(c)
                if c == CHK_PURCHASE_ORDERS_VND_RATE
                    || c == CHK_SALES_ORDERS_VND_RATE
                    || c == CHK_GOODS_RECEIPTS_VND_RATE
                    || c == CHK_VENDOR_INVOICES_VND_RATE
                    || c == CHK_VENDOR_PAYMENTS_VND_RATE
                    || c == CHK_CUSTOMER_INVOICES_VND_RATE
                    || c == CHK_CUSTOMER_RECEIPTS_VND_RATE =>
            {
                AppError::Validation(VND_RATE_MUST_BE_ONE.into())
            }
            RepoError::CheckViolation(c) if c == CHK_SALES_ORDER_LINES_DELIVERED => {
                AppError::Conflict(OVER_DELIVERY.into())
            }
            RepoError::CheckViolation(c) if c == CHK_SALES_ORDER_LINES_RETURNED => {
                AppError::Conflict(OVER_RETURN.into())
            }
            RepoError::CheckViolation(c)
                if c == CHK_PURCHASE_ORDERS_EXPECTED_DELIVERY_DATE
                    || c == CHK_SALES_ORDERS_EXPECTED_DELIVERY_DATE =>
            {
                AppError::Validation(EXPECTED_DATE_BEFORE_ORDER.into())
            }
            RepoError::CheckViolation(c) if c == CHK_GOODS_RECEIPTS_INVOICE => {
                AppError::Validation(INVOICE_CHECK_FAILED.into())
            }
            RepoError::CheckViolation(c) if c == CHK_GOODS_RECEIPTS_SELLER => {
                AppError::Validation(SELLER_REQUIRED.into())
            }
            RepoError::CheckViolation(c) if c == CHK_STOCK_ISSUES_PRODUCTION_ORDER => {
                AppError::Validation(PRODUCTION_ORDER_RULE.into())
            }
            RepoError::CheckViolation(c) if c == CHK_STOCK_ISSUES_SALE_FIELDS => {
                AppError::Validation(SALE_FIELDS_NOT_ALLOWED.into())
            }
            RepoError::CheckViolation(c) if c == CHK_STOCK_ISSUES_RETURN_VENDOR => {
                AppError::Validation(RETURN_TARGET_REQUIRED.into())
            }
            RepoError::CheckViolation(c) if c == CHK_VENDOR_LOTS_EXPIRY_AFTER_MFG => {
                AppError::Validation(EXPIRY_NOT_AFTER_MFG.into())
            }
            RepoError::CheckViolation(c) if c == CHK_ITEM_DOCUMENTS_EXPIRES_ON => {
                AppError::Validation(DOCUMENT_EXPIRES_BEFORE_ISSUED.into())
            }
            RepoError::CheckViolation(c) if c == CHK_STOCK_BALANCES_QTY => {
                AppError::Conflict(STOCK_INSUFFICIENT.into())
            }
            RepoError::CheckViolation(c) if c == CHK_INVENTORY_MOVEMENTS_STOCK_TRACKED => {
                AppError::Validation(ITEM_NOT_STOCK_TRACKED.into())
            }
            RepoError::CheckViolation(c)
                if c == CHK_INVENTORY_MOVEMENTS_PERIOD_CLOSED
                    || c == CHK_LOT_COST_ADJUSTMENTS_PERIOD_CLOSED =>
            {
                AppError::Conflict(PERIOD_CLOSED.into())
            }
            RepoError::CheckViolation(c) if c == CHK_LOT_COST_ADJUSTMENTS_COST => {
                AppError::Conflict(COST_BELOW_ZERO.into())
            }
            RepoError::CheckViolation(c) if c == CHK_VENDOR_PAYMENTS_APPROVER => {
                AppError::Forbidden(PAYMENT_SELF_APPROVAL.into())
            }
            RepoError::CheckViolation(c) if c == CHK_CUSTOMER_RECEIPTS_APPROVER => {
                AppError::Forbidden(RECEIPT_SELF_APPROVAL.into())
            }
            RepoError::CheckViolation(c) if c == CHK_VENDOR_INVOICES_DUE_DATE => {
                AppError::Validation(DUE_BEFORE_INVOICE.into())
            }
            RepoError::CheckViolation(c) if c == CHK_CUSTOMER_INVOICES_DUE_DATE => {
                AppError::Validation(CI_DUE_BEFORE_INVOICE.into())
            }
            RepoError::CheckViolation(c) if c == CHK_CUSTOMER_INVOICES_NUMBER => {
                AppError::Validation(CI_SERIES_WITHOUT_NUMBER.into())
            }
            RepoError::CheckViolation(c) => AppError::Internal(format!("vi phạm ràng buộc {c}")),
            RepoError::NumericOverflow => AppError::Validation(NUMERIC_OVERFLOW.into()),
            RepoError::Mapping(d) => AppError::Internal(d.to_string()),
            RepoError::Unexpected(err) => AppError::Internal(err.to_string()),
        }
    }
}
