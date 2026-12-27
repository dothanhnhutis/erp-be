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

    #[error("Trạng thái đơn bán hàng không hợp lệ: {0}")]
    InvalidSoStatus(String),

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

    #[error("Kỳ kho không hợp lệ (định dạng YYYY-MM): {0}")]
    InvalidPeriodMonth(String),

    #[error("Trạng thái kỳ kho không hợp lệ: {0}")]
    InvalidPeriodStatus(String),

    #[error("Thao tác kỳ kho không hợp lệ: {0}")]
    InvalidPeriodAction(String),

    #[error("Thao tác chứng từ không hợp lệ: {0}")]
    InvalidDocumentAction(String),

    #[error("Chế độ vận hành không hợp lệ: {0}")]
    InvalidOperationMode(String),

    #[error("Cách đối chiếu hàng nhập không hợp lệ: {0}")]
    InvalidReceiptCheck(String),

    #[error("Loại sản xuất không hợp lệ: {0}")]
    InvalidProductionType(String),

    #[error("Trạng thái công thức không hợp lệ: {0}")]
    InvalidBomStatus(String),

    #[error("Trạng thái lệnh sản xuất không hợp lệ: {0}")]
    InvalidProductionOrderStatus(String),

    #[error("Trạng thái giữ hàng không hợp lệ: {0}")]
    InvalidReservationStatus(String),

    #[error("Trạng thái hoá đơn NCC không hợp lệ: {0}")]
    InvalidInvoiceStatus(String),

    #[error("Kết quả đối chiếu hoá đơn không hợp lệ: {0}")]
    InvalidMatchStatus(String),

    #[error("Loại dòng hoá đơn không hợp lệ: {0}")]
    InvalidInvoiceLineType(String),

    #[error("Loại hoá đơn bán không hợp lệ: {0}")]
    InvalidCustomerInvoiceKind(String),

    #[error("Trạng thái hoá đơn bán không hợp lệ: {0}")]
    InvalidCustomerInvoiceStatus(String),

    #[error("Trạng thái xác nhận giao hàng không hợp lệ: {0}")]
    InvalidDeliveryStatus(String),

    #[error("Trạng thái kế hoạch sản xuất không hợp lệ: {0}")]
    InvalidPlanStatus(String),

    #[error("Cách đáp ứng nhu cầu không hợp lệ: {0}")]
    InvalidPlanAction(String),

    #[error("Nguồn cấn trừ công nợ không hợp lệ: {0}")]
    InvalidSettlementSource(String),

    #[error("Trạng thái phiếu chi không hợp lệ: {0}")]
    InvalidPaymentStatus(String),

    #[error("Hình thức chi không hợp lệ: {0}")]
    InvalidPaymentMethod(String),

    #[error("Cách / kết quả đánh giá lại lô không hợp lệ: {0}")]
    InvalidReevaluation(String),

    #[error("Mã của hồ sơ chất lượng không hợp lệ: {0}")]
    InvalidQualityCode(String),

    #[error("Hành động trong nhật ký không hợp lệ: {0}")]
    InvalidAuditAction(String),

    #[error("Kết luận hàng trả không hợp lệ: {0}")]
    InvalidReturnDecision(String),

    #[error("Password token không hợp lệ: {0}")]
    InvalidPasswordTokenType(String),

    #[error("Password token đã được sử dụng: {0}")]
    RevokedPasswordToken(String),

    #[error("{0}")]
    Conflict(String),
}
