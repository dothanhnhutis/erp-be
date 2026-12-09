//! Thùng (`/lots/{id}/packages`, `/packages/{code}`) + in nhãn (`/labels/print`).
//!
//! - Mã vạch / QR trên nhãn = trường `barcode`: mã thùng (nhãn thùng), mã lô (nhãn trạng thái
//!   QC), `kho/khu/vị trí` (nhãn vị trí). Không chứa URL; mọi thông tin khác tra qua API.
//! - Ngày sản xuất / hạn dùng giữ đúng độ chính xác của COA (`YYYY-MM-DD` hoặc `YYYY-MM`).

use chrono::{DateTime, Utc};
use domain::entities::{
    package::{
        LabelData, LabelKind, LotStatusLabel, PackageLabel, PackageRecord, PackageScan,
        PackageStatus, PrintedLabel, ScanTarget,
    },
    stock::{LotStatus, PartialDate},
};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use validator::Validate;

use crate::dto::{
    auth::serialize_dt_to_3millis,
    pagination::serialize_opt_dt_to_3millis,
    purchasing::{ItemRefResponse, UserRefResponse},
    stock::{LotDetailResponse, StockBinResponse},
};

// ---------------------------------------------------------------- request

/// `PUT /lots/{id}/packages`: gửi đúng MỘT trong hai — `count` (chia đều lượng đã nhận của lô)
/// hoặc `quantities` (lượng từng thùng theo đơn vị chính, tổng = lượng đã nhận). Chỉ làm được
/// trước lần in nhãn thùng đầu tiên.
#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct ReplacePackagesRequest {
    pub count: Option<i32>,
    pub quantities: Option<Vec<Decimal>>,
}

/// `POST /labels/print`. `copies` vắng → 1. `reason` bắt buộc khi có nhãn đã in trước đó.
#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct PrintLabelsRequest {
    pub kind: LabelKind,
    /// Id thùng / lô / vị trí theo `kind`; nhãn trả về đúng thứ tự này.
    pub ids: Vec<Uuid>,
    pub copies: Option<i32>,
    #[validate(length(max = 500, message = "Lý do in lại tối đa 500 ký tự"))]
    pub reason: Option<String>,
}

// ---------------------------------------------------------------- response

#[derive(Debug, Serialize)]
pub struct PackageResponse {
    pub id: Uuid,
    pub package_code: String,
    pub lot_id: Uuid,
    pub seq_no: i32,
    /// Lượng danh nghĩa (đơn vị chính).
    pub qty_base: Decimal,
    pub status: PackageStatus,
    /// Số lần đã in nhãn thùng.
    pub print_count: u64,
    #[serde(serialize_with = "serialize_opt_dt_to_3millis")]
    pub last_printed_at: Option<DateTime<Utc>>,
    pub created_by: UserRefResponse,
    #[serde(serialize_with = "serialize_opt_dt_to_3millis")]
    pub voided_at: Option<DateTime<Utc>>,
    pub void_reason: Option<String>,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub created_at: DateTime<Utc>,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub updated_at: DateTime<Utc>,
}

impl From<PackageRecord> for PackageResponse {
    fn from(p: PackageRecord) -> Self {
        Self {
            id: p.id,
            package_code: p.package_code,
            lot_id: p.lot_id,
            seq_no: p.seq_no,
            qty_base: p.qty_base.normalize(),
            status: p.status,
            print_count: p.print_count,
            last_printed_at: p.last_printed_at,
            created_by: p.created_by.into(),
            voided_at: p.voided_at,
            void_reason: p.void_reason,
            created_at: p.created_at,
            updated_at: p.updated_at,
        }
    }
}

/// `GET /packages/{code}`: thùng + lô (hàng, lô NCC, hạn, QC, tồn theo vị trí, hồ sơ QC).
#[derive(Debug, Serialize)]
pub struct PackageScanResponse {
    #[serde(flatten)]
    pub package: PackageResponse,
    pub lot: LotDetailResponse,
}

impl From<PackageScan> for PackageScanResponse {
    fn from(s: PackageScan) -> Self {
        Self {
            package: s.package.into(),
            lot: s.lot.into(),
        }
    }
}

/// `GET /scan/{code}`: `kind` = `PACKAGE` | `LOT` | `BIN` | `ITEM`; `code` = mã đã chuẩn hoá.
/// Lô (kể cả lô của thùng) kèm tồn theo vị trí.
#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ScanResponse {
    Package {
        code: String,
        package: PackageResponse,
        lot: Box<LotDetailResponse>,
    },
    Lot {
        code: String,
        lot: Box<LotDetailResponse>,
    },
    Bin {
        code: String,
        bin: StockBinResponse,
    },
    Item {
        code: String,
        item: ItemRefResponse,
    },
}

impl ScanResponse {
    pub fn new(code: String, target: ScanTarget) -> Self {
        match target {
            ScanTarget::Package(s) => {
                let s = *s;
                Self::Package {
                    code,
                    package: s.package.into(),
                    lot: Box::new(s.lot.into()),
                }
            }
            ScanTarget::Lot(lot) => Self::Lot {
                code,
                lot: Box::new((*lot).into()),
            },
            ScanTarget::Bin(bin) => Self::Bin {
                code,
                bin: bin.into(),
            },
            ScanTarget::Item(item) => Self::Item {
                code,
                item: item.into(),
            },
        }
    }
}

#[derive(Debug, Serialize)]
pub struct PackageLabelResponse {
    pub package_code: String,
    /// Thùng thứ `package_index` / `package_total` (các thùng còn hiệu lực của lô).
    pub package_index: u64,
    pub package_total: u64,
    pub qty_base: Decimal,
    pub base_uom_code: String,
    pub item_code: String,
    pub item_name: String,
    pub lot_code: String,
    pub lot_status: LotStatus,
    pub vendor_lot_code: Option<String>,
    /// Số lô thị trường (lô tự sản xuất).
    pub market_lot_code: Option<String>,
    pub manufacturer: Option<String>,
    pub mfg_date: Option<PartialDate>,
    pub expiry_date: Option<PartialDate>,
    /// Số phiếu nhập / tồn đầu kỳ.
    pub source_number: Option<String>,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub received_at: DateTime<Utc>,
}

impl From<PackageLabel> for PackageLabelResponse {
    fn from(l: PackageLabel) -> Self {
        Self {
            package_code: l.package_code,
            package_index: l.package_index,
            package_total: l.package_total,
            qty_base: l.qty_base.normalize(),
            base_uom_code: l.base_uom_code,
            item_code: l.item_code,
            item_name: l.item_name,
            lot_code: l.lot_code,
            lot_status: l.lot_status,
            vendor_lot_code: l.vendor_lot_code,
            market_lot_code: l.market_lot_code,
            manufacturer: l.manufacturer,
            mfg_date: l.mfg,
            expiry_date: l.expiry,
            source_number: l.source_number,
            received_at: l.received_at,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct LotStatusLabelResponse {
    pub lot_code: String,
    pub item_code: String,
    pub item_name: String,
    pub status: LotStatus,
    /// Lần đổi sang trạng thái hiện tại.
    #[serde(serialize_with = "serialize_opt_dt_to_3millis")]
    pub status_at: Option<DateTime<Utc>>,
    pub status_by: Option<UserRefResponse>,
    pub vendor_lot_code: Option<String>,
    pub market_lot_code: Option<String>,
    pub expiry_date: Option<PartialDate>,
}

impl From<LotStatusLabel> for LotStatusLabelResponse {
    fn from(l: LotStatusLabel) -> Self {
        Self {
            lot_code: l.lot_code,
            item_code: l.item_code,
            item_name: l.item_name,
            status: l.status,
            status_at: l.status_at,
            status_by: l.status_by.map(Into::into),
            vendor_lot_code: l.vendor_lot_code,
            market_lot_code: l.market_lot_code,
            expiry_date: l.expiry,
        }
    }
}

/// Một nhãn: đúng một trong `package` / `lot_status` / `bin` theo loại nhãn.
#[derive(Debug, Serialize)]
pub struct LabelResponse {
    /// Id dòng nhật ký in.
    pub print_id: Uuid,
    /// Id thùng / lô / vị trí.
    pub target_id: Uuid,
    pub is_reprint: bool,
    /// Nội dung mã vạch / QR.
    pub barcode: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub package: Option<PackageLabelResponse>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lot_status: Option<LotStatusLabelResponse>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bin: Option<StockBinResponse>,
}

impl From<PrintedLabel> for LabelResponse {
    fn from(p: PrintedLabel) -> Self {
        let mut out = Self {
            print_id: p.print_id,
            target_id: p.target_id,
            is_reprint: p.is_reprint,
            barcode: String::new(),
            package: None,
            lot_status: None,
            bin: None,
        };
        match p.data {
            LabelData::Package(l) => {
                out.barcode = l.package_code.clone();
                out.package = Some(l.into());
            }
            LabelData::LotStatus(l) => {
                out.barcode = l.lot_code.clone();
                out.lot_status = Some(l.into());
            }
            LabelData::Bin(b) => {
                out.barcode = format!("{}/{}/{}", b.location.code, b.zone.code, b.code);
                out.bin = Some(b.into());
            }
        }
        out
    }
}

#[derive(Debug, Serialize)]
pub struct PrintLabelsResponse {
    pub kind: LabelKind,
    /// Số bản in của mỗi nhãn.
    pub copies: i32,
    pub labels: Vec<LabelResponse>,
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn requests_parse_and_reject_unknown_fields() {
        let req: PrintLabelsRequest =
            serde_json::from_value(json!({"kind": "LOT_STATUS", "ids": [Uuid::nil()]})).unwrap();
        assert_eq!(req.kind, LabelKind::LotStatus);
        assert_eq!(req.copies, None);
        assert!(
            serde_json::from_value::<PrintLabelsRequest>(json!({"kind": "BOX", "ids": []}))
                .is_err()
        );
        assert!(
            serde_json::from_value::<ReplacePackagesRequest>(json!({"count": 2, "x": 1})).is_err()
        );
        let req: ReplacePackagesRequest =
            serde_json::from_value(json!({"quantities": ["25", 25.5]})).unwrap();
        assert_eq!(req.quantities.unwrap().len(), 2);
    }
}
