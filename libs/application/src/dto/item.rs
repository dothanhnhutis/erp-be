use chrono::{DateTime, Utc};
use domain::{
    entities::item::{
        ConversionRecord, ItemDetail, ItemRecord, ItemType, ItemUnit, UnitSource, UomDimension,
        UomRecord, UomRef,
    },
    pagination::{PageRequest, SortKey, SortOrder},
    repositories::item::{ItemFilter, ItemSort, UomFilter, UomSort},
};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use validator::Validate;

use crate::{
    dto::{
        auth::serialize_dt_to_3millis,
        item_file::{ItemImageResponse, ItemImageUrls},
        pagination::{SortParam, normalize_search, page_request, sort_keys},
        purchasing::nullable,
    },
    media::PublicUrls,
};

#[derive(Debug, Deserialize, Validate)]
pub struct UomListQuery {
    #[validate(range(min = 1, max = 10000, message = "Số trang phải từ 1 đến 10000"))]
    pub page: Option<u32>,
    #[validate(range(min = 1, max = 100, message = "Số dòng mỗi trang phải từ 1 đến 100"))]
    pub page_size: Option<u32>,
    #[validate(length(max = 100, message = "Từ khoá tìm kiếm tối đa 100 ký tự"))]
    pub q: Option<String>,
    pub dimension: Option<UomDimension>,
    pub is_system: Option<bool>,
    pub is_active: Option<bool>,
    pub sort: Option<SortParam<UomSort>>,
}

impl UomListQuery {
    pub fn into_filter(self) -> (UomFilter, PageRequest) {
        (
            UomFilter {
                q: normalize_search(self.q),
                dimension: self.dimension,
                is_system: self.is_system,
                is_active: self.is_active,
                sort: sort_keys(self.sort, SortKey::new(UomSort::Code, SortOrder::Asc)),
            },
            page_request(self.page, self.page_size),
        )
    }
}

#[derive(Debug, Deserialize, Validate)]
pub struct ItemListQuery {
    #[validate(range(min = 1, max = 10000, message = "Số trang phải từ 1 đến 10000"))]
    pub page: Option<u32>,
    #[validate(range(min = 1, max = 100, message = "Số dòng mỗi trang phải từ 1 đến 100"))]
    pub page_size: Option<u32>,
    #[validate(length(max = 100, message = "Từ khoá tìm kiếm tối đa 100 ký tự"))]
    pub q: Option<String>,
    pub item_type: Option<ItemType>,
    pub base_uom_id: Option<Uuid>,
    pub is_lot_managed: Option<bool>,
    pub requires_qc: Option<bool>,
    pub is_stock_tracked: Option<bool>,
    pub is_active: Option<bool>,
    pub sort: Option<SortParam<ItemSort>>,
}

impl ItemListQuery {
    pub fn into_filter(self) -> (ItemFilter, PageRequest) {
        (
            ItemFilter {
                q: normalize_search(self.q),
                item_type: self.item_type,
                base_uom_id: self.base_uom_id,
                is_lot_managed: self.is_lot_managed,
                requires_qc: self.requires_qc,
                is_stock_tracked: self.is_stock_tracked,
                is_active: self.is_active,
                sort: sort_keys(self.sort, SortKey::new(ItemSort::Code, SortOrder::Asc)),
            },
            page_request(self.page, self.page_size),
        )
    }
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct CreateUomRequest {
    pub code: String,
    #[validate(length(max = 100, message = "Tên tối đa 100 ký tự"))]
    pub name: String,
    pub dimension: UomDimension,
    pub ratio_to_anchor: Option<Decimal>,
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct UpdateUomRequest {
    pub code: Option<String>,
    #[validate(length(max = 100, message = "Tên tối đa 100 ký tự"))]
    pub name: Option<String>,
    pub is_active: Option<bool>,
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct CreateItemRequest {
    pub code: String,
    #[validate(length(max = 255, message = "Tên tối đa 255 ký tự"))]
    pub name: String,
    #[validate(length(max = 255, message = "Tên gọi khác tối đa 255 ký tự"))]
    pub alias: Option<String>,
    pub item_type: ItemType,
    pub base_uom_id: Uuid,
    pub is_lot_managed: Option<bool>,
    pub requires_qc: Option<bool>,
    pub is_stock_tracked: Option<bool>,
    pub min_stock_qty_base: Option<Decimal>,
    pub reorder_qty_base: Option<Decimal>,
    pub expiry_warning_days: Option<i32>,
    pub shelf_life_months: Option<i32>,
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct UpdateItemRequest {
    pub code: Option<String>,
    #[validate(length(max = 255, message = "Tên tối đa 255 ký tự"))]
    pub name: Option<String>,
    #[validate(length(max = 255, message = "Tên gọi khác tối đa 255 ký tự"))]
    pub alias: Option<String>,
    pub item_type: Option<ItemType>,
    pub is_lot_managed: Option<bool>,
    pub requires_qc: Option<bool>,
    pub is_active: Option<bool>,
    #[serde(default, deserialize_with = "nullable")]
    pub min_stock_qty_base: Option<Option<Decimal>>,
    #[serde(default, deserialize_with = "nullable")]
    pub reorder_qty_base: Option<Option<Decimal>>,
    #[serde(default, deserialize_with = "nullable")]
    pub expiry_warning_days: Option<Option<i32>>,
    #[serde(default, deserialize_with = "nullable")]
    pub shelf_life_months: Option<Option<i32>>,
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct PutConversionRequest {
    pub factor_to_base: Decimal,
}

#[derive(Debug, Serialize)]
pub struct UomResponse {
    pub id: Uuid,
    pub code: String,
    pub name: String,
    pub dimension: UomDimension,
    pub ratio_to_anchor: Option<Decimal>,
    pub is_system: bool,
    pub is_active: bool,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub created_at: DateTime<Utc>,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub updated_at: DateTime<Utc>,
}

impl From<UomRecord> for UomResponse {
    fn from(r: UomRecord) -> Self {
        Self {
            id: r.id,
            code: r.code,
            name: r.name,
            dimension: r.dimension,
            ratio_to_anchor: r.ratio_to_anchor.map(|d| d.normalize()),
            is_system: r.is_system,
            is_active: r.is_active,
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct UomRefResponse {
    pub id: Uuid,
    pub code: String,
    pub name: String,
    pub dimension: UomDimension,
    pub is_active: bool,
}

impl From<UomRef> for UomRefResponse {
    fn from(u: UomRef) -> Self {
        Self {
            id: u.id,
            code: u.code,
            name: u.name,
            dimension: u.dimension,
            is_active: u.is_active,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct ItemResponse {
    pub id: Uuid,
    pub code: String,
    pub name: String,
    pub alias: Option<String>,
    pub item_type: ItemType,
    pub base_uom: UomRefResponse,
    pub is_lot_managed: bool,
    pub requires_qc: bool,
    pub is_stock_tracked: bool,
    pub min_stock_qty_base: Option<Decimal>,
    pub reorder_qty_base: Option<Decimal>,
    pub expiry_warning_days: Option<i32>,
    pub shelf_life_months: Option<i32>,
    pub is_active: bool,
    pub image: Option<ItemImageUrls>,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub created_at: DateTime<Utc>,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub updated_at: DateTime<Utc>,
}

impl ItemResponse {
    pub fn new(r: ItemRecord, urls: &PublicUrls) -> Self {
        Self {
            id: r.id,
            code: r.code,
            name: r.name,
            alias: r.alias,
            item_type: r.item_type,
            base_uom: r.base_uom.into(),
            is_lot_managed: r.is_lot_managed,
            requires_qc: r.requires_qc,
            is_stock_tracked: r.is_stock_tracked,
            min_stock_qty_base: r.stock_levels.min_stock_qty_base.map(|d| d.normalize()),
            reorder_qty_base: r.stock_levels.reorder_qty_base.map(|d| d.normalize()),
            expiry_warning_days: r.stock_levels.expiry_warning_days,
            shelf_life_months: r.stock_levels.shelf_life_months,
            is_active: r.is_active,
            image: r
                .primary_image
                .as_ref()
                .map(|i| ItemImageUrls::new(i, urls)),
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct ItemUnitResponse {
    pub uom: UomRefResponse,
    pub factor_to_base: Decimal,
    pub source: UnitSource,
}

impl From<ItemUnit> for ItemUnitResponse {
    fn from(u: ItemUnit) -> Self {
        Self {
            uom: u.uom.into(),
            factor_to_base: u.factor_to_base.normalize(),
            source: u.source,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct ItemDetailResponse {
    #[serde(flatten)]
    pub item: ItemResponse,
    pub units: Vec<ItemUnitResponse>,
    pub images: Vec<ItemImageResponse>,
}

impl ItemDetailResponse {
    pub fn new(d: ItemDetail, urls: &PublicUrls) -> Self {
        Self {
            item: ItemResponse::new(d.item, urls),
            units: d.units.into_iter().map(Into::into).collect(),
            images: d
                .images
                .into_iter()
                .map(|i| ItemImageResponse::new(i, urls))
                .collect(),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct ConversionResponse {
    pub item_id: Uuid,
    pub uom: UomRefResponse,
    pub factor_to_base: Decimal,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub created_at: DateTime<Utc>,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub updated_at: DateTime<Utc>,
}

impl From<ConversionRecord> for ConversionResponse {
    fn from(r: ConversionRecord) -> Self {
        Self {
            item_id: r.item_id,
            uom: r.uom.into(),
            factor_to_base: r.factor_to_base.normalize(),
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use serde_json::json;

    use super::*;

    #[test]
    fn list_queries_default_to_code_asc_and_parse_filters() {
        let q: UomListQuery = serde_json::from_value(json!({})).unwrap();
        assert!(q.validate().is_ok());
        let (f, page) = q.into_filter();
        assert_eq!(f.sort, [SortKey::new(UomSort::Code, SortOrder::Asc)]);
        assert_eq!((page.page, page.page_size), (1, 20));

        let q: ItemListQuery = serde_json::from_value(json!({
            "item_type": "SOLVENT", "is_lot_managed": false, "sort": "base_uom_code,created_at",
            "q": "  ethanol "
        }))
        .unwrap();
        let (f, _) = q.into_filter();
        assert_eq!(f.item_type, Some(ItemType::Solvent));
        assert_eq!(f.is_lot_managed, Some(false));
        assert_eq!(f.q.as_deref(), Some("ethanol"));
        assert_eq!(
            f.sort,
            [
                SortKey::new(ItemSort::BaseUomCode, SortOrder::Asc),
                SortKey::new(ItemSort::CreatedAt, SortOrder::Desc),
            ]
        );
        assert!(serde_json::from_value::<UomListQuery>(json!({ "dimension": "WEIGHT" })).is_err());
        assert!(serde_json::from_value::<ItemListQuery>(json!({ "sort": "uom" })).is_err());
    }

    #[test]
    fn immutable_fields_are_rejected_in_patch() {
        let id = Uuid::now_v7();
        assert!(serde_json::from_value::<UpdateItemRequest>(json!({ "base_uom_id": id })).is_err());
        assert!(
            serde_json::from_value::<UpdateItemRequest>(json!({ "is_stock_tracked": false }))
                .is_err()
        );
        assert!(
            serde_json::from_value::<UpdateUomRequest>(json!({ "dimension": "MASS" })).is_err()
        );
        assert!(
            serde_json::from_value::<UpdateUomRequest>(json!({ "ratio_to_anchor": "1" })).is_err()
        );
        let ok: UpdateItemRequest = serde_json::from_value(json!({ "alias": "" })).unwrap();
        assert_eq!(ok.alias.as_deref(), Some(""));
    }

    #[test]
    fn decimals_accept_strings_and_numbers_and_serialize_as_strings() {
        for (input, expected) in [
            (json!("24"), "24"),
            (json!(24), "24"),
            (json!(0.79), "0.79"),
            (json!("0.000001"), "0.000001"),
        ] {
            let req: PutConversionRequest =
                serde_json::from_value(json!({ "factor_to_base": input })).unwrap();
            assert_eq!(req.factor_to_base.to_string(), expected);
        }
        assert!(
            serde_json::from_value::<PutConversionRequest>(json!({ "factor_to_base": "abc" }))
                .is_err()
        );

        let now = Utc::now();
        let uom = UomResponse::from(UomRecord {
            id: Uuid::now_v7(),
            code: "KG".into(),
            name: "Kilôgam".into(),
            dimension: UomDimension::Mass,
            ratio_to_anchor: Some(Decimal::from_str("1000.000000").unwrap()),
            is_system: true,
            is_active: true,
            created_at: now,
            updated_at: now,
        });
        let v = serde_json::to_value(uom).unwrap();
        assert_eq!(v["ratio_to_anchor"], "1000");
        assert_eq!(v["dimension"], "MASS");
    }
}
