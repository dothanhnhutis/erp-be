use chrono::{DateTime, NaiveDate, Utc};
use domain::{
    entities::{
        item::ItemType,
        operation_mode::ReleaseBasis,
        stock::{
            BalanceRecord, CoaFile, LotBalance, LotDetail, LotRecord, LotReevaluation, LotStatus,
            LotStatusEvent, LotSummary, LotTest, LotTestStatus, MovementRecord, MovementType,
            PartialDate, ReevaluationMethod, ReevaluationResult, StockBinRef, StockCard,
            StockCardEntry, StockDocKind, StockDocRef, StockSummaryRow, StockTotals,
            VendorLotRecord, VendorLotRef,
        },
        warehouse::BinType,
    },
    pagination::{PageRequest, SortKey, SortOrder},
    repositories::stock::{
        BalanceFilter, BalanceSort, LotFilter, LotPending, LotSort, MovementFilter, StockScope,
        StockSummaryFilter, VendorLotFilter, VendorLotSort,
    },
};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use validator::Validate;

use crate::dto::{
    auth::serialize_dt_to_3millis,
    pagination::{
        Page, SortParam, normalize_search, page_request, serialize_opt_dt_to_3millis, sort_keys,
    },
    purchasing::{ItemRefResponse, UserRefResponse, VendorRefResponse, nullable},
    warehouse::ParentResponse,
};

pub const VENDOR_LOT_CODE_MAX_CHARS: usize = 100;
pub const MANUFACTURER_MAX_CHARS: usize = 255;

#[derive(Debug, Deserialize, Validate)]
pub struct BalanceListQuery {
    #[validate(range(min = 1, max = 10000, message = "Số trang phải từ 1 đến 10000"))]
    pub page: Option<u32>,
    #[validate(range(min = 1, max = 100, message = "Số dòng mỗi trang phải từ 1 đến 100"))]
    pub page_size: Option<u32>,
    #[validate(length(max = 100, message = "Từ khoá tìm kiếm tối đa 100 ký tự"))]
    pub q: Option<String>,
    pub item_id: Option<Uuid>,
    pub lot_id: Option<Uuid>,
    pub location_id: Option<Uuid>,
    pub zone_id: Option<Uuid>,
    pub storage_bin_id: Option<Uuid>,
    pub item_type: Option<ItemType>,
    pub lot_status: Option<LotStatus>,
    pub bin_type: Option<BinType>,
    pub expires_before: Option<NaiveDate>,
    pub include_zero: Option<bool>,
    pub sort: Option<SortParam<BalanceSort>>,
}

impl BalanceListQuery {
    pub fn into_filter(self) -> (BalanceFilter, PageRequest) {
        let by_item = SortKey::new(BalanceSort::ItemCode, SortOrder::Asc);
        let mut sort = sort_keys(self.sort, by_item);
        if sort == [by_item] {
            sort.push(SortKey::new(BalanceSort::ExpiryDate, SortOrder::Asc));
            sort.push(SortKey::new(BalanceSort::ReceivedAt, SortOrder::Asc));
        }
        (
            BalanceFilter {
                q: normalize_search(self.q),
                item_id: self.item_id,
                lot_id: self.lot_id,
                location_id: self.location_id,
                zone_id: self.zone_id,
                storage_bin_id: self.storage_bin_id,
                item_type: self.item_type,
                lot_status: self.lot_status,
                bin_type: self.bin_type,
                expires_before: self.expires_before,
                include_zero: self.include_zero.unwrap_or(false),
                sort,
            },
            page_request(self.page, self.page_size),
        )
    }
}

#[derive(Debug, Deserialize, Validate)]
pub struct MovementListQuery {
    #[validate(range(min = 1, max = 10000, message = "Số trang phải từ 1 đến 10000"))]
    pub page: Option<u32>,
    #[validate(range(min = 1, max = 100, message = "Số dòng mỗi trang phải từ 1 đến 100"))]
    pub page_size: Option<u32>,
    pub item_id: Option<Uuid>,
    pub lot_id: Option<Uuid>,
    pub storage_bin_id: Option<Uuid>,
    pub location_id: Option<Uuid>,
    pub movement_type: Option<MovementType>,
    pub from: Option<NaiveDate>,
    pub to: Option<NaiveDate>,
}

impl MovementListQuery {
    pub fn into_filter(self) -> (MovementFilter, PageRequest) {
        (
            MovementFilter {
                item_id: self.item_id,
                lot_id: self.lot_id,
                storage_bin_id: self.storage_bin_id,
                location_id: self.location_id,
                movement_type: self.movement_type,
                from: self.from,
                to: self.to,
            },
            page_request(self.page, self.page_size),
        )
    }
}

#[derive(Debug, Deserialize, Validate)]
pub struct StockCardParams {
    #[validate(range(min = 1, max = 10000, message = "Số trang phải từ 1 đến 10000"))]
    pub page: Option<u32>,
    #[validate(range(min = 1, max = 100, message = "Số dòng mỗi trang phải từ 1 đến 100"))]
    pub page_size: Option<u32>,
    pub from: NaiveDate,
    pub to: NaiveDate,
    pub lot_id: Option<Uuid>,
    pub storage_bin_id: Option<Uuid>,
    pub location_id: Option<Uuid>,
}

impl StockCardParams {
    pub fn scope(&self) -> StockScope {
        StockScope {
            location_id: self.location_id,
            storage_bin_id: self.storage_bin_id,
            lot_id: self.lot_id,
        }
    }
}

#[derive(Debug, Deserialize, Validate)]
pub struct StockSummaryQuery {
    #[validate(range(min = 1, max = 10000, message = "Số trang phải từ 1 đến 10000"))]
    pub page: Option<u32>,
    #[validate(range(min = 1, max = 100, message = "Số dòng mỗi trang phải từ 1 đến 100"))]
    pub page_size: Option<u32>,
    pub from: NaiveDate,
    pub to: NaiveDate,
    pub location_id: Option<Uuid>,
    pub item_type: Option<ItemType>,
    #[validate(length(max = 100, message = "Từ khoá tìm kiếm tối đa 100 ký tự"))]
    pub q: Option<String>,
}

impl StockSummaryQuery {
    pub fn into_filter(self) -> (StockSummaryFilter, PageRequest) {
        (
            StockSummaryFilter {
                from: self.from,
                to: self.to,
                location_id: self.location_id,
                item_type: self.item_type,
                q: normalize_search(self.q),
            },
            page_request(self.page, self.page_size),
        )
    }
}

#[derive(Debug, Deserialize, Validate)]
pub struct LotListQuery {
    #[validate(range(min = 1, max = 10000, message = "Số trang phải từ 1 đến 10000"))]
    pub page: Option<u32>,
    #[validate(range(min = 1, max = 100, message = "Số dòng mỗi trang phải từ 1 đến 100"))]
    pub page_size: Option<u32>,
    #[validate(length(max = 100, message = "Từ khoá tìm kiếm tối đa 100 ký tự"))]
    pub q: Option<String>,
    pub item_id: Option<Uuid>,
    pub status: Option<LotStatus>,
    pub vendor_lot_id: Option<Uuid>,
    pub has_stock: Option<bool>,
    pub bin_type: Option<BinType>,
    pub location_id: Option<Uuid>,
    pub expired: Option<bool>,
    pub pending: Option<LotPending>,
    pub sort: Option<SortParam<LotSort>>,
}

impl LotListQuery {
    pub fn into_filter(self) -> (LotFilter, PageRequest) {
        (
            LotFilter {
                q: normalize_search(self.q),
                item_id: self.item_id,
                status: self.status,
                vendor_lot_id: self.vendor_lot_id,
                has_stock: self.has_stock,
                bin_type: self.bin_type,
                location_id: self.location_id,
                expired: self.expired,
                pending: self.pending,
                sort: sort_keys(
                    self.sort,
                    SortKey::new(LotSort::ReceivedAt, SortOrder::Desc),
                ),
            },
            page_request(self.page, self.page_size),
        )
    }
}

#[derive(Debug, Deserialize, Validate)]
pub struct VendorLotListQuery {
    #[validate(range(min = 1, max = 10000, message = "Số trang phải từ 1 đến 10000"))]
    pub page: Option<u32>,
    #[validate(range(min = 1, max = 100, message = "Số dòng mỗi trang phải từ 1 đến 100"))]
    pub page_size: Option<u32>,
    #[validate(length(max = 100, message = "Từ khoá tìm kiếm tối đa 100 ký tự"))]
    pub q: Option<String>,
    pub item_id: Option<Uuid>,
    pub vendor_id: Option<Uuid>,
    pub has_coa: Option<bool>,
    pub expired: Option<bool>,
    pub sort: Option<SortParam<VendorLotSort>>,
}

impl VendorLotListQuery {
    pub fn into_filter(self) -> (VendorLotFilter, PageRequest) {
        (
            VendorLotFilter {
                q: normalize_search(self.q),
                item_id: self.item_id,
                vendor_id: self.vendor_id,
                has_coa: self.has_coa,
                expired: self.expired,
                sort: sort_keys(
                    self.sort,
                    SortKey::new(VendorLotSort::CreatedAt, SortOrder::Desc),
                ),
            },
            page_request(self.page, self.page_size),
        )
    }
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct UpdateLotRequest {
    #[serde(default, deserialize_with = "nullable")]
    pub vendor_lot_id: Option<Option<Uuid>>,
}

#[derive(Debug, Default, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct LotQcRequest {
    #[validate(length(max = 1000, message = "Ghi chú QC tối đa 1000 ký tự"))]
    pub notes: Option<String>,
    pub retest_date: Option<NaiveDate>,
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct RetestDateRequest {
    #[serde(default, deserialize_with = "nullable")]
    pub retest_date: Option<Option<NaiveDate>>,
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct LotDatesRequest {
    pub mfg_date: NaiveDate,
    pub expiry_date: Option<NaiveDate>,
}

pub const MAX_REEVALUATION_LOTS: usize = 50;

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct ReevaluateLotRequest {
    pub method: ReevaluationMethod,
    #[validate(length(max = 255, message = "Tên đơn vị kiểm nghiệm tối đa 255 ký tự"))]
    pub lab_name: Option<String>,
    #[validate(length(max = 100, message = "Số COA / số phiếu kết quả tối đa 100 ký tự"))]
    pub report_no: Option<String>,
    pub tested_on: NaiveDate,
    pub result: ReevaluationResult,
    pub new_expiry_date: Option<NaiveDate>,
    pub new_retest_date: Option<NaiveDate>,
    #[validate(length(max = 1000, message = "Ghi chú tối đa 1000 ký tự"))]
    pub notes: Option<String>,
    #[serde(default, deserialize_with = "comma_separated_uuids")]
    #[validate(length(max = 50, message = "Áp chung tối đa 50 lô mỗi lần đánh giá lại"))]
    pub also_lot_ids: Vec<Uuid>,
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct RecordLotTestRequest {
    pub result: ReevaluationResult,
    #[validate(length(max = 255, message = "Tên đơn vị kiểm nghiệm tối đa 255 ký tự"))]
    pub lab_name: Option<String>,
    #[validate(length(max = 100, message = "Số phiếu kết quả tối đa 100 ký tự"))]
    pub report_no: Option<String>,
    pub tested_on: NaiveDate,
    #[validate(length(max = 1000, message = "Ghi chú tối đa 1000 ký tự"))]
    pub notes: Option<String>,
}

fn comma_separated_uuids<'de, D>(d: D) -> Result<Vec<Uuid>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw = String::deserialize(d)?;
    raw.split(',')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(|p| Uuid::parse_str(p).map_err(serde::de::Error::custom))
        .collect()
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct MarketLotCodeRequest {
    pub market_lot_code: Option<String>,
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct CoaNameSuggestionQuery {
    pub item_id: Uuid,
    pub vendor_id: Option<Uuid>,
}

#[derive(Debug, Serialize)]
pub struct CoaNameSuggestionResponse {
    pub coa_name: Option<String>,
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct CreateVendorLotRequest {
    pub item_id: Uuid,
    pub vendor_id: Option<Uuid>,
    #[validate(length(max = 100, message = "Số lô NCC tối đa 100 ký tự"))]
    pub vendor_lot_code: String,
    #[validate(length(max = 255, message = "Tên trên COA tối đa 255 ký tự"))]
    pub coa_name: Option<String>,
    #[validate(length(max = 255, message = "Tên nhà sản xuất tối đa 255 ký tự"))]
    pub manufacturer: Option<String>,
    #[validate(length(max = 100, message = "Xuất xứ tối đa 100 ký tự"))]
    pub origin: Option<String>,
    pub mfg_date: Option<PartialDate>,
    pub expiry_date: Option<PartialDate>,
    #[validate(length(max = 2000, message = "Ghi chú tối đa 2000 ký tự"))]
    pub notes: Option<String>,
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct UpdateVendorLotRequest {
    #[validate(length(max = 100, message = "Số lô NCC tối đa 100 ký tự"))]
    pub vendor_lot_code: Option<String>,
    #[validate(length(max = 255, message = "Tên trên COA tối đa 255 ký tự"))]
    pub coa_name: Option<String>,
    #[validate(length(max = 255, message = "Tên nhà sản xuất tối đa 255 ký tự"))]
    pub manufacturer: Option<String>,
    #[validate(length(max = 100, message = "Xuất xứ tối đa 100 ký tự"))]
    pub origin: Option<String>,
    #[serde(default, deserialize_with = "nullable")]
    pub mfg_date: Option<Option<PartialDate>>,
    #[serde(default, deserialize_with = "nullable")]
    pub expiry_date: Option<Option<PartialDate>>,
    #[validate(length(max = 2000, message = "Ghi chú tối đa 2000 ký tự"))]
    pub notes: Option<String>,
}

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct CancelStockDocRequest {
    #[validate(length(max = 500, message = "Lý do huỷ tối đa 500 ký tự"))]
    pub reason: String,
}

#[derive(Debug, Serialize)]
pub struct StockBinResponse {
    pub id: Uuid,
    pub code: String,
    pub name: String,
    pub bin_type: BinType,
    pub zone: ParentResponse,
    pub location: ParentResponse,
    pub is_usable: bool,
}

impl From<StockBinRef> for StockBinResponse {
    fn from(b: StockBinRef) -> Self {
        Self {
            id: b.id,
            code: b.code,
            name: b.name,
            bin_type: b.bin_type,
            zone: b.zone.into(),
            location: b.location.into(),
            is_usable: b.is_usable,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct LotSummaryResponse {
    pub id: Uuid,
    pub lot_code: String,
    pub status: LotStatus,
    pub vendor_lot_code: Option<String>,
    pub expiry_date: Option<PartialDate>,
    pub is_expired: bool,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub received_at: DateTime<Utc>,
}

impl From<LotSummary> for LotSummaryResponse {
    fn from(l: LotSummary) -> Self {
        Self {
            id: l.id,
            lot_code: l.lot_code,
            status: l.status,
            vendor_lot_code: l.vendor_lot_code,
            expiry_date: l.expiry,
            is_expired: l.is_expired,
            received_at: l.received_at,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct BalanceResponse {
    pub item: ItemRefResponse,
    pub lot: LotSummaryResponse,
    pub bin: StockBinResponse,
    pub qty_base: Decimal,
    pub reserved_qty_base: Decimal,
    pub available_qty_base: Decimal,
    pub unit_cost_vnd: Decimal,
    pub value_vnd: Decimal,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub updated_at: DateTime<Utc>,
}

impl From<BalanceRecord> for BalanceResponse {
    fn from(b: BalanceRecord) -> Self {
        Self {
            item: b.item.into(),
            lot: b.lot.into(),
            bin: b.bin.into(),
            qty_base: b.qty_base.normalize(),
            reserved_qty_base: b.reserved_qty_base.normalize(),
            available_qty_base: (b.qty_base - b.reserved_qty_base).normalize(),
            unit_cost_vnd: b.unit_cost_vnd.normalize(),
            value_vnd: b.value_vnd.normalize(),
            updated_at: b.updated_at,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct StockDocResponse {
    pub kind: StockDocKind,
    pub id: Uuid,
    pub number: String,
    pub production_order_id: Option<Uuid>,
}

impl From<StockDocRef> for StockDocResponse {
    fn from(d: StockDocRef) -> Self {
        Self {
            kind: d.kind,
            id: d.id,
            number: d.number,
            production_order_id: d.production_order_id,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct MovementResponse {
    pub id: Uuid,
    pub movement_type: MovementType,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub movement_at: DateTime<Utc>,
    pub item: ItemRefResponse,
    pub lot: LotSummaryResponse,
    pub bin: StockBinResponse,
    pub qty_base: Decimal,
    pub unit_cost_vnd: Decimal,
    pub value_vnd: Decimal,
    pub document: StockDocResponse,
    pub reverses_movement_id: Option<Uuid>,
    pub created_by: UserRefResponse,
    pub notes: Option<String>,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub created_at: DateTime<Utc>,
}

impl From<MovementRecord> for MovementResponse {
    fn from(m: MovementRecord) -> Self {
        Self {
            id: m.id,
            movement_type: m.movement_type,
            movement_at: m.movement_at,
            item: m.item.into(),
            lot: m.lot.into(),
            bin: m.bin.into(),
            qty_base: m.qty_base.normalize(),
            unit_cost_vnd: m.unit_cost_vnd.normalize(),
            value_vnd: m.value_vnd.normalize(),
            document: m.document.into(),
            reverses_movement_id: m.reverses_movement_id,
            created_by: m.created_by.into(),
            notes: m.notes,
            created_at: m.created_at,
        }
    }
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct StockTotalsResponse {
    pub opening_qty: Decimal,
    pub opening_value: Decimal,
    pub in_qty: Decimal,
    pub in_value: Decimal,
    pub out_qty: Decimal,
    pub out_value: Decimal,
    pub adjust_value: Decimal,
    pub closing_qty: Decimal,
    pub closing_value: Decimal,
}

impl From<StockTotals> for StockTotalsResponse {
    fn from(t: StockTotals) -> Self {
        Self {
            opening_qty: t.opening_qty,
            opening_value: t.opening_value,
            in_qty: t.in_qty,
            in_value: t.in_value,
            out_qty: t.out_qty,
            out_value: t.out_value,
            adjust_value: t.adjust_value,
            closing_qty: t.closing_qty,
            closing_value: t.closing_value,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct StockCardEntryResponse {
    #[serde(flatten)]
    pub movement: MovementResponse,
    pub in_qty: Decimal,
    pub out_qty: Decimal,
    pub in_value: Decimal,
    pub out_value: Decimal,
    pub adjust_value: Decimal,
    pub balance_qty: Decimal,
    pub balance_value: Decimal,
}

impl From<StockCardEntry> for StockCardEntryResponse {
    fn from(e: StockCardEntry) -> Self {
        Self {
            movement: e.movement.into(),
            in_qty: e.in_qty,
            out_qty: e.out_qty,
            in_value: e.in_value,
            out_value: e.out_value,
            adjust_value: e.adjust_value,
            balance_qty: e.balance_qty,
            balance_value: e.balance_value,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct StockCardResponse {
    pub item: ItemRefResponse,
    pub from: NaiveDate,
    pub to: NaiveDate,
    pub totals: StockTotalsResponse,
    pub entries: Page<StockCardEntryResponse>,
}

impl StockCardResponse {
    pub fn new(card: StockCard, from: NaiveDate, to: NaiveDate, page: PageRequest) -> Self {
        Self {
            item: card.item.into(),
            from,
            to,
            totals: card.totals.into(),
            entries: Page::new(
                card.entries.into_iter().map(Into::into).collect(),
                page,
                card.entry_count,
            ),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct StockSummaryRowResponse {
    pub item: ItemRefResponse,
    #[serde(flatten)]
    pub totals: StockTotalsResponse,
}

impl From<StockSummaryRow> for StockSummaryRowResponse {
    fn from(r: StockSummaryRow) -> Self {
        Self {
            item: r.item.into(),
            totals: r.totals.into(),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct VendorLotRefResponse {
    pub id: Uuid,
    pub vendor_lot_code: String,
    pub vendor: Option<VendorRefResponse>,
    pub manufacturer: Option<String>,
    pub origin: Option<String>,
    pub mfg_date: Option<PartialDate>,
    pub expiry_date: Option<PartialDate>,
    pub has_coa: bool,
}

impl From<VendorLotRef> for VendorLotRefResponse {
    fn from(v: VendorLotRef) -> Self {
        Self {
            id: v.id,
            vendor_lot_code: v.vendor_lot_code,
            vendor: v.vendor.map(Into::into),
            manufacturer: v.manufacturer,
            origin: v.origin,
            mfg_date: v.mfg,
            expiry_date: v.expiry,
            has_coa: v.has_coa,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct LotResponse {
    pub id: Uuid,
    pub lot_code: String,
    pub item: ItemRefResponse,
    pub vendor_lot: Option<VendorLotRefResponse>,
    pub status: LotStatus,
    pub unit_cost_vnd: Decimal,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub received_at: DateTime<Utc>,
    #[serde(serialize_with = "serialize_opt_dt_to_3millis")]
    pub released_at: Option<DateTime<Utc>>,
    pub released_by: Option<UserRefResponse>,
    #[serde(serialize_with = "serialize_opt_dt_to_3millis")]
    pub rejected_at: Option<DateTime<Utc>>,
    pub rejected_by: Option<UserRefResponse>,
    pub qc_notes: Option<String>,
    pub retest_date: Option<NaiveDate>,
    pub mfg_date: Option<NaiveDate>,
    pub expiry_date: Option<PartialDate>,
    pub is_expired: bool,
    pub expiry_extended: bool,
    pub production_order_id: Option<Uuid>,
    pub market_lot_code: Option<String>,
    pub qty_base: Decimal,
    pub source: Option<StockDocResponse>,
    pub release_basis: Option<ReleaseBasis>,
    pub missing_coa: bool,
    pub test_status: Option<LotTestStatus>,
    pub open_expired_input: bool,
    pub sale_blocked: bool,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub created_at: DateTime<Utc>,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub updated_at: DateTime<Utc>,
}

impl From<LotRecord> for LotResponse {
    fn from(l: LotRecord) -> Self {
        Self {
            id: l.id,
            lot_code: l.lot_code,
            item: l.item.into(),
            vendor_lot: l.vendor_lot.map(Into::into),
            status: l.status,
            unit_cost_vnd: l.unit_cost_vnd.normalize(),
            received_at: l.received_at,
            released_at: l.released_at,
            released_by: l.released_by.map(Into::into),
            rejected_at: l.rejected_at,
            rejected_by: l.rejected_by.map(Into::into),
            qc_notes: l.qc_notes,
            retest_date: l.retest_date,
            mfg_date: l.mfg_date,
            expiry_date: l.expiry,
            is_expired: l.is_expired,
            expiry_extended: l.expiry_extended,
            production_order_id: l.production_order_id,
            market_lot_code: l.market_lot_code,
            qty_base: l.qty_base.normalize(),
            source: l.source.map(Into::into),
            release_basis: l.release_basis,
            missing_coa: l.missing_coa,
            test_status: l.test_status,
            open_expired_input: l.open_expired_input,
            sale_blocked: l.sale_blocked,
            created_at: l.created_at,
            updated_at: l.updated_at,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct LotBalanceResponse {
    pub bin: StockBinResponse,
    pub qty_base: Decimal,
    pub value_vnd: Decimal,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub updated_at: DateTime<Utc>,
}

impl From<LotBalance> for LotBalanceResponse {
    fn from(b: LotBalance) -> Self {
        Self {
            bin: b.bin.into(),
            qty_base: b.qty_base.normalize(),
            value_vnd: b.value_vnd.normalize(),
            updated_at: b.updated_at,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct LotStatusEventResponse {
    pub id: Uuid,
    pub from_status: Option<LotStatus>,
    pub to_status: LotStatus,
    pub notes: Option<String>,
    pub created_by: Option<UserRefResponse>,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub created_at: DateTime<Utc>,
}

impl From<LotStatusEvent> for LotStatusEventResponse {
    fn from(e: LotStatusEvent) -> Self {
        Self {
            id: e.id,
            from_status: e.from_status,
            to_status: e.to_status,
            notes: e.notes,
            created_by: e.created_by.map(Into::into),
            created_at: e.created_at,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct LotDetailResponse {
    #[serde(flatten)]
    pub lot: LotResponse,
    pub balances: Vec<LotBalanceResponse>,
    pub qc_events: Vec<LotStatusEventResponse>,
    pub reevaluations: Vec<LotReevaluationResponse>,
    pub tests: Vec<LotTestResponse>,
}

impl From<LotDetail> for LotDetailResponse {
    fn from(d: LotDetail) -> Self {
        Self {
            lot: d.lot.into(),
            balances: d.balances.into_iter().map(Into::into).collect(),
            qc_events: d.qc_events.into_iter().map(Into::into).collect(),
            reevaluations: d.reevaluations.into_iter().map(Into::into).collect(),
            tests: d.tests.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct LotTestResponse {
    pub id: Uuid,
    pub result: ReevaluationResult,
    pub lab_name: Option<String>,
    pub report_no: Option<String>,
    pub tested_on: NaiveDate,
    pub file: CoaResponse,
    pub notes: Option<String>,
    pub created_by: UserRefResponse,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub created_at: DateTime<Utc>,
}

impl From<LotTest> for LotTestResponse {
    fn from(t: LotTest) -> Self {
        Self {
            id: t.id,
            result: t.result,
            lab_name: t.lab_name,
            report_no: t.report_no,
            tested_on: t.tested_on,
            file: t.file.into(),
            notes: t.notes,
            created_by: t.created_by.into(),
            created_at: t.created_at,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct LotReevaluationResponse {
    pub id: Uuid,
    pub method: ReevaluationMethod,
    pub lab_name: Option<String>,
    pub report_no: Option<String>,
    pub tested_on: NaiveDate,
    pub result: ReevaluationResult,
    pub old_expiry_date: Option<NaiveDate>,
    pub new_expiry_date: Option<NaiveDate>,
    pub new_retest_date: Option<NaiveDate>,
    pub file: CoaResponse,
    pub notes: Option<String>,
    pub created_by: UserRefResponse,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub created_at: DateTime<Utc>,
}

impl From<LotReevaluation> for LotReevaluationResponse {
    fn from(r: LotReevaluation) -> Self {
        Self {
            id: r.id,
            method: r.method,
            lab_name: r.lab_name,
            report_no: r.report_no,
            tested_on: r.tested_on,
            result: r.result,
            old_expiry_date: r.old_expiry_date,
            new_expiry_date: r.new_expiry_date,
            new_retest_date: r.new_retest_date,
            file: r.file.into(),
            notes: r.notes,
            created_by: r.created_by.into(),
            created_at: r.created_at,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct CoaResponse {
    pub file_id: Uuid,
    pub original_name: String,
    pub mime_type: String,
    pub size: i64,
    pub uploaded_by: UserRefResponse,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub uploaded_at: DateTime<Utc>,
}

impl From<CoaFile> for CoaResponse {
    fn from(c: CoaFile) -> Self {
        Self {
            file_id: c.file_id,
            original_name: c.original_name,
            mime_type: c.mime_type,
            size: c.size,
            uploaded_by: c.uploaded_by.into(),
            uploaded_at: c.uploaded_at,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct VendorLotResponse {
    pub id: Uuid,
    pub item: ItemRefResponse,
    pub vendor: Option<VendorRefResponse>,
    pub vendor_lot_code: String,
    pub coa_name: Option<String>,
    pub manufacturer: Option<String>,
    pub origin: Option<String>,
    pub mfg_date: Option<PartialDate>,
    pub expiry_date: Option<PartialDate>,
    pub is_expired: bool,
    pub coa: Option<CoaResponse>,
    pub notes: Option<String>,
    pub lot_count: u64,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub created_at: DateTime<Utc>,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub updated_at: DateTime<Utc>,
}

impl From<VendorLotRecord> for VendorLotResponse {
    fn from(v: VendorLotRecord) -> Self {
        Self {
            id: v.id,
            item: v.item.into(),
            vendor: v.vendor.map(Into::into),
            vendor_lot_code: v.vendor_lot_code,
            coa_name: v.coa_name,
            manufacturer: v.manufacturer,
            origin: v.origin,
            mfg_date: v.mfg,
            expiry_date: v.expiry,
            is_expired: v.is_expired,
            coa: v.coa.map(Into::into),
            notes: v.notes,
            lot_count: v.lot_count,
            created_at: v.created_at,
            updated_at: v.updated_at,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vendor_lot_request_takes_month_or_day_dates() {
        let req: CreateVendorLotRequest = serde_json::from_value(serde_json::json!({
            "item_id": Uuid::nil(),
            "vendor_lot_code": "A123",
            "mfg_date": "2026-05",
            "expiry_date": "2028-05-31",
        }))
        .unwrap();
        assert_eq!(req.mfg_date.unwrap().to_string(), "2026-05");
        assert_eq!(req.expiry_date.unwrap().to_string(), "2028-05-31");
        assert!(req.vendor_id.is_none());

        let bad = serde_json::from_value::<CreateVendorLotRequest>(serde_json::json!({
            "item_id": Uuid::nil(), "vendor_lot_code": "A", "expiry_date": "05/2028",
        }));
        assert!(bad.is_err());
    }

    #[test]
    fn patch_distinguishes_absent_and_null() {
        let req: UpdateVendorLotRequest =
            serde_json::from_value(serde_json::json!({ "expiry_date": null })).unwrap();
        assert_eq!(req.expiry_date, Some(None));
        assert_eq!(req.mfg_date, None);

        let lot: UpdateLotRequest =
            serde_json::from_value(serde_json::json!({ "vendor_lot_id": null })).unwrap();
        assert_eq!(lot.vendor_lot_id, Some(None));
        let lot: UpdateLotRequest = serde_json::from_value(serde_json::json!({})).unwrap();
        assert_eq!(lot.vendor_lot_id, None);
        assert!(
            serde_json::from_value::<UpdateLotRequest>(serde_json::json!({ "status": "RELEASED" }))
                .is_err()
        );
    }

    #[test]
    fn balance_query_defaults_to_fefo_order() {
        let q: BalanceListQuery = serde_json::from_value(serde_json::json!({})).unwrap();
        let (filter, page) = q.into_filter();
        assert_eq!(
            filter.sort,
            [
                SortKey::new(BalanceSort::ItemCode, SortOrder::Asc),
                SortKey::new(BalanceSort::ExpiryDate, SortOrder::Asc),
                SortKey::new(BalanceSort::ReceivedAt, SortOrder::Asc),
            ]
        );
        assert!(!filter.include_zero);
        assert_eq!((page.page, page.page_size), (1, 20));
    }
}
