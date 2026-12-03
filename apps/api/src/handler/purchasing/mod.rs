//! Mua hàng: nhà cung cấp (`/vendors`, kèm danh sách hàng được cung cấp) và phiếu mua hàng
//! (`/purchase-orders`, kèm dòng, xác nhận, huỷ). Luật theo dữ liệu (trạng thái phiếu, hàng phải
//! nằm trong danh sách của NCC, chặn xoá khi đã dùng) nằm trong các service `services::purchasing`.

pub mod purchase_order;
pub mod vendor;
pub mod vendor_invoice;
