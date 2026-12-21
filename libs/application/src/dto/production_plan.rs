use chrono::{DateTime, NaiveDate, Utc};
use domain::{
    entities::{
        currency::Currency,
        production::{BomRef, BomStatus},
        production_plan::{
            DraftPurchaseOrder, LastPurchase, PlanAction, PlanDetail, PlanLineRecord, PlanMaterial,
            PlanPurchaseOrderRef, PlanRecord, PlanRequirements, PlanStatus,
        },
    },
    pagination::{PageRequest, SortKey, SortOrder},
    repositories::production_plan::{PlanFilter, PlanSort},
};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use validator::Validate;

use crate::dto::{
    auth::serialize_dt_to_3millis,
    item_price::PriceUnitResponse,
    pagination::{
        SortParam, normalize_search, page_request, serialize_opt_dt_to_3millis, sort_keys,
    },
    purchasing::{ItemRefResponse, UserRefResponse, VendorRefResponse},
};

#[derive(Debug, Deserialize, Validate)]
pub struct PlanListQuery {
    #[validate(range(min = 1, max = 10000, message = "Số trang phải từ 1 đến 10000"))]
    pub page: Option<u32>,
    #[validate(range(min = 1, max = 100, message = "Số dòng mỗi trang phải từ 1 đến 100"))]
    pub page_size: Option<u32>,
    #[validate(length(max = 100, message = "Từ khoá tìm kiếm tối đa 100 ký tự"))]
    pub q: Option<String>,
    pub status: Option<PlanStatus>,
    pub sort: Option<SortParam<PlanSort>>,
}

impl PlanListQuery {
    pub fn into_filter(self) -> (PlanFilter, PageRequest) {
        (
            PlanFilter {
                q: normalize_search(self.q),
                status: self.status,
                sort: sort_keys(
                    self.sort,
                    SortKey::new(PlanSort::CreatedAt, SortOrder::Desc),
                ),
            },
            page_request(self.page, self.page_size),
        )
    }
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct PlanLineRequest {
    pub bom_id: Uuid,
    pub qty: Decimal,
    pub uom_id: Option<Uuid>,
    pub planned_date: NaiveDate,
    #[validate(length(max = 500, message = "Ghi chú dòng tối đa 500 ký tự"))]
    pub notes: Option<String>,
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct PlanRequest {
    pub revision: Option<i32>,
    #[validate(length(max = 200, message = "Tên kế hoạch tối đa 200 ký tự"))]
    pub title: Option<String>,
    pub include_incoming: Option<bool>,
    pub include_min_stock: Option<bool>,
    #[validate(length(max = 2000, message = "Ghi chú tối đa 2000 ký tự"))]
    pub notes: Option<String>,
    #[validate(nested)]
    pub lines: Vec<PlanLineRequest>,
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct ConfirmPlanRequest {
    pub revision: i32,
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct PlanPurchaseLineRequest {
    pub item_id: Uuid,
    pub vendor_id: Uuid,
    pub qty_base: Decimal,
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct PlanPurchaseRequest {
    #[validate(nested)]
    pub lines: Vec<PlanPurchaseLineRequest>,
}

#[derive(Debug, Serialize)]
pub struct PlanResponse {
    pub id: Uuid,
    pub plan_number: String,
    pub title: Option<String>,
    pub status: PlanStatus,
    pub revision: i32,
    pub include_incoming: bool,
    pub include_min_stock: bool,
    pub notes: Option<String>,
    pub first_date: Option<NaiveDate>,
    pub line_count: u64,
    pub purchase_order_count: u64,
    pub created_by: UserRefResponse,
    pub confirmed_by: Option<UserRefResponse>,
    #[serde(serialize_with = "serialize_opt_dt_to_3millis")]
    pub confirmed_at: Option<DateTime<Utc>>,
    pub cancelled_by: Option<UserRefResponse>,
    #[serde(serialize_with = "serialize_opt_dt_to_3millis")]
    pub cancelled_at: Option<DateTime<Utc>>,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub created_at: DateTime<Utc>,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub updated_at: DateTime<Utc>,
}

impl From<PlanRecord> for PlanResponse {
    fn from(p: PlanRecord) -> Self {
        Self {
            id: p.id,
            plan_number: p.plan_number,
            title: p.title,
            status: p.status,
            revision: p.revision,
            include_incoming: p.include_incoming,
            include_min_stock: p.include_min_stock,
            notes: p.notes,
            first_date: p.first_date,
            line_count: p.line_count,
            purchase_order_count: p.purchase_order_count,
            created_by: p.created_by.into(),
            confirmed_by: p.confirmed_by.map(Into::into),
            confirmed_at: p.confirmed_at,
            cancelled_by: p.cancelled_by.map(Into::into),
            cancelled_at: p.cancelled_at,
            created_at: p.created_at,
            updated_at: p.updated_at,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct PlanBomResponse {
    pub id: Uuid,
    pub version: i32,
    pub status: BomStatus,
}

impl From<BomRef> for PlanBomResponse {
    fn from(b: BomRef) -> Self {
        Self {
            id: b.id,
            version: b.version,
            status: b.status,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct PlanLineResponse {
    pub id: Uuid,
    pub line_no: i32,
    pub item: ItemRefResponse,
    pub bom: PlanBomResponse,
    pub bom_effective_from: NaiveDate,
    pub bom_effective_to: Option<NaiveDate>,
    pub qty: Decimal,
    pub uom_id: Uuid,
    pub uom_code: String,
    pub uom_name: String,
    pub conversion_factor: Decimal,
    pub qty_base: Decimal,
    pub planned_date: NaiveDate,
    pub notes: Option<String>,
}

impl From<PlanLineRecord> for PlanLineResponse {
    fn from(l: PlanLineRecord) -> Self {
        Self {
            id: l.id,
            line_no: l.line_no,
            item: l.item.into(),
            bom: l.bom.into(),
            bom_effective_from: l.bom_effective_from,
            bom_effective_to: l.bom_effective_to,
            qty: l.qty.normalize(),
            uom_id: l.uom_id,
            uom_code: l.uom_code,
            uom_name: l.uom_name,
            conversion_factor: l.conversion_factor.normalize(),
            qty_base: l.qty_base.normalize(),
            planned_date: l.planned_date,
            notes: l.notes,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct PlanPurchaseOrderResponse {
    pub id: Uuid,
    pub po_number: String,
    pub status: String,
    pub vendor: VendorRefResponse,
    pub line_count: u64,
}

impl From<PlanPurchaseOrderRef> for PlanPurchaseOrderResponse {
    fn from(p: PlanPurchaseOrderRef) -> Self {
        Self {
            id: p.id,
            po_number: p.po_number,
            status: p.status,
            vendor: p.vendor.into(),
            line_count: p.line_count,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct PlanDetailResponse {
    #[serde(flatten)]
    pub plan: PlanResponse,
    pub lines: Vec<PlanLineResponse>,
    pub purchase_orders: Vec<PlanPurchaseOrderResponse>,
}

impl From<PlanDetail> for PlanDetailResponse {
    fn from(d: PlanDetail) -> Self {
        Self {
            plan: d.plan.into(),
            lines: d.lines.into_iter().map(Into::into).collect(),
            purchase_orders: d.purchase_orders.into_iter().map(Into::into).collect(),
        }
    }
}

fn with_vat(amount: Decimal, vat_rate_pct: Decimal) -> Decimal {
    amount * (Decimal::ONE_HUNDRED + vat_rate_pct) / Decimal::ONE_HUNDRED
}

#[derive(Debug, Serialize)]
pub struct LastPurchaseResponse {
    pub vendor: Option<VendorRefResponse>,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub received_at: DateTime<Utc>,
    pub price_base_vnd: Decimal,
    pub price_base_vnd_with_vat: Decimal,
    pub vat_rate_pct: Decimal,
}

impl From<LastPurchase> for LastPurchaseResponse {
    fn from(l: LastPurchase) -> Self {
        Self {
            vendor: l.vendor.map(Into::into),
            received_at: l.received_at,
            price_base_vnd_with_vat: with_vat(l.price_base_vnd, l.vat_rate_pct)
                .round_dp(6)
                .normalize(),
            price_base_vnd: l.price_base_vnd.normalize(),
            vat_rate_pct: l.vat_rate_pct.normalize(),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct PlanMaterialResponse {
    pub item: ItemRefResponse,
    pub is_semi_finished: bool,
    pub action: PlanAction,
    pub bom: Option<PlanBomResponse>,
    pub level: u32,
    pub unit: Option<PriceUnitResponse>,
    pub required: Decimal,
    pub available: Decimal,
    pub quarantine: Decimal,
    pub incoming: Decimal,
    pub min_stock: Decimal,
    pub shortage: Decimal,
    pub suggested: Decimal,
    pub ordered: Decimal,
    pub remaining: Decimal,
    pub estimated_vnd: Option<Decimal>,
    pub estimated_vnd_with_vat: Option<Decimal>,
    pub last_purchase: Option<LastPurchaseResponse>,
    pub suggested_vendor: Option<VendorRefResponse>,
    pub vendors: Vec<VendorRefResponse>,
}

impl From<PlanMaterial> for PlanMaterialResponse {
    fn from(m: PlanMaterial) -> Self {
        let remaining = if m.action == PlanAction::Make {
            Decimal::ZERO
        } else {
            (m.suggested - m.ordered).max(Decimal::ZERO)
        };
        let estimated = m
            .last_purchase
            .as_ref()
            .filter(|_| m.action != PlanAction::Make)
            .map(|l| {
                let amount = m.suggested * l.price_base_vnd;
                (
                    amount.round_dp(0).normalize(),
                    with_vat(amount, l.vat_rate_pct).round_dp(0).normalize(),
                )
            });
        Self {
            unit: m.unit.as_ref().map(Into::into),
            item: m.item.into(),
            is_semi_finished: m.is_semi_finished,
            action: m.action,
            bom: m.bom.map(Into::into),
            level: m.level,
            required: m.required.normalize(),
            available: m.available.normalize(),
            quarantine: m.quarantine.normalize(),
            incoming: m.incoming.normalize(),
            min_stock: m.min_stock.normalize(),
            shortage: m.shortage.normalize(),
            suggested: m.suggested.normalize(),
            ordered: m.ordered.normalize(),
            remaining: remaining.normalize(),
            estimated_vnd: estimated.map(|e| e.0),
            estimated_vnd_with_vat: estimated.map(|e| e.1),
            last_purchase: m.last_purchase.map(Into::into),
            suggested_vendor: m.suggested_vendor.map(Into::into),
            vendors: m.vendors.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct PlanRequirementsResponse {
    pub live: bool,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub computed_at: DateTime<Utc>,
    pub stock_date: Option<NaiveDate>,
    pub materials: Vec<PlanMaterialResponse>,
}

impl From<PlanRequirements> for PlanRequirementsResponse {
    fn from(r: PlanRequirements) -> Self {
        Self {
            live: r.live,
            computed_at: r.computed_at,
            stock_date: r.stock_date,
            materials: r.materials.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct DraftPurchaseOrderResponse {
    pub id: Uuid,
    pub po_number: String,
    pub vendor: VendorRefResponse,
    pub currency: Currency,
    pub line_count: u64,
}

impl From<DraftPurchaseOrder> for DraftPurchaseOrderResponse {
    fn from(d: DraftPurchaseOrder) -> Self {
        Self {
            id: d.id,
            po_number: d.po_number,
            vendor: d.vendor.into(),
            currency: d.currency,
            line_count: d.line_count,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use domain::entities::{item::ItemRef, item::ItemType};

    use super::*;

    fn dec(s: &str) -> Decimal {
        Decimal::from_str(s).unwrap()
    }

    fn material(action: PlanAction, suggested: &str, ordered: &str) -> PlanMaterial {
        PlanMaterial {
            item: ItemRef {
                id: Uuid::nil(),
                code: "GLY".into(),
                name: "Glycerin".into(),
                item_type: ItemType::RawMaterial,
                base_uom_code: "G".into(),
                is_active: true,
            },
            is_semi_finished: false,
            action,
            bom: None,
            level: 1,
            unit: None,
            required: dec("1000"),
            available: dec("0"),
            quarantine: dec("0"),
            incoming: dec("0"),
            min_stock: dec("0"),
            shortage: dec(suggested),
            suggested: dec(suggested),
            ordered: dec(ordered),
            last_purchase: Some(LastPurchase {
                vendor: None,
                received_at: Utc::now(),
                price_base_vnd: dec("55"),
                vat_rate_pct: dec("8"),
            }),
            suggested_vendor: None,
            vendors: vec![],
        }
    }

    #[test]
    fn remaining_and_estimates_follow_the_suggestion() {
        let r = PlanMaterialResponse::from(material(PlanAction::Buy, "1000", "400"));
        assert_eq!(r.remaining, dec("600"));
        assert_eq!(r.estimated_vnd, Some(dec("55000")));
        assert_eq!(r.estimated_vnd_with_vat, Some(dec("59400")));
        assert_eq!(
            r.last_purchase.unwrap().price_base_vnd_with_vat,
            dec("59.4")
        );

        let over = PlanMaterialResponse::from(material(PlanAction::Buy, "1000", "1200"));
        assert_eq!(over.remaining, dec("0"));

        let make = PlanMaterialResponse::from(material(PlanAction::Make, "1000", "0"));
        assert_eq!(make.remaining, dec("0"));
        assert_eq!(make.estimated_vnd, None);
    }

    #[test]
    fn list_query_defaults_to_newest_first() {
        let (filter, page) = PlanListQuery {
            page: None,
            page_size: None,
            q: Some("  ".into()),
            status: Some(PlanStatus::Draft),
            sort: None,
        }
        .into_filter();
        assert_eq!(filter.q, None);
        assert_eq!(filter.status, Some(PlanStatus::Draft));
        assert_eq!(
            filter.sort,
            vec![SortKey::new(PlanSort::CreatedAt, SortOrder::Desc)]
        );
        assert_eq!(page.page, 1);
    }
}
