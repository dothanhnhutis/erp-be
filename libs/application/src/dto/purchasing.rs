//! Nhà cung cấp (`/vendors`, `/vendors/{id}/items/{item_id}`) và phiếu mua hàng
//! (`/purchase-orders`, `/purchase-orders/{id}/lines/{line_id}`).
//!
//! - Mã NCC được service trim + viết hoa rồi kiểm tra định dạng; DTO chỉ chặn độ dài văn bản.
//! - PATCH: trường vắng mặt = giữ nguyên; văn bản `""` = xoá giá trị; ngày giao dự kiến `null` =
//!   xoá ngày. Trường không sửa được (trạng thái, hàng của dòng...) → `deny_unknown_fields` → 422.
//! - Số lượng / tiền: nhận chuỗi hoặc số JSON, trả về chuỗi (vd `"1250000.5"`) để không mất chính
//!   xác. Số có hơn 15 chữ số có nghĩa nên gửi dạng chuỗi.

use chrono::{DateTime, NaiveDate, Utc};
use domain::{
    entities::{
        item::{ItemRef, ItemType},
        purchase_order::{
            Currency, PoStatus, PurchaseOrderDetail, PurchaseOrderLineRecord, PurchaseOrderRecord,
            UserRef,
        },
        vendor::{VendorItemRecord, VendorRecord, VendorRef},
    },
    pagination::{PageRequest, SortKey, SortOrder},
    repositories::purchasing::{
        PurchaseOrderFilter, PurchaseOrderSort, VendorFilter, VendorItemFilter, VendorSort,
    },
};
use rust_decimal::Decimal;
use serde::{Deserialize, Deserializer, Serialize};
use uuid::Uuid;
use validator::Validate;

use crate::dto::{
    auth::serialize_dt_to_3millis,
    goods_receipt::PoReceiptResponse,
    pagination::{
        SortParam, normalize_search, page_request, serialize_opt_dt_to_3millis, sort_keys,
    },
};

/// Tối đa số dòng gửi kèm khi tạo phiếu.
pub const MAX_LINES_PER_REQUEST: usize = 500;

/// Trường PATCH xoá được bằng `null`: vắng mặt → `None`, `null` → `Some(None)`.
pub(crate) fn nullable<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

// ---------------------------------------------------------------- danh sách

/// `GET /vendors?page=&page_size=&q=&is_active=&item_id=&sort=`
#[derive(Debug, Deserialize, Validate)]
pub struct VendorListQuery {
    #[validate(range(min = 1, max = 10000, message = "Số trang phải từ 1 đến 10000"))]
    pub page: Option<u32>,
    #[validate(range(min = 1, max = 100, message = "Số dòng mỗi trang phải từ 1 đến 100"))]
    pub page_size: Option<u32>,
    /// Tìm trong mã, tên, tên gọi khác, MST, số điện thoại, email.
    #[validate(length(max = 100, message = "Từ khoá tìm kiếm tối đa 100 ký tự"))]
    pub q: Option<String>,
    pub is_active: Option<bool>,
    /// Chỉ nhà cung cấp có hàng này trong danh sách.
    pub item_id: Option<Uuid>,
    /// `cột[:asc|desc],...` (tối đa 3). Cột: `code` | `name` (mặc định asc), `created_at` |
    /// `updated_at` (mặc định desc). Vắng mặt → `code:asc`.
    pub sort: Option<SortParam<VendorSort>>,
}

impl VendorListQuery {
    pub fn into_filter(self) -> (VendorFilter, PageRequest) {
        (
            VendorFilter {
                q: normalize_search(self.q),
                is_active: self.is_active,
                item_id: self.item_id,
                sort: sort_keys(self.sort, SortKey::new(VendorSort::Code, SortOrder::Asc)),
            },
            page_request(self.page, self.page_size),
        )
    }
}

/// `GET /vendors/{id}/items?page=&page_size=&q=&is_active=` — sắp theo mã hàng.
#[derive(Debug, Deserialize, Validate)]
pub struct VendorItemListQuery {
    #[validate(range(min = 1, max = 10000, message = "Số trang phải từ 1 đến 10000"))]
    pub page: Option<u32>,
    #[validate(range(min = 1, max = 100, message = "Số dòng mỗi trang phải từ 1 đến 100"))]
    pub page_size: Option<u32>,
    /// Tìm trong mã, tên, tên gọi khác của hàng.
    #[validate(length(max = 100, message = "Từ khoá tìm kiếm tối đa 100 ký tự"))]
    pub q: Option<String>,
    /// Trạng thái của hàng hoá.
    pub is_active: Option<bool>,
}

impl VendorItemListQuery {
    pub fn into_filter(self) -> (VendorItemFilter, PageRequest) {
        (
            VendorItemFilter {
                q: normalize_search(self.q),
                is_active: self.is_active,
            },
            page_request(self.page, self.page_size),
        )
    }
}

/// `GET /purchase-orders?page=&page_size=&q=&vendor_id=&status=&item_id=&order_date_from=&order_date_to=&sort=`
#[derive(Debug, Deserialize, Validate)]
pub struct PurchaseOrderListQuery {
    #[validate(range(min = 1, max = 10000, message = "Số trang phải từ 1 đến 10000"))]
    pub page: Option<u32>,
    #[validate(range(min = 1, max = 100, message = "Số dòng mỗi trang phải từ 1 đến 100"))]
    pub page_size: Option<u32>,
    /// Tìm trong số phiếu, mã và tên nhà cung cấp.
    #[validate(length(max = 100, message = "Từ khoá tìm kiếm tối đa 100 ký tự"))]
    pub q: Option<String>,
    pub vendor_id: Option<Uuid>,
    pub status: Option<PoStatus>,
    /// Chỉ phiếu có dòng đặt hàng này.
    pub item_id: Option<Uuid>,
    /// `YYYY-MM-DD`, tính cả 2 đầu.
    pub order_date_from: Option<NaiveDate>,
    pub order_date_to: Option<NaiveDate>,
    /// Cột: `status` | `vendor_code` (mặc định asc), `po_number` | `order_date` |
    /// `expected_delivery_date` | `total_amount_vnd` | `created_at` | `updated_at` (mặc định
    /// desc). Vắng mặt → `order_date:desc,po_number:desc`.
    pub sort: Option<SortParam<PurchaseOrderSort>>,
}

impl PurchaseOrderListQuery {
    pub fn into_filter(self) -> (PurchaseOrderFilter, PageRequest) {
        let newest = SortKey::new(PurchaseOrderSort::OrderDate, SortOrder::Desc);
        let mut sort = sort_keys(self.sort, newest);
        // Mặc định: cùng ngày thì phiếu tạo sau (số lớn hơn) lên trước.
        if sort == [newest] {
            sort.push(SortKey::new(PurchaseOrderSort::PoNumber, SortOrder::Desc));
        }
        (
            PurchaseOrderFilter {
                q: normalize_search(self.q),
                vendor_id: self.vendor_id,
                status: self.status,
                item_id: self.item_id,
                order_date_from: self.order_date_from,
                order_date_to: self.order_date_to,
                sort,
            },
            page_request(self.page, self.page_size),
        )
    }
}

// ---------------------------------------------------------------- ghi: nhà cung cấp

/// `POST /vendors`.
#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct CreateVendorRequest {
    pub code: String,
    #[validate(length(max = 255, message = "Tên tối đa 255 ký tự"))]
    pub name: String,
    #[validate(length(max = 255, message = "Tên gọi khác tối đa 255 ký tự"))]
    pub alias: Option<String>,
    #[validate(length(max = 50, message = "Mã số thuế tối đa 50 ký tự"))]
    pub tax_code: Option<String>,
    #[validate(length(max = 255, message = "Địa chỉ tối đa 255 ký tự"))]
    pub address: Option<String>,
    #[validate(length(max = 50, message = "Số điện thoại tối đa 50 ký tự"))]
    pub phone: Option<String>,
    #[validate(length(max = 255, message = "Email tối đa 255 ký tự"))]
    pub email: Option<String>,
    #[validate(length(max = 2000, message = "Ghi chú tối đa 2000 ký tự"))]
    pub notes: Option<String>,
}

/// `PUT /vendors/{id}/items/{item_id}` — thay toàn bộ mã / tên của NCC; vắng mặt / `""` = không có.
#[derive(Debug, Default, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct PutVendorItemRequest {
    #[validate(length(max = 100, message = "Mã hàng của NCC tối đa 100 ký tự"))]
    pub vendor_item_code: Option<String>,
    #[validate(length(max = 255, message = "Tên hàng của NCC tối đa 255 ký tự"))]
    pub vendor_item_name: Option<String>,
}

/// `PATCH /vendors/{id}`. Trường vắng mặt = giữ nguyên; văn bản `""` = xoá giá trị.
#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct UpdateVendorRequest {
    pub code: Option<String>,
    #[validate(length(max = 255, message = "Tên tối đa 255 ký tự"))]
    pub name: Option<String>,
    #[validate(length(max = 255, message = "Tên gọi khác tối đa 255 ký tự"))]
    pub alias: Option<String>,
    #[validate(length(max = 50, message = "Mã số thuế tối đa 50 ký tự"))]
    pub tax_code: Option<String>,
    #[validate(length(max = 255, message = "Địa chỉ tối đa 255 ký tự"))]
    pub address: Option<String>,
    #[validate(length(max = 50, message = "Số điện thoại tối đa 50 ký tự"))]
    pub phone: Option<String>,
    #[validate(length(max = 255, message = "Email tối đa 255 ký tự"))]
    pub email: Option<String>,
    #[validate(length(max = 2000, message = "Ghi chú tối đa 2000 ký tự"))]
    pub notes: Option<String>,
    pub is_active: Option<bool>,
}

// ---------------------------------------------------------------- ghi: phiếu mua hàng

/// Một dòng đặt hàng. `uom_id`: đơn vị chính, đơn vị chuẩn cùng nhóm, hoặc đơn vị đã khai báo
/// quy đổi của hàng; hệ số về đơn vị chính do hệ thống lấy. `vat_rate_pct` vắng mặt → 0.
#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct PoLineRequest {
    pub item_id: Uuid,
    pub uom_id: Uuid,
    pub ordered_qty: Decimal,
    pub unit_price: Decimal,
    pub vat_rate_pct: Option<Decimal>,
    #[validate(length(max = 500, message = "Ghi chú dòng tối đa 500 ký tự"))]
    pub notes: Option<String>,
}

/// `POST /purchase-orders`. `order_date` vắng mặt → hôm nay (giờ Việt Nam); `currency` vắng
/// mặt → VND (tỉ giá 1); USD bắt buộc có `exchange_rate`. `lines` có thể rỗng (thêm sau).
#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct CreatePurchaseOrderRequest {
    pub vendor_id: Uuid,
    pub order_date: Option<NaiveDate>,
    pub expected_delivery_date: Option<NaiveDate>,
    pub currency: Option<Currency>,
    pub exchange_rate: Option<Decimal>,
    pub shipping_fee: Option<Decimal>,
    pub discount_amount: Option<Decimal>,
    #[validate(length(max = 2000, message = "Ghi chú tối đa 2000 ký tự"))]
    pub notes: Option<String>,
    /// Tối đa [`MAX_LINES_PER_REQUEST`] dòng (service kiểm tra).
    #[serde(default)]
    #[validate(nested)]
    pub lines: Vec<PoLineRequest>,
}

/// `PATCH /purchase-orders/{id}`. Phiếu nháp: sửa được mọi trường. Đã xác nhận / nhận một phần:
/// chỉ `expected_delivery_date` (`null` = xoá ngày) và `notes` (`""` = xoá).
#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct UpdatePurchaseOrderRequest {
    pub vendor_id: Option<Uuid>,
    pub order_date: Option<NaiveDate>,
    #[serde(default, deserialize_with = "nullable")]
    pub expected_delivery_date: Option<Option<NaiveDate>>,
    pub currency: Option<Currency>,
    pub exchange_rate: Option<Decimal>,
    pub shipping_fee: Option<Decimal>,
    pub discount_amount: Option<Decimal>,
    #[validate(length(max = 2000, message = "Ghi chú tối đa 2000 ký tự"))]
    pub notes: Option<String>,
}

/// `PATCH /purchase-orders/{id}/lines/{line_id}`. Không đổi được hàng của dòng (xoá rồi thêm lại);
/// đổi `uom_id` → hệ thống lấy lại hệ số.
#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct UpdatePoLineRequest {
    pub uom_id: Option<Uuid>,
    pub ordered_qty: Option<Decimal>,
    pub unit_price: Option<Decimal>,
    pub vat_rate_pct: Option<Decimal>,
    #[validate(length(max = 500, message = "Ghi chú dòng tối đa 500 ký tự"))]
    pub notes: Option<String>,
}

/// `POST /purchase-orders/{id}/cancel`.
#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct CancelPurchaseOrderRequest {
    #[validate(length(max = 500, message = "Lý do huỷ tối đa 500 ký tự"))]
    pub reason: String,
}

// ---------------------------------------------------------------- response: nhà cung cấp

#[derive(Debug, Serialize)]
pub struct VendorResponse {
    pub id: Uuid,
    pub code: String,
    pub name: String,
    pub alias: Option<String>,
    pub tax_code: Option<String>,
    pub address: Option<String>,
    pub phone: Option<String>,
    pub email: Option<String>,
    pub notes: Option<String>,
    pub is_active: bool,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub created_at: DateTime<Utc>,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub updated_at: DateTime<Utc>,
}

impl From<VendorRecord> for VendorResponse {
    fn from(r: VendorRecord) -> Self {
        Self {
            id: r.id,
            code: r.code,
            name: r.name,
            alias: r.alias,
            tax_code: r.tax_code,
            address: r.address,
            phone: r.phone,
            email: r.email,
            notes: r.notes,
            is_active: r.is_active,
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

/// Hàng kèm trong danh sách của NCC / dòng phiếu.
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct ItemRefResponse {
    pub id: Uuid,
    pub code: String,
    pub name: String,
    pub item_type: ItemType,
    /// Đơn vị của các số lượng `*_base`.
    pub base_uom_code: String,
    pub is_active: bool,
}

impl From<ItemRef> for ItemRefResponse {
    fn from(i: ItemRef) -> Self {
        Self {
            id: i.id,
            code: i.code,
            name: i.name,
            item_type: i.item_type,
            base_uom_code: i.base_uom_code,
            is_active: i.is_active,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct VendorItemResponse {
    pub vendor_id: Uuid,
    pub item: ItemRefResponse,
    /// Mã hàng theo cách gọi của NCC.
    pub vendor_item_code: Option<String>,
    /// Tên hàng theo cách gọi của NCC.
    pub vendor_item_name: Option<String>,
    /// Lúc thêm vào danh sách.
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub created_at: DateTime<Utc>,
}

impl From<VendorItemRecord> for VendorItemResponse {
    fn from(r: VendorItemRecord) -> Self {
        Self {
            vendor_id: r.vendor_id,
            item: r.item.into(),
            vendor_item_code: r.vendor_item_code,
            vendor_item_name: r.vendor_item_name,
            created_at: r.created_at,
        }
    }
}

// ---------------------------------------------------------------- response: phiếu mua hàng

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct VendorRefResponse {
    pub id: Uuid,
    pub code: String,
    pub name: String,
    pub is_active: bool,
}

impl From<VendorRef> for VendorRefResponse {
    fn from(v: VendorRef) -> Self {
        Self {
            id: v.id,
            code: v.code,
            name: v.name,
            is_active: v.is_active,
        }
    }
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct UserRefResponse {
    pub id: Uuid,
    pub username: Option<String>,
    pub email: String,
}

impl From<UserRef> for UserRefResponse {
    fn from(u: UserRef) -> Self {
        Self {
            id: u.id,
            username: u.username,
            email: u.email,
        }
    }
}

/// Phần đầu phiếu (danh sách, và phần trên của chi tiết).
#[derive(Debug, Serialize)]
pub struct PurchaseOrderResponse {
    pub id: Uuid,
    pub po_number: String,
    pub vendor: VendorRefResponse,
    pub status: PoStatus,
    pub order_date: NaiveDate,
    pub expected_delivery_date: Option<NaiveDate>,
    pub currency: Currency,
    pub exchange_rate: Decimal,
    pub subtotal: Decimal,
    pub shipping_fee: Decimal,
    pub tax_amount: Decimal,
    pub discount_amount: Decimal,
    pub total_amount: Decimal,
    pub total_amount_vnd: Decimal,
    pub notes: Option<String>,
    pub created_by: UserRefResponse,
    pub confirmed_by: Option<UserRefResponse>,
    #[serde(serialize_with = "serialize_opt_dt_to_3millis")]
    pub confirmed_at: Option<DateTime<Utc>>,
    pub cancelled_by: Option<UserRefResponse>,
    #[serde(serialize_with = "serialize_opt_dt_to_3millis")]
    pub cancelled_at: Option<DateTime<Utc>>,
    pub cancel_reason: Option<String>,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub created_at: DateTime<Utc>,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub updated_at: DateTime<Utc>,
}

impl From<PurchaseOrderRecord> for PurchaseOrderResponse {
    fn from(r: PurchaseOrderRecord) -> Self {
        Self {
            id: r.id,
            po_number: r.po_number,
            vendor: r.vendor.into(),
            status: r.status,
            order_date: r.order_date,
            expected_delivery_date: r.expected_delivery_date,
            currency: r.currency,
            exchange_rate: r.exchange_rate.normalize(),
            subtotal: r.subtotal.normalize(),
            shipping_fee: r.shipping_fee.normalize(),
            tax_amount: r.tax_amount.normalize(),
            discount_amount: r.discount_amount.normalize(),
            total_amount: r.total_amount.normalize(),
            total_amount_vnd: r.total_amount_vnd.normalize(),
            notes: r.notes,
            created_by: r.created_by.into(),
            confirmed_by: r.confirmed_by.map(Into::into),
            confirmed_at: r.confirmed_at,
            cancelled_by: r.cancelled_by.map(Into::into),
            cancelled_at: r.cancelled_at,
            cancel_reason: r.cancel_reason,
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct PurchaseOrderLineResponse {
    pub id: Uuid,
    pub line_no: i32,
    pub item: ItemRefResponse,
    /// Đơn vị đặt mua; mã / tên là bản chụp lúc ghi.
    pub uom_id: Uuid,
    pub uom_code: String,
    pub uom_name: String,
    /// 1 đơn vị đặt mua = `conversion_factor` đơn vị chính.
    pub conversion_factor: Decimal,
    pub ordered_qty: Decimal,
    pub ordered_qty_base: Decimal,
    pub unit_price: Decimal,
    pub unit_price_base: Decimal,
    pub vat_rate_pct: Decimal,
    pub line_amount: Decimal,
    pub line_vat_amount: Decimal,
    pub line_amount_with_vat: Decimal,
    /// Theo đơn vị chính.
    pub received_qty: Decimal,
    pub notes: Option<String>,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub created_at: DateTime<Utc>,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub updated_at: DateTime<Utc>,
}

impl From<PurchaseOrderLineRecord> for PurchaseOrderLineResponse {
    fn from(r: PurchaseOrderLineRecord) -> Self {
        Self {
            id: r.id,
            line_no: r.line_no,
            item: r.item.into(),
            uom_id: r.uom_id,
            uom_code: r.uom_code,
            uom_name: r.uom_name,
            conversion_factor: r.conversion_factor.normalize(),
            ordered_qty: r.ordered_qty.normalize(),
            ordered_qty_base: r.ordered_qty_base.normalize(),
            unit_price: r.unit_price.normalize(),
            unit_price_base: r.unit_price_base.normalize(),
            vat_rate_pct: r.vat_rate_pct.normalize(),
            line_amount: r.line_amount.normalize(),
            line_vat_amount: r.line_vat_amount.normalize(),
            line_amount_with_vat: r.line_amount_with_vat.normalize(),
            received_qty: r.received_qty.normalize(),
            notes: r.notes,
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

/// `GET /purchase-orders/{id}`: phần đầu phiếu + các dòng theo `line_no`.
#[derive(Debug, Serialize)]
pub struct PurchaseOrderDetailResponse {
    #[serde(flatten)]
    pub order: PurchaseOrderResponse,
    pub lines: Vec<PurchaseOrderLineResponse>,
    /// Phiếu nhập kho có dòng của PO (mọi trạng thái), theo thời điểm nhận.
    pub receipts: Vec<PoReceiptResponse>,
}

impl From<PurchaseOrderDetail> for PurchaseOrderDetailResponse {
    fn from(d: PurchaseOrderDetail) -> Self {
        Self {
            order: d.order.into(),
            lines: d.lines.into_iter().map(Into::into).collect(),
            receipts: d.receipts.into_iter().map(Into::into).collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn list_queries_parse_filters_and_default_sort() {
        let q: VendorListQuery = serde_json::from_value(json!({})).unwrap();
        assert!(q.validate().is_ok());
        let (f, page) = q.into_filter();
        assert_eq!(f.sort, [SortKey::new(VendorSort::Code, SortOrder::Asc)]);
        assert_eq!((page.page, page.page_size), (1, 20));

        let q: PurchaseOrderListQuery = serde_json::from_value(json!({})).unwrap();
        let (f, _) = q.into_filter();
        assert_eq!(
            f.sort,
            [
                SortKey::new(PurchaseOrderSort::OrderDate, SortOrder::Desc),
                SortKey::new(PurchaseOrderSort::PoNumber, SortOrder::Desc),
            ]
        );

        let q: PurchaseOrderListQuery = serde_json::from_value(json!({
            "status": "CONFIRMED", "order_date_from": "2026-11-01", "sort": "vendor_code",
            "q": "  po26 "
        }))
        .unwrap();
        let (f, _) = q.into_filter();
        assert_eq!(f.status, Some(PoStatus::Confirmed));
        assert_eq!(f.order_date_from, NaiveDate::from_ymd_opt(2026, 11, 1));
        assert_eq!(f.q.as_deref(), Some("po26"));
        assert_eq!(
            f.sort,
            [SortKey::new(PurchaseOrderSort::VendorCode, SortOrder::Asc)]
        );
    }

    #[test]
    fn create_order_accepts_strings_and_numbers_and_validates_lines() {
        let req: CreatePurchaseOrderRequest = serde_json::from_value(json!({
            "vendor_id": Uuid::now_v7(),
            "currency": "USD", "exchange_rate": "25400.5",
            "lines": [{
                "item_id": Uuid::now_v7(), "uom_id": Uuid::now_v7(),
                "ordered_qty": 2.5, "unit_price": "1250000"
            }]
        }))
        .unwrap();
        assert!(req.validate().is_ok());
        assert_eq!(req.currency, Some(Currency::Usd));
        assert_eq!(req.lines[0].ordered_qty.to_string(), "2.5");
        assert_eq!(req.lines[0].vat_rate_pct, None);

        // Không có dòng nào là hợp lệ (thêm sau).
        let req: CreatePurchaseOrderRequest =
            serde_json::from_value(json!({"vendor_id": Uuid::now_v7()})).unwrap();
        assert!(req.lines.is_empty());

        // Ghi chú dòng quá dài → lỗi ở dòng lồng bên trong.
        let req: CreatePurchaseOrderRequest = serde_json::from_value(json!({
            "vendor_id": Uuid::now_v7(),
            "lines": [{
                "item_id": Uuid::now_v7(), "uom_id": Uuid::now_v7(),
                "ordered_qty": 1, "unit_price": 1, "notes": "x".repeat(501)
            }]
        }))
        .unwrap();
        assert!(req.validate().is_err());
    }

    #[test]
    fn patches_reject_fields_that_cannot_change() {
        for body in [
            json!({"status": "CONFIRMED"}),
            json!({"po_number": "PO1"}),
            json!({"subtotal": 1}),
        ] {
            assert!(
                serde_json::from_value::<UpdatePurchaseOrderRequest>(body.clone()).is_err(),
                "{body}"
            );
        }
        for body in [
            json!({"item_id": Uuid::now_v7()}),
            json!({"conversion_factor": 2}),
        ] {
            assert!(
                serde_json::from_value::<UpdatePoLineRequest>(body.clone()).is_err(),
                "{body}"
            );
        }
        assert!(
            serde_json::from_value::<UpdateVendorRequest>(json!({"id": Uuid::now_v7()})).is_err()
        );
    }

    #[test]
    fn expected_delivery_date_null_clears_and_absent_keeps() {
        let keep: UpdatePurchaseOrderRequest =
            serde_json::from_value(json!({"notes": "x"})).unwrap();
        assert_eq!(keep.expected_delivery_date, None);
        let clear: UpdatePurchaseOrderRequest =
            serde_json::from_value(json!({"expected_delivery_date": null})).unwrap();
        assert_eq!(clear.expected_delivery_date, Some(None));
        let set: UpdatePurchaseOrderRequest =
            serde_json::from_value(json!({"expected_delivery_date": "2026-12-05"})).unwrap();
        assert_eq!(
            set.expected_delivery_date,
            Some(NaiveDate::from_ymd_opt(2026, 12, 5))
        );
    }
}
