//! Truy vết lô (`GET /lots/{id}/trace`) + lịch sử lô (`GET /lots/{id}/movements`).
//!
//! Kết quả truy vết là đồ thị phẳng: `lots` (lô gốc đứng đầu, `depth` = 0), `orders` (lệnh sản
//! xuất), `links` (lô vào → lệnh → lô ra). erp-web tự dựng cây từ `links`. Không có giá trị tiền.
//! - Ngược (`backward`): mỗi lô có `receipt` (nguồn phiếu nhập mua; lô tồn đầu kỳ / tự sản xuất:
//!   xem `source`); `distributions` / `balances` = null.
//! - Xuôi (`forward`): mỗi lô có `distributions` (đã xuất ra ngoài) + `balances` (tồn còn lại);
//!   `receipt` = null.

use chrono::{DateTime, NaiveDate, Utc};
use domain::entities::{
    lot_trace::{
        LotTrace, MarketLotDetail, MarketLotSummary, ReceiptOrigin, TraceBalance, TraceDirection,
        TraceDistribution, TraceLink, TraceLot, TracePoRef,
    },
    stock::{LotStatus, PartialDate},
    stock_issue::IssueType,
};
use domain::{pagination::PageRequest, repositories::stock::MarketLotFilter};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use validator::Validate;

use crate::dto::{
    auth::serialize_dt_to_3millis,
    pagination::{normalize_search, page_request},
    production::ProductionOrderResponse,
    purchasing::{ItemRefResponse, VendorRefResponse},
    stock::{StockBinResponse, StockDocResponse, VendorLotRefResponse},
};

/// `GET /lots/{id}/trace?direction=backward|forward`
#[derive(Debug, Deserialize, Validate)]
pub struct LotTraceQuery {
    pub direction: TraceDirection,
}

/// `GET /lots/{id}/movements?page=&page_size=`
#[derive(Debug, Deserialize, Validate)]
pub struct LotMovementsQuery {
    #[validate(range(min = 1, max = 10000, message = "Số trang phải từ 1 đến 10000"))]
    pub page: Option<u32>,
    #[validate(range(min = 1, max = 100, message = "Số dòng mỗi trang phải từ 1 đến 100"))]
    pub page_size: Option<u32>,
}

#[derive(Debug, Serialize)]
pub struct TracePoResponse {
    pub id: Uuid,
    pub po_number: String,
}

impl From<TracePoRef> for TracePoResponse {
    fn from(p: TracePoRef) -> Self {
        Self {
            id: p.id,
            po_number: p.po_number,
        }
    }
}

/// Nguồn phiếu nhập mua (số phiếu: `source` của lô). File hoá đơn tải qua
/// `GET /goods-receipts/{id}/invoice-file`, COA qua `GET /vendor-lots/{id}/coa`.
#[derive(Debug, Serialize)]
pub struct ReceiptOriginResponse {
    pub vendor: Option<VendorRefResponse>,
    pub seller_name: Option<String>,
    pub invoice_no: Option<String>,
    pub invoice_date: Option<NaiveDate>,
    pub has_invoice_file: bool,
    pub purchase_order: Option<TracePoResponse>,
}

impl From<ReceiptOrigin> for ReceiptOriginResponse {
    fn from(o: ReceiptOrigin) -> Self {
        Self {
            vendor: o.vendor.map(Into::into),
            seller_name: o.seller_name,
            invoice_no: o.invoice_no,
            invoice_date: o.invoice_date,
            has_invoice_file: o.has_invoice_file,
            purchase_order: o.purchase_order.map(Into::into),
        }
    }
}

/// Đã xuất ra ngoài (bán / trả NCC / huỷ / lấy mẫu), trừ phần đã huỷ phiếu.
#[derive(Debug, Serialize)]
pub struct TraceDistributionResponse {
    pub issue: StockDocResponse,
    pub issue_type: IssueType,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub issued_at: DateTime<Utc>,
    pub vendor: Option<VendorRefResponse>,
    pub counterparty: Option<String>,
    pub qty_base: Decimal,
}

impl From<TraceDistribution> for TraceDistributionResponse {
    fn from(d: TraceDistribution) -> Self {
        Self {
            issue: d.issue.into(),
            issue_type: d.issue_type,
            issued_at: d.issued_at,
            vendor: d.vendor.map(Into::into),
            counterparty: d.counterparty,
            qty_base: d.qty_base.normalize(),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct TraceBalanceResponse {
    pub bin: StockBinResponse,
    pub qty_base: Decimal,
    /// Phần đang giữ cho lệnh sản xuất.
    pub reserved_qty_base: Decimal,
}

impl From<TraceBalance> for TraceBalanceResponse {
    fn from(b: TraceBalance) -> Self {
        Self {
            bin: b.bin.into(),
            qty_base: b.qty_base.normalize(),
            reserved_qty_base: b.reserved_qty_base.normalize(),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct TraceLotResponse {
    pub id: Uuid,
    pub lot_code: String,
    /// 0 = lô gốc; tăng dần theo số lệnh sản xuất đi qua.
    pub depth: u32,
    pub item: ItemRefResponse,
    pub vendor_lot: Option<VendorLotRefResponse>,
    pub status: LotStatus,
    /// NSX của lô tự sản xuất (lô mua về: xem `vendor_lot`).
    pub mfg_date: Option<NaiveDate>,
    pub expiry_date: Option<PartialDate>,
    pub is_expired: bool,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub received_at: DateTime<Utc>,
    /// Tổng tồn hiện tại mọi vị trí.
    pub qty_base: Decimal,
    /// Chứng từ tạo ra lô (phiếu nhập / tồn đầu kỳ / nhập thành phẩm).
    pub source: Option<StockDocResponse>,
    /// Lệnh sản xuất ra lô (lô tự sản xuất).
    pub production_order_id: Option<Uuid>,
    /// Số lô thị trường (lô tự sản xuất).
    pub market_lot_code: Option<String>,
    pub receipt: Option<ReceiptOriginResponse>,
    pub distributions: Option<Vec<TraceDistributionResponse>>,
    pub balances: Option<Vec<TraceBalanceResponse>>,
}

impl TraceLotResponse {
    /// `outflows`: trả `distributions` + `balances` (chiều xuôi, hoặc lô gốc của số lô thị trường).
    fn new(t: TraceLot, outflows: bool) -> Self {
        let l = t.lot;
        Self {
            id: l.id,
            lot_code: l.lot_code,
            depth: t.depth,
            item: l.item.into(),
            vendor_lot: l.vendor_lot.map(Into::into),
            status: l.status,
            mfg_date: l.mfg_date,
            expiry_date: l.expiry,
            is_expired: l.is_expired,
            received_at: l.received_at,
            qty_base: l.qty_base.normalize(),
            source: l.source.map(Into::into),
            production_order_id: t.production_order_id,
            market_lot_code: l.market_lot_code,
            receipt: t.receipt.map(Into::into),
            distributions: outflows.then(|| t.distributions.into_iter().map(Into::into).collect()),
            balances: outflows.then(|| t.balances.into_iter().map(Into::into).collect()),
        }
    }
}

/// Lô vào → lệnh → lô ra (lệnh chưa hoàn thành: `output_lot_id` = null). `qty_base` = lượng
/// tiêu hao ròng (xuất − trả) theo đơn vị chính của lô vào.
#[derive(Debug, Serialize)]
pub struct TraceLinkResponse {
    pub input_lot_id: Uuid,
    pub production_order_id: Uuid,
    pub output_lot_id: Option<Uuid>,
    pub qty_base: Decimal,
}

impl From<TraceLink> for TraceLinkResponse {
    fn from(l: TraceLink) -> Self {
        Self {
            input_lot_id: l.input_lot_id,
            production_order_id: l.order_id,
            output_lot_id: l.output_lot_id,
            qty_base: l.qty_base.normalize(),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct LotTraceResponse {
    pub direction: TraceDirection,
    pub lots: Vec<TraceLotResponse>,
    pub production_orders: Vec<ProductionOrderResponse>,
    pub links: Vec<TraceLinkResponse>,
    /// `true` = quá 10 cấp hoặc 1.000 lô, kết quả đã bị cắt.
    pub truncated: bool,
}

impl From<LotTrace> for LotTraceResponse {
    fn from(t: LotTrace) -> Self {
        let direction = t.direction;
        Self {
            direction,
            lots: t
                .lots
                .into_iter()
                .map(|l| TraceLotResponse::new(l, direction == TraceDirection::Forward))
                .collect(),
            production_orders: t.orders.into_iter().map(Into::into).collect(),
            links: t.links.into_iter().map(Into::into).collect(),
            truncated: t.truncated,
        }
    }
}

/// `GET /market-lots?page=&page_size=&q=&item_id=&from=&to=` (`from` / `to`: ngày sản xuất).
#[derive(Debug, Deserialize, Validate)]
pub struct MarketLotListQuery {
    #[validate(range(min = 1, max = 10000, message = "Số trang phải từ 1 đến 10000"))]
    pub page: Option<u32>,
    #[validate(range(min = 1, max = 100, message = "Số dòng mỗi trang phải từ 1 đến 100"))]
    pub page_size: Option<u32>,
    /// Tìm trong số lô thị trường, mã / tên hàng.
    #[validate(length(max = 100, message = "Từ khoá tìm kiếm tối đa 100 ký tự"))]
    pub q: Option<String>,
    pub item_id: Option<Uuid>,
    pub from: Option<NaiveDate>,
    pub to: Option<NaiveDate>,
}

impl MarketLotListQuery {
    pub fn into_filter(self) -> (MarketLotFilter, PageRequest) {
        (
            MarketLotFilter {
                q: normalize_search(self.q),
                item_id: self.item_id,
                from: self.from,
                to: self.to,
            },
            page_request(self.page, self.page_size),
        )
    }
}

/// `GET /market-lots/{code}?item_id=`
#[derive(Debug, Deserialize, Validate)]
pub struct MarketLotQuery {
    pub item_id: Option<Uuid>,
}

#[derive(Debug, Serialize)]
pub struct MarketLotSummaryResponse {
    pub market_lot_code: String,
    pub item: ItemRefResponse,
    /// Số lô nội bộ (mẻ).
    pub batch_count: i64,
    pub produced_qty_base: Decimal,
    pub on_hand_qty_base: Decimal,
    pub sold_qty_base: Decimal,
    pub first_mfg_date: Option<NaiveDate>,
    pub last_mfg_date: Option<NaiveDate>,
}

impl From<MarketLotSummary> for MarketLotSummaryResponse {
    fn from(s: MarketLotSummary) -> Self {
        Self {
            market_lot_code: s.market_lot_code,
            item: s.item.into(),
            batch_count: s.batch_count,
            produced_qty_base: s.produced_qty_base,
            on_hand_qty_base: s.on_hand_qty_base,
            sold_qty_base: s.sold_qty_base,
            first_mfg_date: s.first_mfg_date,
            last_mfg_date: s.last_mfg_date,
        }
    }
}

/// Chi tiết số lô thị trường: `trace` = truy ngược từ mọi lô dùng số này. Lô gốc (`depth` = 0)
/// = các mẻ, có `distributions` (đã xuất ra ngoài) + `balances` (tồn); lô sâu hơn: null.
#[derive(Debug, Serialize)]
pub struct MarketLotDetailResponse {
    pub market_lot_code: String,
    /// Một dòng mỗi mặt hàng dùng số này.
    pub summaries: Vec<MarketLotSummaryResponse>,
    pub trace: LotTraceResponse,
}

impl MarketLotDetailResponse {
    pub fn new(code: String, d: MarketLotDetail) -> Self {
        let t = d.trace;
        Self {
            market_lot_code: code,
            summaries: d.summaries.into_iter().map(Into::into).collect(),
            trace: LotTraceResponse {
                direction: t.direction,
                lots: t
                    .lots
                    .into_iter()
                    .map(|l| {
                        let root = l.depth == 0;
                        TraceLotResponse::new(l, root)
                    })
                    .collect(),
                production_orders: t.orders.into_iter().map(Into::into).collect(),
                links: t.links.into_iter().map(Into::into).collect(),
                truncated: t.truncated,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;
    use domain::entities::{
        item::{ItemRef, ItemType},
        stock::{LotRecord, StockBinRef, StockDocKind, StockDocRef},
        warehouse::{BinType, ParentRef},
    };
    use serde_json::json;

    use super::*;

    fn lot() -> LotRecord {
        let at = Utc.with_ymd_and_hms(2026, 12, 3, 1, 0, 0).unwrap();
        LotRecord {
            id: Uuid::from_u128(1),
            lot_code: "TP-1".into(),
            item: ItemRef {
                id: Uuid::from_u128(2),
                code: "FG".into(),
                name: "Kem".into(),
                item_type: ItemType::FinishedGood,
                base_uom_code: "PCS".into(),
                is_active: true,
            },
            vendor_lot: None,
            status: LotStatus::Released,
            unit_cost_vnd: Decimal::new(12345, 0),
            received_at: at,
            released_at: Some(at),
            released_by: None,
            rejected_at: None,
            rejected_by: None,
            qc_notes: None,
            retest_date: None,
            mfg_date: NaiveDate::from_ymd_opt(2026, 12, 3),
            expiry: None,
            is_expired: false,
            expiry_extended: false,
            production_order_id: Some(Uuid::from_u128(4)),
            market_lot_code: None,
            qty_base: Decimal::new(700, 1),
            source: Some(StockDocRef {
                kind: StockDocKind::ProductionReceipt,
                id: Uuid::from_u128(3),
                number: "PR2612-0001".into(),
            }),
            created_at: at,
            updated_at: at,
        }
    }

    fn bin() -> StockBinRef {
        let parent = ParentRef {
            id: Uuid::from_u128(9),
            code: "K1".into(),
            name: "K1".into(),
            is_active: true,
        };
        StockBinRef {
            id: Uuid::from_u128(8),
            code: "FP".into(),
            name: "FP".into(),
            bin_type: BinType::Preservation,
            zone: parent.clone(),
            location: parent,
            is_usable: true,
        }
    }

    fn trace(direction: TraceDirection) -> LotTrace {
        LotTrace {
            direction,
            lots: vec![TraceLot {
                lot: lot(),
                depth: 0,
                production_order_id: Some(Uuid::from_u128(5)),
                receipt: None,
                distributions: vec![TraceDistribution {
                    issue: StockDocRef {
                        kind: StockDocKind::Issue,
                        id: Uuid::from_u128(6),
                        number: "GI2612-0003".into(),
                    },
                    issue_type: IssueType::Sale,
                    issued_at: Utc.with_ymd_and_hms(2026, 12, 3, 2, 0, 0).unwrap(),
                    vendor: None,
                    counterparty: Some("Đại lý A".into()),
                    qty_base: Decimal::new(3000, 2),
                }],
                balances: vec![TraceBalance {
                    bin: bin(),
                    qty_base: Decimal::new(700, 1),
                    reserved_qty_base: Decimal::ZERO,
                }],
            }],
            orders: vec![],
            links: vec![TraceLink {
                input_lot_id: Uuid::from_u128(7),
                order_id: Uuid::from_u128(5),
                output_lot_id: Some(Uuid::from_u128(1)),
                qty_base: Decimal::new(5000, 3),
            }],
            truncated: false,
        }
    }

    #[test]
    fn forward_has_distributions_and_no_money() {
        let v =
            serde_json::to_value(LotTraceResponse::from(trace(TraceDirection::Forward))).unwrap();
        assert_eq!(v["direction"], "forward");
        let lot = &v["lots"][0];
        assert_eq!(lot["lot_code"], "TP-1");
        assert_eq!(lot["qty_base"], "70");
        assert!(lot.get("unit_cost_vnd").is_none());
        assert_eq!(lot["receipt"], serde_json::Value::Null);
        assert_eq!(lot["distributions"][0]["issue_type"], "SALE");
        assert_eq!(lot["distributions"][0]["qty_base"], "30");
        assert_eq!(
            lot["distributions"][0]["issued_at"],
            "2026-12-03T02:00:00.000Z"
        );
        assert_eq!(lot["balances"][0]["bin"]["code"], "FP");
        assert_eq!(
            v["links"][0],
            json!({
                "input_lot_id": Uuid::from_u128(7),
                "production_order_id": Uuid::from_u128(5),
                "output_lot_id": Uuid::from_u128(1),
                "qty_base": "5",
            })
        );
        assert_eq!(v["truncated"], false);
    }

    #[test]
    fn backward_hides_forward_only_fields() {
        let v =
            serde_json::to_value(LotTraceResponse::from(trace(TraceDirection::Backward))).unwrap();
        assert_eq!(v["direction"], "backward");
        let lot = &v["lots"][0];
        assert_eq!(lot["distributions"], serde_json::Value::Null);
        assert_eq!(lot["balances"], serde_json::Value::Null);
        assert_eq!(lot["source"]["kind"], "PRODUCTION_RECEIPT");
    }

    #[test]
    fn direction_is_lowercase_and_required() {
        let q: LotTraceQuery = serde_json::from_value(json!({"direction": "backward"})).unwrap();
        assert_eq!(q.direction, TraceDirection::Backward);
        assert!(serde_json::from_value::<LotTraceQuery>(json!({"direction": "BACKWARD"})).is_err());
        assert!(serde_json::from_value::<LotTraceQuery>(json!({})).is_err());
    }
}
