//! Nhà cung cấp (`vendors`) và danh sách hàng mỗi nhà cung cấp được phép cung cấp
//! (`vendor_items`, danh sách NCC được duyệt): dòng phiếu mua hàng chỉ được chọn hàng trong danh
//! sách của NCC trên phiếu.

use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::entities::item::ItemRef;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VendorRecord {
    pub id: Uuid,
    pub code: String,
    pub name: String,
    pub alias: Option<String>,
    /// Mã số thuế; không ràng buộc định dạng (NCC nước ngoài).
    pub tax_code: Option<String>,
    pub address: Option<String>,
    pub phone: Option<String>,
    /// Chữ thường.
    pub email: Option<String>,
    pub notes: Option<String>,
    pub is_active: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Nhà cung cấp kèm theo trong phiếu mua hàng.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VendorRef {
    pub id: Uuid,
    pub code: String,
    pub name: String,
    pub is_active: bool,
}

/// Một hàng trong danh sách của nhà cung cấp.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VendorItemRecord {
    pub vendor_id: Uuid,
    pub item: ItemRef,
    /// Mã hàng theo cách gọi của NCC (không trùng trong cùng NCC).
    pub vendor_item_code: Option<String>,
    /// Tên hàng theo cách gọi của NCC.
    pub vendor_item_name: Option<String>,
    /// Lúc thêm vào danh sách.
    pub created_at: DateTime<Utc>,
}
