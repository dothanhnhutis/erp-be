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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum UomDimension {
    Mass,
    Volume,
    Length,
    Count,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ItemType {
    RawMaterial,
    Packaging,
    FinishedGood,
    SemiFinished,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConversionRejection {
    SameAsBase,
    SameDimension,
}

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
    pub ratio_to_anchor: Option<Decimal>,
    pub is_system: bool,
    pub is_active: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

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
    pub base_uom: UomRef,
    pub is_lot_managed: bool,
    pub requires_qc: bool,
    pub is_stock_tracked: bool,
    pub stock_levels: ItemStockLevels,
    pub is_active: bool,
    pub primary_image: Option<ItemImageRef>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ItemStockLevels {
    pub min_stock_qty_base: Option<Decimal>,
    pub reorder_qty_base: Option<Decimal>,
    pub expiry_warning_days: Option<i32>,
    pub shelf_life_months: Option<i32>,
}

impl ItemStockLevels {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum UnitSource {
    Base,
    Standard,
    Conversion,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemUnit {
    pub uom: UomRef,
    pub factor_to_base: Decimal,
    pub source: UnitSource,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemRef {
    pub id: Uuid,
    pub code: String,
    pub name: String,
    pub item_type: ItemType,
    pub base_uom_code: String,
    pub is_active: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemDetail {
    pub item: ItemRecord,
    pub units: Vec<ItemUnit>,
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
