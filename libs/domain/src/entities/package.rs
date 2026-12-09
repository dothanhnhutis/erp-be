//! Thùng (`packages`) + nhãn (`label_prints`).
//!
//! - Thùng chỉ để nhận diện: tồn kho vẫn theo (lô, vị trí). Lượng của thùng là danh nghĩa.
//! - Mã thùng `{lot_code}-{seq:03}`; mã vạch / QR trên nhãn chỉ chứa mã này (nhãn trạng thái QC:
//!   mã lô; nhãn vị trí: `kho/khu/vị trí`). erp-web vẽ mã vạch và in.
//! - Lần in đầu của mỗi nhãn ghi `is_reprint = false`; in lại bắt buộc có lý do.

use chrono::{DateTime, Utc};
use rust_decimal::{Decimal, RoundingStrategy};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    entities::{
        item::ItemRef,
        purchase_order::UserRef,
        stock::{LotDetail, LotStatus, PartialDate, StockBinRef},
    },
    errors::DomainError,
};

/// Số thùng tối đa của một dòng chứng từ / một lần chia lại.
pub const MAX_PACKAGES_PER_LINE: i32 = 1000;
/// Số chữ số thập phân tối đa của lượng thùng (khớp `qty_base NUMERIC(18, 6)`).
const QTY_SCALE: u32 = 6;

/// `LOT2611-0001` + 3 → `LOT2611-0001-003`.
pub fn package_code(lot_code: &str, seq_no: i32) -> String {
    format!("{lot_code}-{seq_no:03}")
}

/// Chia `qty_base` thành `count` thùng bằng nhau, thùng cuối nhận phần lẻ.
///
/// Chia theo độ chính xác của chính số lượng (100 → 33 + 33 + 34; 100,5 → 33,5 ×3), chỉ tăng
/// số chữ số thập phân khi phần chia bằng 0. `None` khi không chia được (count = 0, hoặc mỗi thùng
/// dưới 0,000001).
pub fn split_packages(qty_base: Decimal, count: u32) -> Option<Vec<Decimal>> {
    if count == 0 || qty_base <= Decimal::ZERO {
        return None;
    }
    let n = Decimal::from(count);
    let start = qty_base.normalize().scale().min(QTY_SCALE);
    let per = (start..=QTY_SCALE)
        .map(|dp| (qty_base / n).round_dp_with_strategy(dp, RoundingStrategy::ToZero))
        .find(|per| *per > Decimal::ZERO)?;
    let mut parts = vec![per.normalize(); count as usize - 1];
    parts.push((qty_base - per * (n - Decimal::ONE)).normalize());
    Some(parts)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum PackageStatus {
    Active,
    /// Huỷ cùng phiếu nhập / tồn đầu kỳ: mã không cấp lại, nhãn đã in không còn giá trị.
    Void,
}

impl PackageStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            PackageStatus::Active => "ACTIVE",
            PackageStatus::Void => "VOID",
        }
    }
}

impl std::str::FromStr for PackageStatus {
    type Err = DomainError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "ACTIVE" => Ok(PackageStatus::Active),
            "VOID" => Ok(PackageStatus::Void),
            other => Err(DomainError::InvalidPackageStatus(other.to_owned())),
        }
    }
}

/// Loại nhãn (khớp CHECK `chk_label_prints_kind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum LabelKind {
    /// Nhãn thùng: mã thùng + thông tin hàng / lô.
    Package,
    /// Nhãn trạng thái QC của lô (chờ kiểm / đạt / không đạt).
    LotStatus,
    /// Nhãn vị trí kho.
    Bin,
}

impl LabelKind {
    pub fn as_str(self) -> &'static str {
        match self {
            LabelKind::Package => "PACKAGE",
            LabelKind::LotStatus => "LOT_STATUS",
            LabelKind::Bin => "BIN",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageRecord {
    pub id: Uuid,
    pub package_code: String,
    pub lot_id: Uuid,
    pub seq_no: i32,
    /// Lượng danh nghĩa (đơn vị chính).
    pub qty_base: Decimal,
    pub status: PackageStatus,
    /// Số lần đã in nhãn thùng (mọi bản in).
    pub print_count: u64,
    pub last_printed_at: Option<DateTime<Utc>>,
    pub created_by: UserRef,
    pub voided_at: Option<DateTime<Utc>>,
    pub void_reason: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Kết quả quét mã thùng: thùng + toàn bộ thông tin lô (hàng, lô NCC, hạn, QC, tồn theo vị trí).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageScan {
    pub package: PackageRecord,
    pub lot: LotDetail,
}

/// Kết quả quét một mã bất kỳ trên nhãn (`GET /scan/{code}`), theo thứ tự thử: mã thùng, mã
/// lô, đường dẫn vị trí `kho/khu/vị trí`, mã hàng.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScanTarget {
    Package(Box<PackageScan>),
    Lot(Box<LotDetail>),
    Bin(StockBinRef),
    Item(ItemRef),
}

/// Dữ liệu in nhãn thùng.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageLabel {
    pub package_code: String,
    /// Thứ tự trong các thùng còn hiệu lực của lô, vd 3 / 10.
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
    pub mfg: Option<PartialDate>,
    pub expiry: Option<PartialDate>,
    /// Số phiếu nhập / tồn đầu kỳ tạo ra lô.
    pub source_number: Option<String>,
    pub received_at: DateTime<Utc>,
}

/// Dữ liệu in nhãn trạng thái QC của lô.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LotStatusLabel {
    pub lot_code: String,
    pub item_code: String,
    pub item_name: String,
    pub status: LotStatus,
    /// Lần đổi sang trạng thái hiện tại (hồ sơ QC).
    pub status_at: Option<DateTime<Utc>>,
    pub status_by: Option<UserRef>,
    pub vendor_lot_code: Option<String>,
    pub market_lot_code: Option<String>,
    pub expiry: Option<PartialDate>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LabelData {
    Package(PackageLabel),
    LotStatus(LotStatusLabel),
    Bin(StockBinRef),
}

/// Một nhãn vừa ghi nhật ký in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrintedLabel {
    pub print_id: Uuid,
    /// Id thùng / lô / vị trí được in.
    pub target_id: Uuid,
    pub is_reprint: bool,
    pub data: LabelData,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> Decimal {
        s.parse().unwrap()
    }

    fn split(qty: &str, n: u32) -> Vec<String> {
        split_packages(d(qty), n)
            .unwrap()
            .into_iter()
            .map(|p| p.to_string())
            .collect()
    }

    #[test]
    fn splits_at_the_precision_of_the_quantity_with_remainder_last() {
        assert_eq!(split("100", 3), ["33", "33", "34"]);
        assert_eq!(split("100.5", 3), ["33.5", "33.5", "33.5"]);
        assert_eq!(split("240", 10), ["24"; 10]);
        assert_eq!(split("50", 1), ["50"]);
        // Phần chia bằng 0 ở độ chính xác gốc → thêm chữ số thập phân.
        assert_eq!(split("2", 3), ["0.6", "0.6", "0.8"]);
        assert_eq!(split("0.000003", 3), ["0.000001"; 3]);
        for (qty, n) in [("100", 3), ("2", 3), ("15.8", 7), ("0.001", 1)] {
            let sum: Decimal = split_packages(d(qty), n).unwrap().into_iter().sum();
            assert_eq!(sum, d(qty), "{qty}/{n}");
        }
        assert_eq!(split_packages(d("0.000002"), 3), None);
        assert_eq!(split_packages(d("10"), 0), None);
        assert_eq!(split_packages(Decimal::ZERO, 2), None);
    }

    #[test]
    fn codes_are_zero_padded_and_statuses_round_trip() {
        use std::str::FromStr;
        assert_eq!(package_code("LOT2611-0001", 3), "LOT2611-0001-003");
        assert_eq!(package_code("A1", 1234), "A1-1234");
        for s in [PackageStatus::Active, PackageStatus::Void] {
            assert_eq!(PackageStatus::from_str(s.as_str()).unwrap(), s);
        }
        assert_eq!(
            serde_json::to_value(LabelKind::LotStatus).unwrap(),
            "LOT_STATUS"
        );
    }
}
