//! Repo kho: tra cứu tồn / sổ kho / thẻ kho / nhập – xuất – tồn, lô nội bộ, lô NCC + COA,
//! chứng từ kho (tồn đầu kỳ, phiếu nhập). Ghi sổ chung qua [`ledger`].
//!
//! Alias cố định trong mọi câu SQL: `m` = inventory_movements, `sbal` = stock_balances,
//! `l` = lots, `vl` = vendor_lots, `lv` = vendors (NCC của lô NCC), `i` = items,
//! `bu` = uoms (đơn vị chính), `sb` = storage_bins, `z` = warehouse_zones, `lo` = locations.

pub mod adjustment;
pub mod alert;
pub mod count;
pub mod issue;
pub(crate) mod ledger;
pub mod lot;
pub mod lot_cost;
pub mod lot_reevaluation;
pub(crate) mod market_lot;
pub mod opening;
pub mod package;
pub mod period;
pub mod query;
pub mod receipt;
pub(crate) mod trace;
pub mod transfer;
pub mod vendor_lot;

use std::{collections::HashMap, str::FromStr, sync::LazyLock};

use domain::{
    entities::{
        item::ItemRef,
        purchase_order::UserRef,
        stock::{DatePrecision, LotStatus, LotSummary, PartialDate, StockBinRef},
        vendor::VendorRef,
        warehouse::{BinType, ParentRef},
    },
    errors::DomainError,
    repositories::RepoError,
};
use sqlx::{
    PgConnection,
    types::{
        chrono::{DateTime, NaiveDate, Utc},
        uuid::Uuid,
    },
};

use super::purchasing::item_ref;
use crate::persistence::error::map_sqlx_error;

/// Hôm nay theo giờ Việt Nam (hạn dùng, ngày nghiệp vụ).
pub(crate) const TODAY_VN: &str = "(now() AT TIME ZONE 'Asia/Ho_Chi_Minh')::DATE";

/// Cột hàng hoá: cần `JOIN items i` + `JOIN uoms bu ON bu.id = i.base_uom_id`.
pub(crate) const ITEM_COLUMNS: &str = "i.id AS item_id, i.code AS item_code, i.name AS item_name, \
     i.item_type, i.is_active AS item_is_active, bu.code AS base_uom_code";

/// Cột vị trí: cần `JOIN storage_bins sb` + `JOIN warehouse_zones z ON z.id = sb.zone_id` +
/// `JOIN locations lo ON lo.id = z.location_id`.
pub(crate) const BIN_COLUMNS: &str = "sb.id AS bin_id, sb.code AS bin_code, sb.name AS bin_name, \
     sb.bin_type, sb.is_active AS bin_is_active, \
     z.id AS zone_id, z.code AS zone_code, z.name AS zone_name, z.is_active AS zone_is_active, \
     lo.id AS location_id, lo.code AS location_code, lo.name AS location_name, \
     lo.is_active AS location_is_active";

/// Cột lô rút gọn: cần `JOIN lots l` + `LEFT JOIN vendor_lots vl ON vl.id = l.vendor_lot_id`.
/// Hạn dùng: của lô tự sản xuất (theo ngày), không thì của lô NCC; hết hạn TỪ ngày đó.
pub(crate) const LOT_SUMMARY_COLUMNS: &str = "l.id AS lot_id, l.lot_code, l.status AS lot_status, \
     l.received_at AS lot_received_at, vl.vendor_lot_code, \
     COALESCE(l.expiry_date, vl.expiry_date) AS expiry_date, \
     CASE WHEN l.expiry_date IS NOT NULL THEN 'DAY' ELSE vl.expiry_date_precision END \
         AS expiry_date_precision, \
     COALESCE(COALESCE(l.expiry_date, vl.expiry_date) \
              <= (now() AT TIME ZONE 'Asia/Ho_Chi_Minh')::DATE, FALSE) AS is_expired";

#[derive(sqlx::FromRow)]
pub(crate) struct ItemCols {
    item_id: Uuid,
    item_code: String,
    item_name: String,
    item_type: String,
    item_is_active: bool,
    base_uom_code: String,
}

impl TryFrom<ItemCols> for ItemRef {
    type Error = DomainError;
    fn try_from(c: ItemCols) -> Result<Self, Self::Error> {
        item_ref(
            c.item_id,
            c.item_code,
            c.item_name,
            &c.item_type,
            c.base_uom_code,
            c.item_is_active,
        )
    }
}

#[derive(sqlx::FromRow)]
pub(crate) struct BinCols {
    bin_id: Uuid,
    bin_code: String,
    bin_name: String,
    bin_type: String,
    bin_is_active: bool,
    zone_id: Uuid,
    zone_code: String,
    zone_name: String,
    zone_is_active: bool,
    location_id: Uuid,
    location_code: String,
    location_name: String,
    location_is_active: bool,
}

impl TryFrom<BinCols> for StockBinRef {
    type Error = DomainError;
    fn try_from(c: BinCols) -> Result<Self, Self::Error> {
        Ok(StockBinRef {
            id: c.bin_id,
            code: c.bin_code,
            name: c.bin_name,
            bin_type: BinType::from_str(&c.bin_type)?,
            is_usable: c.bin_is_active && c.zone_is_active && c.location_is_active,
            zone: ParentRef {
                id: c.zone_id,
                code: c.zone_code,
                name: c.zone_name,
                is_active: c.zone_is_active,
            },
            location: ParentRef {
                id: c.location_id,
                code: c.location_code,
                name: c.location_name,
                is_active: c.location_is_active,
            },
        })
    }
}

static SELECT_BINS: LazyLock<String> = LazyLock::new(|| {
    format!(
        "SELECT {BIN_COLUMNS} FROM storage_bins sb \
         JOIN warehouse_zones z ON z.id = sb.zone_id \
         JOIN locations lo ON lo.id = z.location_id \
         WHERE sb.id = ANY($1)"
    )
});

/// Vị trí (kèm khu + kho) theo id — cho dòng chứng từ có hơn một vị trí (chuyển kho).
pub(crate) async fn fetch_bins(
    conn: &mut PgConnection,
    ids: &[Uuid],
) -> Result<HashMap<Uuid, StockBinRef>, RepoError> {
    let rows: Vec<BinCols> = sqlx::query_as(SELECT_BINS.as_str())
        .bind(ids)
        .fetch_all(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    rows.into_iter()
        .map(|c| {
            let bin = StockBinRef::try_from(c)?;
            Ok((bin.id, bin))
        })
        .collect::<Result<_, DomainError>>()
        .map_err(RepoError::from)
}

#[derive(sqlx::FromRow)]
pub(crate) struct LotSummaryCols {
    lot_id: Uuid,
    lot_code: String,
    lot_status: String,
    lot_received_at: DateTime<Utc>,
    vendor_lot_code: Option<String>,
    expiry_date: Option<NaiveDate>,
    expiry_date_precision: Option<String>,
    is_expired: bool,
}

impl TryFrom<LotSummaryCols> for LotSummary {
    type Error = DomainError;
    fn try_from(c: LotSummaryCols) -> Result<Self, Self::Error> {
        Ok(LotSummary {
            id: c.lot_id,
            lot_code: c.lot_code,
            status: LotStatus::from_str(&c.lot_status)?,
            vendor_lot_code: c.vendor_lot_code,
            expiry: partial_date(c.expiry_date, c.expiry_date_precision.as_deref())?,
            is_expired: c.is_expired,
            received_at: c.lot_received_at,
        })
    }
}

/// Ngày + độ chính xác đọc từ DB (CHECK bảo đảm cùng có / cùng trống).
pub(crate) fn partial_date(
    date: Option<NaiveDate>,
    precision: Option<&str>,
) -> Result<Option<PartialDate>, DomainError> {
    match (date, precision) {
        (Some(date), Some(p)) => Ok(Some(PartialDate::new(date, DatePrecision::from_str(p)?)?)),
        (None, None) => Ok(None),
        (date, p) => Err(DomainError::InvalidPartialDate(format!("{date:?} / {p:?}"))),
    }
}

/// Người dùng từ 3 cột LEFT JOIN (cùng có / cùng trống).
pub(crate) fn user_ref(
    id: Option<Uuid>,
    username: Option<String>,
    email: Option<String>,
) -> Option<UserRef> {
    match (id, email) {
        (Some(id), Some(email)) => Some(UserRef {
            id,
            username,
            email,
        }),
        _ => None,
    }
}

/// NCC từ 4 cột LEFT JOIN.
pub(crate) fn vendor_ref(
    id: Option<Uuid>,
    code: Option<String>,
    name: Option<String>,
    is_active: Option<bool>,
) -> Option<VendorRef> {
    match (id, code, name, is_active) {
        (Some(id), Some(code), Some(name), Some(is_active)) => Some(VendorRef {
            id,
            code,
            name,
            is_active,
        }),
        _ => None,
    }
}
