//! Phiếu kiểm kê (`stock_counts`) + dòng (`stock_count_lines`).
//!
//! - Trạng thái: DRAFT → COUNTING (chụp tồn sổ, khoá các vị trí trong phạm vi) → POSTED, hoặc
//!   huỷ khi đang đếm (mở khoá) / sau khi ghi sổ (bút toán đảo).
//! - Phạm vi: cả kho, một khu vực, hoặc một vị trí. Khi đang đếm, mọi chứng từ khác chạm vào vị
//!   trí trong phạm vi bị từ chối → tồn sổ đã chụp không bị sai.
//! - Ghi sổ khi mọi dòng đã đếm: dòng lệch sinh bút toán `ADJUSTMENT` = đếm − sổ.
//! - Đếm mù: người không có quyền ghi sổ kiểm kê không thấy tồn sổ và chênh lệch.

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    entities::{
        item::ItemRef,
        purchase_order::UserRef,
        stock::{LotSummary, StockBinRef},
        warehouse::ParentRef,
    },
    errors::DomainError,
};

/// Trạng thái phiếu kiểm kê (khớp CHECK `chk_stock_counts_status`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum CountStatus {
    Draft,
    /// Đã chụp tồn sổ, vị trí trong phạm vi bị khoá.
    Counting,
    Posted,
    Cancelled,
}

impl CountStatus {
    pub const ALL: [CountStatus; 4] = [
        CountStatus::Draft,
        CountStatus::Counting,
        CountStatus::Posted,
        CountStatus::Cancelled,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            CountStatus::Draft => "DRAFT",
            CountStatus::Counting => "COUNTING",
            CountStatus::Posted => "POSTED",
            CountStatus::Cancelled => "CANCELLED",
        }
    }
}

impl std::str::FromStr for CountStatus {
    type Err = DomainError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        CountStatus::ALL
            .into_iter()
            .find(|t| t.as_str() == s)
            .ok_or_else(|| DomainError::InvalidCountStatus(s.to_owned()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockCountRecord {
    pub id: Uuid,
    /// Vd `SC2612-0001`.
    pub count_number: String,
    pub location: ParentRef,
    /// `None` = cả kho.
    pub zone: Option<ParentRef>,
    /// `None` = cả khu vực / kho.
    pub bin: Option<ParentRef>,
    pub status: CountStatus,
    pub started_at: Option<DateTime<Utc>>,
    pub started_by: Option<UserRef>,
    pub notes: Option<String>,
    pub line_count: u64,
    /// Số dòng đã nhập số đếm.
    pub counted_line_count: u64,
    pub created_by: UserRef,
    pub posted_by: Option<UserRef>,
    pub posted_at: Option<DateTime<Utc>>,
    pub cancelled_by: Option<UserRef>,
    pub cancelled_at: Option<DateTime<Utc>>,
    pub cancel_reason: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockCountLineRecord {
    pub id: Uuid,
    pub count_id: Uuid,
    pub line_no: i32,
    pub item: ItemRef,
    pub lot: LotSummary,
    pub bin: StockBinRef,
    /// Tồn sổ chụp lúc bắt đầu đếm (lô tìm thấy ngoài danh sách: tồn lúc thêm dòng, thường 0).
    pub system_qty_base: Decimal,
    /// `None` = chưa đếm.
    pub counted_qty_base: Option<Decimal>,
    /// Đếm − sổ (`None` khi chưa đếm).
    pub diff_qty_base: Option<Decimal>,
    pub counted_at: Option<DateTime<Utc>>,
    pub counted_by: Option<UserRef>,
    pub notes: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockCountDetail {
    pub count: StockCountRecord,
    /// Theo `line_no` (lúc bắt đầu đếm: theo vị trí → mã hàng → mã lô).
    pub lines: Vec<StockCountLineRecord>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_round_trips() {
        for s in CountStatus::ALL {
            assert_eq!(s.as_str().parse::<CountStatus>().unwrap(), s);
        }
        assert!("OPEN".parse::<CountStatus>().is_err());
    }
}
