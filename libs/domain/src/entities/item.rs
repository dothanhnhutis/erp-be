//! Hàng hoá (`items`) và đơn vị tính (`uoms`).
//!
//! - Mỗi nhóm đơn vị (trừ PACK) có tỉ lệ so với đơn vị mốc (g, mL, mm, cái): đơn vị cùng nhóm
//!   với đơn vị chính của hàng hoá tự quy đổi theo tỉ lệ này.
//! - PACK (thùng, hộp, chai...) và đơn vị khác nhóm cần khai báo hệ số riêng từng hàng hoá
//!   (`item_uom_conversions`).

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    entities::{
        item_file::{ItemImageRecord, ItemImageRef},
        warehouse::ZoneType,
    },
    errors::DomainError,
};

/// Nhóm đơn vị tính (khớp CHECK `chk_uoms_dimension`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum UomDimension {
    /// Khối lượng, mốc g.
    Mass,
    /// Thể tích, mốc mL.
    Volume,
    /// Chiều dài, mốc mm.
    Length,
    /// Đếm, mốc cái.
    Count,
    /// Bao bì (thùng, hộp, chai...): không có tỉ lệ chung.
    Pack,
}

impl UomDimension {
    pub fn as_str(self) -> &'static str {
        match self {
            UomDimension::Mass => "MASS",
            UomDimension::Volume => "VOLUME",
            UomDimension::Length => "LENGTH",
            UomDimension::Count => "COUNT",
            UomDimension::Pack => "PACK",
        }
    }

    /// Có tỉ lệ so với đơn vị mốc (mọi nhóm trừ PACK).
    pub fn has_ratio(self) -> bool {
        self != UomDimension::Pack
    }
}

impl std::str::FromStr for UomDimension {
    type Err = DomainError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "MASS" => Ok(UomDimension::Mass),
            "VOLUME" => Ok(UomDimension::Volume),
            "LENGTH" => Ok(UomDimension::Length),
            "COUNT" => Ok(UomDimension::Count),
            "PACK" => Ok(UomDimension::Pack),
            other => Err(DomainError::InvalidUomDimension(other.to_owned())),
        }
    }
}

/// Loại hàng hoá (khớp CHECK `chk_items_item_type`). Quyết định khu vực lưu và yêu cầu QC.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ItemType {
    /// Nguyên liệu.
    RawMaterial,
    /// Bao bì.
    Packaging,
    /// Thành phẩm.
    FinishedGood,
    /// Bán thành phẩm.
    SemiFinished,
    /// Dung môi.
    Solvent,
}

impl ItemType {
    pub fn as_str(self) -> &'static str {
        match self {
            ItemType::RawMaterial => "RAW_MATERIAL",
            ItemType::Packaging => "PACKAGING",
            ItemType::FinishedGood => "FINISHED_GOOD",
            ItemType::SemiFinished => "SEMI_FINISHED",
            ItemType::Solvent => "SOLVENT",
        }
    }

    /// Loại khu vực lưu hàng loại này (hai bộ giá trị trùng nhau). `match` liệt kê đủ để thêm
    /// loại hàng mới mà quên khu vực thì không biên dịch được.
    pub fn zone_type(self) -> ZoneType {
        match self {
            ItemType::RawMaterial => ZoneType::RawMaterial,
            ItemType::Packaging => ZoneType::Packaging,
            ItemType::FinishedGood => ZoneType::FinishedGood,
            ItemType::SemiFinished => ZoneType::SemiFinished,
            ItemType::Solvent => ZoneType::Solvent,
        }
    }
}

impl std::str::FromStr for ItemType {
    type Err = DomainError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "RAW_MATERIAL" => Ok(ItemType::RawMaterial),
            "PACKAGING" => Ok(ItemType::Packaging),
            "FINISHED_GOOD" => Ok(ItemType::FinishedGood),
            "SEMI_FINISHED" => Ok(ItemType::SemiFinished),
            "SOLVENT" => Ok(ItemType::Solvent),
            other => Err(DomainError::InvalidItemType(other.to_owned())),
        }
    }
}

/// Vì sao một đơn vị không được khai báo trong bảng quy đổi của hàng hoá.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConversionRejection {
    /// Chính là đơn vị chính (hệ số luôn = 1).
    SameAsBase,
    /// Cùng nhóm có tỉ lệ với đơn vị chính → hệ thống tự quy đổi.
    SameDimension,
}

/// Luật khai báo quy đổi: chỉ cho đơn vị khác đơn vị chính và không tự quy đổi được
/// (khác nhóm, hoặc cả hai đều là PACK).
pub fn check_conversion(
    base_id: Uuid,
    base: UomDimension,
    uom_id: Uuid,
    uom: UomDimension,
) -> Result<(), ConversionRejection> {
    if base_id == uom_id {
        return Err(ConversionRejection::SameAsBase);
    }
    if base == uom && base.has_ratio() {
        return Err(ConversionRejection::SameDimension);
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UomRecord {
    pub id: Uuid,
    pub code: String,
    pub name: String,
    pub dimension: UomDimension,
    /// Số đơn vị mốc trong 1 đơn vị này; `None` với PACK.
    pub ratio_to_anchor: Option<Decimal>,
    /// Do `erp-seeder system` tạo: không xoá, không đổi mã / nhóm / tỉ lệ.
    pub is_system: bool,
    pub is_active: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Đơn vị tính gắn kèm hàng hoá / dòng quy đổi.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UomRef {
    pub id: Uuid,
    pub code: String,
    pub name: String,
    pub dimension: UomDimension,
    pub is_active: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemRecord {
    pub id: Uuid,
    pub code: String,
    pub name: String,
    pub alias: Option<String>,
    pub item_type: ItemType,
    /// Đơn vị lưu kho; không đổi sau khi tạo.
    pub base_uom: UomRef,
    pub is_lot_managed: bool,
    pub requires_qc: bool,
    /// `false` = không nhập / xuất kho (vd nước RO tự sản xuất): không tồn kho, không lô, không
    /// kiểm nhập, không mua. Không đổi sau khi tạo.
    pub is_stock_tracked: bool,
    /// Tồn tối thiểu / lượng đặt gợi ý / ngưỡng cảnh báo hạn dùng (chỉ hàng quản lý tồn kho).
    pub stock_levels: ItemStockLevels,
    pub is_active: bool,
    /// Ảnh chính (bucket public), nếu có.
    pub primary_image: Option<ItemImageRef>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Mức tồn dùng cho cảnh báo kho (theo đơn vị chính) + hạn dùng của hàng tự sản xuất. `None` =
/// không đặt. Chỉ hàng quản lý tồn kho.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ItemStockLevels {
    /// Tồn dùng được + PO đang về thấp hơn số này → cảnh báo tồn thấp (> 0).
    pub min_stock_qty_base: Option<Decimal>,
    /// Lượng đặt gợi ý tối thiểu mỗi lần (> 0).
    pub reorder_qty_base: Option<Decimal>,
    /// Báo trước hạn dùng bao nhiêu ngày (1–3650); `None` = mặc định cấu hình.
    pub expiry_warning_days: Option<i32>,
    /// Số tháng hạn dùng của hàng tự sản xuất (1–600): HSD lô ra = NSX + số tháng này.
    pub shelf_life_months: Option<i32>,
}

impl ItemStockLevels {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// Nguồn hệ số của một đơn vị dùng được cho hàng hoá.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum UnitSource {
    /// Đơn vị chính, hệ số 1.
    Base,
    /// Cùng nhóm với đơn vị chính: tỉ lệ(đơn vị) / tỉ lệ(đơn vị chính).
    Standard,
    /// Khai báo trong bảng quy đổi của hàng hoá.
    Conversion,
}

/// Một đơn vị nhập số lượng được cho hàng hoá: `1 uom = factor_to_base × đơn vị chính`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemUnit {
    pub uom: UomRef,
    pub factor_to_base: Decimal,
    pub source: UnitSource,
}

/// Hàng hoá kèm theo trong danh sách hàng của nhà cung cấp / dòng chứng từ.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemRef {
    pub id: Uuid,
    pub code: String,
    pub name: String,
    pub item_type: ItemType,
    /// Mã đơn vị chính: số lượng `*_base` của chứng từ tính theo đơn vị này.
    pub base_uom_code: String,
    pub is_active: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemDetail {
    pub item: ItemRecord,
    /// Đơn vị chính, rồi các đơn vị chuẩn đang bật cùng nhóm, rồi các dòng quy đổi có
    /// đơn vị đang bật.
    pub units: Vec<ItemUnit>,
    /// Ảnh chính trước, rồi theo thời điểm upload.
    pub images: Vec<ItemImageRecord>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConversionRecord {
    pub item_id: Uuid,
    pub uom: UomRef,
    pub factor_to_base: Decimal,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use super::*;

    #[test]
    fn enums_round_trip_through_db_strings_and_json() {
        for d in [
            UomDimension::Mass,
            UomDimension::Volume,
            UomDimension::Length,
            UomDimension::Count,
            UomDimension::Pack,
        ] {
            assert_eq!(UomDimension::from_str(d.as_str()).unwrap(), d);
            assert_eq!(serde_json::to_value(d).unwrap(), d.as_str());
        }
        for t in [
            ItemType::RawMaterial,
            ItemType::Packaging,
            ItemType::FinishedGood,
            ItemType::SemiFinished,
            ItemType::Solvent,
        ] {
            assert_eq!(ItemType::from_str(t.as_str()).unwrap(), t);
            assert_eq!(serde_json::to_value(t).unwrap(), t.as_str());
            assert_eq!(t.zone_type().as_str(), t.as_str());
        }
        assert!(UomDimension::from_str("mass").is_err());
        assert!(ItemType::from_str("FINISHED_GOODS").is_err());
    }

    #[test]
    fn conversions_only_for_units_without_automatic_ratio() {
        let (kg, g, l, thung, hop) = (
            Uuid::now_v7(),
            Uuid::now_v7(),
            Uuid::now_v7(),
            Uuid::now_v7(),
            Uuid::now_v7(),
        );
        use UomDimension::*;
        assert_eq!(
            check_conversion(kg, Mass, kg, Mass),
            Err(ConversionRejection::SameAsBase)
        );
        assert_eq!(
            check_conversion(kg, Mass, g, Mass),
            Err(ConversionRejection::SameDimension)
        );
        assert_eq!(check_conversion(kg, Mass, l, Volume), Ok(()));
        assert_eq!(check_conversion(kg, Mass, thung, Pack), Ok(()));
        assert_eq!(check_conversion(hop, Pack, thung, Pack), Ok(()));
        assert_eq!(
            check_conversion(hop, Pack, hop, Pack),
            Err(ConversionRejection::SameAsBase)
        );
    }
}
