//! Phiếu điều chỉnh tồn (`stock_adjustments`) + dòng (`stock_adjustment_lines`): hỏng, mất,
//! tìm thấy, hết hạn… ngoài đợt kiểm kê.
//!
//! - Trạng thái: DRAFT → POSTED → CANCELLED (huỷ = bút toán đảo).
//! - Mỗi dòng: lô + vị trí + lượng chênh theo đơn vị chính (dương = thừa / tìm thấy, âm = thiếu
//!   / hỏng). Ghi sổ `ADJUSTMENT` theo giá vốn hiện tại của lô.
//! - Chiều của lượng phải hợp lý do ([`AdjustmentReason::allows`]).

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    entities::{
        item::ItemRef,
        purchase_order::UserRef,
        stock::{LotSummary, StockBinRef, StockDocStatus},
    },
    errors::DomainError,
};

/// Lý do điều chỉnh (khớp CHECK `chk_stock_adjustments_reason_code`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum AdjustmentReason {
    /// Hỏng, vỡ: chỉ giảm.
    Damage,
    /// Mất, hao hụt: chỉ giảm.
    Loss,
    /// Tìm thấy hàng thừa: chỉ tăng.
    Found,
    /// Hết hạn, đem huỷ ngoài phiếu xuất: chỉ giảm.
    Expired,
    /// Khác: tăng hoặc giảm (ghi rõ lý do).
    Other,
}

impl AdjustmentReason {
    pub const ALL: [AdjustmentReason; 5] = [
        AdjustmentReason::Damage,
        AdjustmentReason::Loss,
        AdjustmentReason::Found,
        AdjustmentReason::Expired,
        AdjustmentReason::Other,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            AdjustmentReason::Damage => "DAMAGE",
            AdjustmentReason::Loss => "LOSS",
            AdjustmentReason::Found => "FOUND",
            AdjustmentReason::Expired => "EXPIRED",
            AdjustmentReason::Other => "OTHER",
        }
    }

    /// Lượng chênh `delta` (≠ 0) có hợp lý do không.
    pub fn allows(self, delta: Decimal) -> bool {
        match self {
            AdjustmentReason::Damage | AdjustmentReason::Loss | AdjustmentReason::Expired => {
                delta < Decimal::ZERO
            }
            AdjustmentReason::Found => delta > Decimal::ZERO,
            AdjustmentReason::Other => !delta.is_zero(),
        }
    }
}

impl std::str::FromStr for AdjustmentReason {
    type Err = DomainError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        AdjustmentReason::ALL
            .into_iter()
            .find(|t| t.as_str() == s)
            .ok_or_else(|| DomainError::InvalidAdjustmentReason(s.to_owned()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockAdjustmentRecord {
    pub id: Uuid,
    /// Vd `SA2612-0001`.
    pub adjustment_number: String,
    /// Thời điểm nghiệp vụ của các bút toán.
    pub adjusted_at: DateTime<Utc>,
    pub reason_code: AdjustmentReason,
    pub reason: Option<String>,
    pub notes: Option<String>,
    pub status: StockDocStatus,
    pub line_count: u64,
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
pub struct StockAdjustmentLineRecord {
    pub id: Uuid,
    pub adjustment_id: Uuid,
    pub line_no: i32,
    pub item: ItemRef,
    pub lot: LotSummary,
    pub bin: StockBinRef,
    /// Dương = thừa / tìm thấy, âm = thiếu / hỏng (đơn vị chính).
    pub qty_delta_base: Decimal,
    pub notes: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockAdjustmentDetail {
    pub adjustment: StockAdjustmentRecord,
    /// Theo `line_no`.
    pub lines: Vec<StockAdjustmentLineRecord>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reason_decides_direction() {
        let up: Decimal = "1.5".parse().unwrap();
        let down = -up;
        assert!(AdjustmentReason::Found.allows(up));
        assert!(!AdjustmentReason::Found.allows(down));
        for r in [
            AdjustmentReason::Damage,
            AdjustmentReason::Loss,
            AdjustmentReason::Expired,
        ] {
            assert!(r.allows(down) && !r.allows(up), "{r:?}");
        }
        assert!(AdjustmentReason::Other.allows(up) && AdjustmentReason::Other.allows(down));
        assert!(!AdjustmentReason::Other.allows(Decimal::ZERO));
        for r in AdjustmentReason::ALL {
            assert_eq!(r.as_str().parse::<AdjustmentReason>().unwrap(), r);
        }
    }
}
