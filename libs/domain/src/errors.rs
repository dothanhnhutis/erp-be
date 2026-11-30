#[derive(Debug, thiserror::Error)]
pub enum DomainError {
    #[error("Trạng thái user không hợp lệ: {0}")]
    InvalidUserStatus(String),

    #[error("Loại thiết bị không hợp lệ: {0}")]
    InvalidDeviceType(String),

    #[error("Email không hợp lệ: {0}")]
    InvalidEmail(String),

    #[error("Trạng thái role không hợp lệ: {0}")]
    InvalidRoleStatus(String),

    #[error("Loại khu vực không hợp lệ: {0}")]
    InvalidZoneType(String),

    #[error("Loại vị trí không hợp lệ: {0}")]
    InvalidBinType(String),

    #[error("Nhóm đơn vị tính không hợp lệ: {0}")]
    InvalidUomDimension(String),

    #[error("Loại hàng hoá không hợp lệ: {0}")]
    InvalidItemType(String),

    #[error("Trạng thái phiếu mua hàng không hợp lệ: {0}")]
    InvalidPoStatus(String),

    #[error("Loại tiền tệ không hợp lệ: {0}")]
    InvalidCurrency(String),

    #[error("Loại tài liệu không hợp lệ: {0}")]
    InvalidDocType(String),

    #[error("Độ chính xác ngày không hợp lệ: {0}")]
    InvalidDatePrecision(String),

    #[error("Ngày không hợp lệ (YYYY-MM-DD hoặc YYYY-MM): {0}")]
    InvalidPartialDate(String),

    #[error("Trạng thái lô không hợp lệ: {0}")]
    InvalidLotStatus(String),

    #[error("Loại bút toán sổ kho không hợp lệ: {0}")]
    InvalidMovementType(String),

    #[error("Loại chứng từ kho không hợp lệ: {0}")]
    InvalidStockDocKind(String),

    #[error("Trạng thái chứng từ kho không hợp lệ: {0}")]
    InvalidStockDocStatus(String),

    #[error("Nguồn phiếu nhập kho không hợp lệ: {0}")]
    InvalidGrSourceType(String),

    #[error("Loại thông báo không hợp lệ: {0}")]
    InvalidNotificationType(String),

    #[error("Mức độ thông báo không hợp lệ: {0}")]
    InvalidNotificationSeverity(String),

    #[error("Loại chứng từ của thông báo không hợp lệ: {0}")]
    InvalidNotificationEntity(String),

    #[error("Trạng thái thùng không hợp lệ: {0}")]
    InvalidPackageStatus(String),

    #[error("Loại phiếu xuất kho không hợp lệ: {0}")]
    InvalidIssueType(String),

    #[error("Lý do điều chỉnh tồn không hợp lệ: {0}")]
    InvalidAdjustmentReason(String),

    #[error("Trạng thái phiếu kiểm kê không hợp lệ: {0}")]
    InvalidCountStatus(String),

    #[error("Password token không hợp lệ: {0}")]
    InvalidPasswordTokenType(String),

    #[error("Password token đã được sử dụng: {0}")]
    RevokedPasswordToken(String),

    #[error("{0}")]
    Conflict(String),
}
