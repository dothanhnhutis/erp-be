//! Mua hàng: nhà cung cấp (kèm danh sách hàng được cung cấp) → phiếu mua hàng.
//!
//! - Mã NCC: trim + viết hoa, tối đa 50 ký tự. Xoá thật chỉ khi chưa có phiếu; đã có thì tắt.
//! - Dòng phiếu chỉ được chọn hàng trong danh sách của NCC trên phiếu (danh sách NCC được duyệt).
//! - Phiếu nháp sửa / xoá được; xác nhận (`PURCHASE_ORDER_CONFIRM`) rồi thì chỉ sửa ngày giao,
//!   ghi chú, hoặc huỷ.

pub mod purchase_order;
pub mod vendor;
pub mod vendor_invoice;

/// Khớp `vendors.code VARCHAR(50)` / `vendors.name VARCHAR(255)`.
pub const VENDOR_CODE_MAX_CHARS: usize = 50;
pub const VENDOR_NAME_MAX_CHARS: usize = 255;
