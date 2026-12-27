pub trait Permission {
    const CODE: &'static str;
}

#[derive(Debug, Clone, Copy)]
pub struct PermissionDef {
    pub code: &'static str,
    pub description: &'static str,
}

macro_rules! define_permissions {
    ($( $ty:ident => $code:ident : $desc:literal; )*) => {
        pub mod codes {
            $( pub const $code: &str = stringify!($code); )*
        }

        $(
            #[doc = concat!("Permission `", stringify!($code), "`: ", $desc)]
            #[derive(Debug)]
            pub struct $ty;

            impl Permission for $ty {
                const CODE: &'static str = codes::$code;
            }
        )*

        pub const ALL: &[PermissionDef] = &[
            $( PermissionDef { code: codes::$code, description: $desc }, )*
        ];
    };
}

define_permissions! {
    UserView          => USER_VIEW           : "Xem danh sách và chi tiết người dùng";
    UserCreate        => USER_CREATE         : "Tạo người dùng";
    UserUpdate        => USER_UPDATE         : "Cập nhật thông tin người dùng";
    UserRoleAssign    => USER_ROLE_ASSIGN    : "Gán / bỏ vai trò của người dùng (chỉ các vai trò được phép gán)";
    UserDeactivate    => USER_DEACTIVATE     : "Vô hiệu hoá / kích hoạt người dùng";
    UserSessionRevoke => USER_SESSION_REVOKE : "Xem và thu hồi phiên đăng nhập của người dùng khác";
    UserDelete        => USER_DELETE         : "Xoá người dùng";

    RoleView          => ROLE_VIEW           : "Xem vai trò";
    RoleCreate        => ROLE_CREATE         : "Tạo vai trò";
    RoleUpdate        => ROLE_UPDATE         : "Cập nhật vai trò và quyền của vai trò";
    RoleDelete        => ROLE_DELETE         : "Xoá vai trò";

    WarehouseView     => WAREHOUSE_VIEW      : "Xem kho, khu vực, vị trí";
    WarehouseCreate   => WAREHOUSE_CREATE    : "Tạo kho, khu vực, vị trí";
    WarehouseUpdate   => WAREHOUSE_UPDATE    : "Cập nhật, bật/tắt kho, khu vực, vị trí";
    WarehouseDelete   => WAREHOUSE_DELETE    : "Xoá kho, khu vực, vị trí chưa được sử dụng";

    ItemView          => ITEM_VIEW           : "Xem hàng hoá, đơn vị tính, quy đổi; xem ảnh, tải tài liệu (MSDS, TDS...)";
    ItemCreate        => ITEM_CREATE         : "Tạo hàng hoá, đơn vị tính";
    ItemUpdate        => ITEM_UPDATE         : "Cập nhật, bật/tắt hàng hoá, đơn vị tính; khai báo quy đổi; upload, sửa, xoá ảnh và tài liệu";
    ItemDelete        => ITEM_DELETE         : "Xoá hàng hoá, đơn vị tính chưa được sử dụng";

    VendorView        => VENDOR_VIEW         : "Xem nhà cung cấp và danh sách hàng của nhà cung cấp";
    VendorCreate      => VENDOR_CREATE       : "Tạo nhà cung cấp";
    VendorUpdate      => VENDOR_UPDATE       : "Cập nhật, bật/tắt nhà cung cấp; sửa danh sách hàng của nhà cung cấp";
    VendorDelete      => VENDOR_DELETE       : "Xoá nhà cung cấp chưa có phiếu mua hàng";

    PurchaseOrderView    => PURCHASE_ORDER_VIEW    : "Xem phiếu mua hàng";
    PurchaseOrderCreate  => PURCHASE_ORDER_CREATE  : "Tạo phiếu mua hàng";
    PurchaseOrderUpdate  => PURCHASE_ORDER_UPDATE  : "Sửa phiếu mua hàng nháp và các dòng; sửa ngày giao, ghi chú phiếu đã xác nhận";
    PurchaseOrderDelete  => PURCHASE_ORDER_DELETE  : "Xoá phiếu mua hàng nháp";
    PurchaseOrderConfirm => PURCHASE_ORDER_CONFIRM : "Xác nhận (duyệt) và huỷ phiếu mua hàng";

    StockView         => STOCK_VIEW          : "Xem tồn kho, sổ kho, thẻ kho, báo cáo nhập – xuất – tồn; xem lô, lô NCC, tải COA";
    LotUpdate         => LOT_UPDATE          : "Tạo, sửa, xoá lô NCC; upload COA; gắn lô NCC cho lô; chia lại thùng của lô (trước lần in nhãn đầu)";
    LotQc             => LOT_QC              : "Duyệt / loại / tạm giữ lô (QC); nhận thông báo lô chờ kiểm nghiệm";
    LotExpiredUse     => LOT_EXPIRED_USE     : "Cho phép dùng lô hết hạn / chờ đánh giá lại để xuất sản xuất (chế độ Cơ bản, phải ghi lý do)";

    StockOpeningView   => STOCK_OPENING_VIEW   : "Xem phiếu tồn đầu kỳ";
    StockOpeningCreate => STOCK_OPENING_CREATE : "Tạo phiếu tồn đầu kỳ";
    StockOpeningUpdate => STOCK_OPENING_UPDATE : "Sửa phiếu tồn đầu kỳ nháp và các dòng";
    StockOpeningDelete => STOCK_OPENING_DELETE : "Xoá phiếu tồn đầu kỳ nháp";
    StockOpeningPost   => STOCK_OPENING_POST   : "Ghi sổ và huỷ phiếu tồn đầu kỳ (tạo lô, ghi tồn và giá vốn)";

    GoodsReceiptView   => GOODS_RECEIPT_VIEW   : "Xem phiếu nhập kho; tải file hoá đơn";
    GoodsReceiptCreate => GOODS_RECEIPT_CREATE : "Tạo phiếu nhập kho (theo phiếu mua hàng hoặc mua trực tiếp)";
    GoodsReceiptUpdate => GOODS_RECEIPT_UPDATE : "Sửa phiếu nhập kho nháp và các dòng; khai báo lô NCC kèm dòng; sửa số hoá đơn, upload file hoá đơn";
    GoodsReceiptDelete => GOODS_RECEIPT_DELETE : "Xoá phiếu nhập kho nháp";
    GoodsReceiptPost   => GOODS_RECEIPT_POST   : "Ghi sổ và huỷ phiếu nhập kho (tạo lô, ghi tồn và giá vốn, cập nhật số đã nhận của phiếu mua hàng)";

    StockTransferView   => STOCK_TRANSFER_VIEW   : "Xem phiếu chuyển kho";
    StockTransferCreate => STOCK_TRANSFER_CREATE : "Tạo phiếu chuyển kho; nhận thông báo lô đã duyệt / không đạt cần chuyển vị trí";
    StockTransferUpdate => STOCK_TRANSFER_UPDATE : "Sửa phiếu chuyển kho nháp và các dòng";
    StockTransferDelete => STOCK_TRANSFER_DELETE : "Xoá phiếu chuyển kho nháp";
    StockTransferPost   => STOCK_TRANSFER_POST   : "Ghi sổ và huỷ phiếu chuyển kho (đổi vị trí của lô)";

    StockIssueView   => STOCK_ISSUE_VIEW   : "Xem phiếu xuất kho";
    StockIssueCreate => STOCK_ISSUE_CREATE : "Tạo phiếu xuất kho (sản xuất, mẫu QC, bán, trả NCC, huỷ hàng)";
    StockIssueUpdate => STOCK_ISSUE_UPDATE : "Sửa phiếu xuất kho nháp và các dòng";
    StockIssueDelete => STOCK_ISSUE_DELETE : "Xoá phiếu xuất kho nháp";
    StockIssuePost   => STOCK_ISSUE_POST   : "Ghi sổ và huỷ phiếu xuất kho (trừ tồn)";
    StockIssueWeigh  => STOCK_ISSUE_WEIGH  : "Nhập số cân thực tế và xác nhận cân dòng phiếu xuất sản xuất (người xác nhận khác người cân)";

    StockAdjustmentView   => STOCK_ADJUSTMENT_VIEW   : "Xem phiếu điều chỉnh tồn";
    StockAdjustmentCreate => STOCK_ADJUSTMENT_CREATE : "Tạo phiếu điều chỉnh tồn (hỏng, mất, tìm thấy, hết hạn)";
    StockAdjustmentUpdate => STOCK_ADJUSTMENT_UPDATE : "Sửa phiếu điều chỉnh tồn nháp và các dòng";
    StockAdjustmentDelete => STOCK_ADJUSTMENT_DELETE : "Xoá phiếu điều chỉnh tồn nháp";
    StockAdjustmentPost   => STOCK_ADJUSTMENT_POST   : "Ghi sổ và huỷ phiếu điều chỉnh tồn";

    StockCountView   => STOCK_COUNT_VIEW   : "Xem phiếu kiểm kê (không thấy tồn sổ nếu không có quyền ghi sổ kiểm kê)";
    StockCountCreate => STOCK_COUNT_CREATE : "Tạo phiếu kiểm kê";
    StockCountUpdate => STOCK_COUNT_UPDATE : "Sửa phiếu kiểm kê nháp; bắt đầu đếm (khoá vị trí); nhập số đếm, thêm lô tìm thấy";
    StockCountDelete => STOCK_COUNT_DELETE : "Xoá phiếu kiểm kê nháp";
    StockCountPost   => STOCK_COUNT_POST   : "Xem tồn sổ + chênh lệch; ghi sổ, huỷ phiếu kiểm kê; nhận thông báo phiếu đã đếm xong";

    InventoryPeriodClose => INVENTORY_PERIOD_CLOSE : "Khoá sổ kho theo tháng, mở lại kỳ khoá gần nhất; nhận thông báo kỳ được mở lại";

    StockAlertReceive => STOCK_ALERT_RECEIVE : "Nhận thông báo cảnh báo kho hằng ngày (lô sắp / đã hết hạn, đến ngày kiểm lại, hàng dưới tồn tối thiểu)";

    BomView    => BOM_VIEW    : "Xem công thức (BOM)";
    BomCreate  => BOM_CREATE  : "Tạo công thức nháp, tạo version mới từ công thức có sẵn";
    BomUpdate  => BOM_UPDATE  : "Sửa công thức nháp (pha, dòng), gửi duyệt";
    BomDelete  => BOM_DELETE  : "Xoá công thức nháp";
    BomApprove => BOM_APPROVE : "Duyệt / trả lại / ngưng công thức (người duyệt khác người lập và người gửi duyệt); nhận thông báo công thức chờ duyệt";

    ProductionOrderView     => PRODUCTION_ORDER_VIEW     : "Xem lệnh sản xuất";
    ProductionOrderCreate   => PRODUCTION_ORDER_CREATE   : "Tạo lệnh sản xuất nháp";
    ProductionOrderUpdate   => PRODUCTION_ORDER_UPDATE   : "Sửa lệnh sản xuất nháp; trả vật tư thừa về kho";
    ProductionOrderDelete   => PRODUCTION_ORDER_DELETE   : "Xoá lệnh sản xuất nháp";
    ProductionOrderRelease  => PRODUCTION_ORDER_RELEASE  : "Phát lệnh, giữ / nhả hàng cho lệnh, huỷ lệnh";
    ProductionOrderComplete => PRODUCTION_ORDER_COMPLETE : "Nhập thành phẩm / bán thành phẩm và hoàn thành lệnh (kèm đối chiếu bao bì)";

    VendorInvoiceView    => VENDOR_INVOICE_VIEW    : "Xem hoá đơn NCC, bảng đối chiếu PO – phiếu nhập – hoá đơn, hàng đã nhận chưa có hoá đơn";
    VendorInvoiceCreate  => VENDOR_INVOICE_CREATE  : "Tạo hoá đơn NCC nháp";
    VendorInvoiceUpdate  => VENDOR_INVOICE_UPDATE  : "Sửa hoá đơn NCC nháp và các dòng; gắn / gỡ file hoá đơn";
    VendorInvoiceDelete  => VENDOR_INVOICE_DELETE  : "Xoá hoá đơn NCC nháp";
    VendorInvoicePost    => VENDOR_INVOICE_POST    : "Gửi ghi sổ hoá đơn NCC (điều chỉnh giá vốn lô) và huỷ hoá đơn đã ghi sổ";
    VendorInvoiceApprove => VENDOR_INVOICE_APPROVE : "Duyệt / trả lại hoá đơn NCC lệch giá / lượng (người duyệt khác người lập); nhận thông báo hoá đơn chờ duyệt";

    VendorPaymentView    => VENDOR_PAYMENT_VIEW    : "Xem phiếu chi trả nhà cung cấp, công nợ phải trả và tuổi nợ";
    VendorPaymentCreate  => VENDOR_PAYMENT_CREATE  : "Lập phiếu chi trả nhà cung cấp nháp";
    VendorPaymentUpdate  => VENDOR_PAYMENT_UPDATE  : "Sửa phiếu chi nháp, gửi duyệt; phân bổ khoản trả trước vào hoá đơn";
    VendorPaymentDelete  => VENDOR_PAYMENT_DELETE  : "Xoá phiếu chi nháp";
    VendorPaymentApprove => VENDOR_PAYMENT_APPROVE : "Duyệt / trả lại / huỷ phiếu chi (người duyệt khác người lập và người gửi duyệt); nhận thông báo phiếu chi chờ duyệt";

    CustomerView      => CUSTOMER_VIEW       : "Xem khách hàng và địa chỉ giao hàng";
    CustomerCreate    => CUSTOMER_CREATE     : "Tạo khách hàng";
    CustomerUpdate    => CUSTOMER_UPDATE     : "Cập nhật, bật/tắt khách hàng; sửa địa chỉ giao hàng";
    CustomerDelete    => CUSTOMER_DELETE     : "Xoá khách hàng chưa có chứng từ";

    SalesOrderView    => SALES_ORDER_VIEW    : "Xem đơn bán hàng";
    SalesOrderCreate  => SALES_ORDER_CREATE  : "Tạo đơn bán hàng nháp";
    SalesOrderUpdate  => SALES_ORDER_UPDATE  : "Sửa đơn bán nháp và các dòng; sửa ngày giao, ghi chú đơn đã xác nhận";
    SalesOrderDelete  => SALES_ORDER_DELETE  : "Xoá đơn bán nháp";
    SalesOrderConfirm => SALES_ORDER_CONFIRM : "Xác nhận, huỷ, đóng, mở lại đơn bán";

    CustomerReturnView   => CUSTOMER_RETURN_VIEW   : "Xem phiếu khách trả hàng";
    CustomerReturnCreate => CUSTOMER_RETURN_CREATE : "Tạo phiếu khách trả hàng";
    CustomerReturnUpdate => CUSTOMER_RETURN_UPDATE : "Sửa phiếu khách trả hàng nháp và các dòng";
    CustomerReturnDelete => CUSTOMER_RETURN_DELETE : "Xoá phiếu khách trả hàng nháp";
    CustomerReturnPost   => CUSTOMER_RETURN_POST   : "Ghi sổ và huỷ phiếu khách trả hàng (hàng vào vị trí hàng trả, chờ QC)";

    CustomerInvoiceView   => CUSTOMER_INVOICE_VIEW   : "Xem hoá đơn bán, hoá đơn điều chỉnh giảm, số dư nợ đầu kỳ và hàng đã giao chưa lập hoá đơn";
    CustomerInvoiceCreate => CUSTOMER_INVOICE_CREATE : "Tạo hoá đơn bán, hoá đơn điều chỉnh giảm, số dư nợ đầu kỳ nháp";
    CustomerInvoiceUpdate => CUSTOMER_INVOICE_UPDATE : "Sửa hoá đơn bán, hoá đơn điều chỉnh giảm, số dư nợ đầu kỳ nháp và các dòng";
    CustomerInvoiceDelete => CUSTOMER_INVOICE_DELETE : "Xoá hoá đơn bán, hoá đơn điều chỉnh giảm, số dư nợ đầu kỳ nháp";
    CustomerInvoicePost   => CUSTOMER_INVOICE_POST   : "Ghi sổ và huỷ hoá đơn bán, hoá đơn điều chỉnh giảm, số dư nợ đầu kỳ; phân bổ phần điều chỉnh giảm còn dư";

    CustomerReceiptView    => CUSTOMER_RECEIPT_VIEW    : "Xem phiếu thu tiền khách hàng, công nợ phải thu, tuổi nợ và biên bản đối chiếu công nợ";
    CustomerReceiptCreate  => CUSTOMER_RECEIPT_CREATE  : "Lập phiếu thu tiền khách hàng nháp";
    CustomerReceiptUpdate  => CUSTOMER_RECEIPT_UPDATE  : "Sửa phiếu thu nháp, gửi duyệt; phân bổ khoản khách trả trước vào hoá đơn";
    CustomerReceiptDelete  => CUSTOMER_RECEIPT_DELETE  : "Xoá phiếu thu nháp";
    CustomerReceiptApprove => CUSTOMER_RECEIPT_APPROVE : "Duyệt / trả lại / huỷ phiếu thu (người duyệt khác người lập và người gửi duyệt); nhận thông báo phiếu thu chờ duyệt";

    AuditLogView      => AUDIT_LOG_VIEW      : "Xem nhật ký thay đổi dữ liệu của toàn hệ thống";

    OperationModeChange => OPERATION_MODE_CHANGE : "Đổi chế độ vận hành Cơ bản / GMP; xem các lô còn thiếu trước khi lên GMP";

    LabelPrint        => LABEL_PRINT         : "In nhãn thùng, nhãn trạng thái QC của lô, nhãn vị trí (in lại phải ghi lý do)";
}

#[derive(Debug, Clone, Copy)]
pub struct SystemRoleDef {
    pub code: &'static str,
    pub default_name: &'static str,
    pub description: &'static str,
    pub grant_all_permissions: bool,
}

pub const SUPER_ADMIN: SystemRoleDef = SystemRoleDef {
    code: "SUPER_ADMIN",
    default_name: "Super Admin",
    description: "Quản trị toàn hệ thống, luôn có mọi quyền",
    grant_all_permissions: true,
};

pub const SYSTEM_ROLES: &[SystemRoleDef] = &[SUPER_ADMIN];

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn permission_codes_are_unique_and_well_formed() {
        let mut seen = HashSet::new();
        for p in ALL {
            assert!(seen.insert(p.code), "trùng permission code: {}", p.code);
            assert!(
                p.code.len() <= 100 && p.code.chars().all(|c| c.is_ascii_uppercase() || c == '_'),
                "permission code sai quy ước: {}",
                p.code
            );
        }
    }

    #[test]
    fn marker_types_match_codes() {
        assert_eq!(UserCreate::CODE, codes::USER_CREATE);
        assert_eq!(UserCreate::CODE, "USER_CREATE");
        assert_eq!(RoleDelete::CODE, "ROLE_DELETE");
    }

    #[test]
    fn system_role_codes_are_unique_and_fit_column() {
        let mut seen = HashSet::new();
        for r in SYSTEM_ROLES {
            assert!(seen.insert(r.code), "trùng role code: {}", r.code);
            assert!(r.code.len() <= 50, "role code quá dài: {}", r.code);
        }
    }
}
