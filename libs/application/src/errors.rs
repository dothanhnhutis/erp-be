use domain::{
    errors::DomainError,
    repositories::{
        CHK_ROLES_SYSTEM_PROTECTED, FK_ROLE_PERMISSIONS_PERMISSION, FK_USER_ROLES_ROLE, RepoError,
        goods_receipt::{
            CHK_GOODS_RECEIPTS_INVOICE, CHK_GOODS_RECEIPTS_SELLER, CHK_GOODS_RECEIPTS_VND_RATE,
            UQ_GOODS_RECEIPTS_GR_NUMBER,
        },
        item::{
            CHK_ITEMS_UNTRACKED_NO_LOT_QC, CHK_UOMS_SYSTEM_PROTECTED, FK_CONVERSIONS_ITEM,
            FK_CONVERSIONS_UOM, FK_ITEMS_BASE_UOM, UQ_ITEMS_CODE, UQ_UOMS_CODE,
        },
        item_file::{CHK_ITEM_DOCUMENTS_EXPIRES_ON, FK_ITEM_DOCUMENTS_VENDOR},
        purchasing::{
            CHK_PURCHASE_ORDERS_EXPECTED_DELIVERY_DATE, CHK_PURCHASE_ORDERS_VND_RATE,
            FK_PURCHASE_ORDER_LINES_ITEM, FK_PURCHASE_ORDER_LINES_UOM, FK_PURCHASE_ORDERS_VENDOR,
            FK_VENDOR_ITEMS_ITEM, FK_VENDOR_ITEMS_VENDOR, UQ_PURCHASE_ORDERS_PO_NUMBER,
            UQ_VENDORS_CODE,
        },
        stock::{
            CHK_INVENTORY_MOVEMENTS_STOCK_TRACKED, CHK_STOCK_BALANCES_QTY,
            CHK_VENDOR_LOTS_EXPIRY_AFTER_MFG, UQ_VENDOR_LOTS_ITEM_VENDOR_CODE,
        },
        stock_issue::{
            CHK_STOCK_ISSUES_BATCH_REF, CHK_STOCK_ISSUES_RETURN_VENDOR, FK_STOCK_ISSUES_VENDOR,
        },
        stock_opening::UQ_LOTS_LOT_CODE,
        warehouse::{
            FK_BINS_ZONE, FK_ZONES_LOCATION, UQ_BINS_ZONE_CODE, UQ_LOCATIONS_CODE,
            UQ_ZONES_LOCATION_CODE,
        },
    },
};
use thiserror::Error;

use crate::services::stock::{
    issue::{BATCH_REF_REQUIRED, RETURN_TARGET_REQUIRED},
    receipt::{INVOICE_CHECK_FAILED, SELLER_REQUIRED},
    vendor_lot::EXPIRY_NOT_AFTER_MFG,
};

/// Gán role không tồn tại / đã vô hiệu hoá / đã xoá.
pub const ROLE_NOT_ASSIGNABLE: &str = "Vai trò không tồn tại hoặc đã bị vô hiệu hoá";

/// Đổi quyền / trạng thái / xoá vai trò hệ thống (vd Super Admin).
pub const SYSTEM_ROLE_PROTECTED: &str =
    "Vai trò hệ thống chỉ được đổi tên và mô tả; không thể đổi quyền, vô hiệu hoá hoặc xoá";

pub const PERMISSION_NOT_FOUND: &str = "Quyền không tồn tại";

/// Xoá / đổi mã, nhóm, tỉ lệ của đơn vị tính chuẩn (do `erp-seeder system` tạo).
pub const SYSTEM_UOM_PROTECTED: &str = "Đơn vị tính chuẩn chỉ được đổi tên và bật/tắt; \
     không thể xoá hoặc đổi mã, nhóm, tỉ lệ";

pub const UOM_NOT_FOUND: &str = "Không tìm thấy đơn vị tính";

/// Hàng không quản lý tồn kho (vd nước RO) bật theo lô / kiểm nhập.
pub const UNTRACKED_NO_LOT_QC: &str = "Hàng không quản lý tồn kho không theo lô và không kiểm nhập";

/// Số vượt độ chính xác của cột (vd tổng tiền phiếu do trigger cộng dồn).
pub const NUMERIC_OVERFLOW: &str = "Số lượng hoặc số tiền vượt giới hạn cho phép";

pub const VND_RATE_MUST_BE_ONE: &str = "Tiền VND luôn có tỉ giá 1";
pub const EXPECTED_DATE_BEFORE_ORDER: &str = "Ngày giao dự kiến không được trước ngày đặt hàng";
pub const DOCUMENT_EXPIRES_BEFORE_ISSUED: &str =
    "Ngày hết hạn của tài liệu không được trước ngày ban hành";
pub const STOCK_INSUFFICIENT: &str =
    "Không đủ tồn kho (hàng vừa được chứng từ khác xuất / chuyển); hãy tải lại rồi thử lại";
pub const ITEM_NOT_STOCK_TRACKED: &str = "Hàng hoá không quản lý tồn kho, không ghi sổ kho được";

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

    /// Gọi quá dày; client nên đợi `retry_after_secs` giây (HTTP 429 + `Retry-After`).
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
            | DomainError::InvalidAdjustmentReason(m)
            | DomainError::InvalidCountStatus(m)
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
                    // Bộ đếm cấp số tuần tự → chỉ trùng khi dữ liệu bị sửa tay.
                    UQ_PURCHASE_ORDERS_PO_NUMBER => "Số phiếu mua hàng đã tồn tại",
                    UQ_GOODS_RECEIPTS_GR_NUMBER => "Số phiếu nhập kho đã tồn tại",
                    UQ_VENDOR_LOTS_ITEM_VENDOR_CODE => {
                        "Số lô NCC này đã được khai báo cho hàng hoá và nhà cung cấp này"
                    }
                    // Hai chứng từ ghi sổ đồng thời cùng tạo một mã lô mới.
                    UQ_LOTS_LOT_CODE => {
                        "Mã lô vừa được chứng từ khác ghi sổ; hãy đổi mã lô hoặc tải lại phiếu"
                    }
                    _ => "Dữ liệu đã tồn tại",
                };
                AppError::Conflict(msg.into())
            }
            RepoError::ForeignKeyViolation(c) => {
                let msg = match c.as_str() {
                    FK_USER_ROLES_ROLE => ROLE_NOT_ASSIGNABLE,
                    FK_ROLE_PERMISSIONS_PERMISSION => PERMISSION_NOT_FOUND,
                    FK_ZONES_LOCATION => "Kho không tồn tại",
                    FK_BINS_ZONE => "Khu vực không tồn tại",
                    FK_ITEMS_BASE_UOM | FK_CONVERSIONS_UOM => "Đơn vị tính không tồn tại",
                    FK_CONVERSIONS_ITEM | FK_VENDOR_ITEMS_ITEM | FK_PURCHASE_ORDER_LINES_ITEM => {
                        "Hàng hoá không tồn tại"
                    }
                    FK_PURCHASE_ORDER_LINES_UOM => "Đơn vị tính không tồn tại",
                    FK_VENDOR_ITEMS_VENDOR
                    | FK_PURCHASE_ORDERS_VENDOR
                    | FK_ITEM_DOCUMENTS_VENDOR
                    | FK_STOCK_ISSUES_VENDOR => "Nhà cung cấp không tồn tại",
                    _ => "Tham chiếu không hợp lệ",
                };
                AppError::Validation(msg.into())
            }
            // Trigger bảo vệ vai trò / đơn vị tính hệ thống là lớp chặn cuối; ràng buộc khác vi
            // phạm = lỗi code.
            RepoError::CheckViolation(c) if c == CHK_ROLES_SYSTEM_PROTECTED => {
                AppError::Conflict(SYSTEM_ROLE_PROTECTED.into())
            }
            RepoError::CheckViolation(c) if c == CHK_UOMS_SYSTEM_PROTECTED => {
                AppError::Conflict(SYSTEM_UOM_PROTECTED.into())
            }
            // Ràng buộc giữa các trường của phiếu mua hàng: dữ liệu gửi lên kết hợp sai.
            RepoError::CheckViolation(c) if c == CHK_ITEMS_UNTRACKED_NO_LOT_QC => {
                AppError::Validation(UNTRACKED_NO_LOT_QC.into())
            }
            RepoError::CheckViolation(c)
                if c == CHK_PURCHASE_ORDERS_VND_RATE || c == CHK_GOODS_RECEIPTS_VND_RATE =>
            {
                AppError::Validation(VND_RATE_MUST_BE_ONE.into())
            }
            RepoError::CheckViolation(c) if c == CHK_PURCHASE_ORDERS_EXPECTED_DELIVERY_DATE => {
                AppError::Validation(EXPECTED_DATE_BEFORE_ORDER.into())
            }
            RepoError::CheckViolation(c) if c == CHK_GOODS_RECEIPTS_INVOICE => {
                AppError::Validation(INVOICE_CHECK_FAILED.into())
            }
            RepoError::CheckViolation(c) if c == CHK_GOODS_RECEIPTS_SELLER => {
                AppError::Validation(SELLER_REQUIRED.into())
            }
            // Sửa phiếu xuất làm thiếu số lô sản xuất / bên nhận hàng trả.
            RepoError::CheckViolation(c) if c == CHK_STOCK_ISSUES_BATCH_REF => {
                AppError::Validation(BATCH_REF_REQUIRED.into())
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
            // Lớp chặn cuối của sổ kho (app đã kiểm trước; chỉ gặp khi chứng từ ghi đồng thời).
            RepoError::CheckViolation(c) if c == CHK_STOCK_BALANCES_QTY => {
                AppError::Conflict(STOCK_INSUFFICIENT.into())
            }
            RepoError::CheckViolation(c) if c == CHK_INVENTORY_MOVEMENTS_STOCK_TRACKED => {
                AppError::Validation(ITEM_NOT_STOCK_TRACKED.into())
            }
            RepoError::CheckViolation(c) => AppError::Internal(format!("vi phạm ràng buộc {c}")),
            RepoError::NumericOverflow => AppError::Validation(NUMERIC_OVERFLOW.into()),
            // DB chứa dữ liệu domain coi là sai → lỗi hệ thống, KHÔNG phải lỗi client
            RepoError::Mapping(d) => AppError::Internal(d.to_string()),
            RepoError::Unexpected(err) => AppError::Internal(err.to_string()),
        }
    }
}

// impl From<StorageError> for AppError {
//     fn from(e: StorageError) -> Self {
//         match e {
//             StorageError::Unavailable(err) => AppError::Internal(err.to_string()),
//             StorageError::Unauthorized => AppError::Internal(String::new()),
//             StorageError::NotFound { key } => AppError::Internal(key.to_string()),
//             StorageError::InvalidRequest(err) => AppError::Internal(err.to_string()),
//             StorageError::Internal(err) => AppError::Internal(err.to_string()),
//         }
//     }
// }
