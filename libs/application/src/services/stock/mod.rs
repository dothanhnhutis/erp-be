//! Kho: tra cứu tồn / sổ kho / thẻ kho / nhập – xuất – tồn, lô nội bộ (kèm QC), lô NCC + COA,
//! chứng từ kho (tồn đầu kỳ, phiếu nhập, chuyển kho, xuất kho, điều chỉnh, kiểm kê).

pub mod adjustment;
pub mod alert;
pub mod count;
pub mod issue;
pub mod lot;
pub mod lot_reevaluation;
pub mod opening;
pub mod package;
pub mod period;
pub mod query;
pub mod receipt;
pub mod transfer;
pub mod vendor_lot;

use chrono::{FixedOffset, NaiveDate, Utc};
use domain::entities::stock::{StockDocStatus, StockShortfall};

use crate::errors::AppError;

pub const DATE_RANGE_INVALID: &str = "Ngày bắt đầu phải trước hoặc bằng ngày kết thúc";
pub const LOT_NOT_FOUND: &str = "Không tìm thấy lô";
pub const VENDOR_LOT_NOT_FOUND: &str = "Không tìm thấy lô NCC";
pub const CANCEL_REASON_REQUIRED: &str = "Vui lòng nhập lý do huỷ (tối đa 500 ký tự)";

/// Số chỗ thiếu tồn / vị trí liệt kê tối đa trong một thông báo lỗi.
const MAX_LISTED: usize = 10;

/// `from` ≤ `to` (khi có cả hai).
pub(crate) fn check_date_range(
    from: Option<NaiveDate>,
    to: Option<NaiveDate>,
) -> Result<(), AppError> {
    match (from, to) {
        (Some(from), Some(to)) if from > to => Err(AppError::Validation(DATE_RANGE_INVALID.into())),
        _ => Ok(()),
    }
}

/// Hôm nay theo giờ Việt Nam (UTC+7, không có giờ mùa hè).
pub(crate) fn today_vn() -> NaiveDate {
    let vn = FixedOffset::east_opt(7 * 3600).expect("UTC+7 hợp lệ");
    Utc::now().with_timezone(&vn).date_naive()
}

pub(crate) fn doc_status_label(status: StockDocStatus) -> &'static str {
    match status {
        StockDocStatus::Draft => "nháp",
        StockDocStatus::Posted => "đã ghi sổ",
        StockDocStatus::Cancelled => "đã huỷ",
    }
}

/// `"a, b, c và 3 chỗ khác"` (tối đa [`MAX_LISTED`] mục).
pub(crate) fn listed(items: Vec<String>) -> String {
    let more = items.len().saturating_sub(MAX_LISTED);
    let mut text = items
        .into_iter()
        .take(MAX_LISTED)
        .collect::<Vec<_>>()
        .join("; ");
    if more > 0 {
        text.push_str(&format!(" và {more} chỗ khác"));
    }
    text
}

/// `"GLY lô L1 tại K1/NL/A01: cần 100, còn 80; …"`.
fn shortfall_list(short: &[StockShortfall]) -> String {
    listed(
        short
            .iter()
            .map(|s| {
                format!(
                    "{} lô {} tại {}: cần {}, còn {}",
                    s.item_code, s.lot_code, s.bin_path, s.needed_qty_base, s.available_qty_base
                )
            })
            .collect(),
    )
}

/// 409: hàng đã xuất / chuyển bớt nên không đảo được bút toán.
pub(crate) fn shortfall_error(action: &str, short: &[StockShortfall]) -> AppError {
    AppError::Conflict(format!(
        "Không {action} được vì hàng đã xuất / chuyển bớt — {}",
        shortfall_list(short)
    ))
}

/// 409: ghi sổ chứng từ xuất / chuyển mà vị trí không đủ tồn.
pub(crate) fn not_enough_stock_error(short: &[StockShortfall]) -> AppError {
    AppError::Conflict(format!(
        "Không đủ tồn để ghi sổ — {}",
        shortfall_list(short)
    ))
}

/// 409: vị trí nằm trong phiếu kiểm kê đang đếm.
pub(crate) fn bins_counting_error(action: &str, bins: Vec<String>) -> AppError {
    AppError::Conflict(format!(
        "Không {action} được vì vị trí đang kiểm kê: {}",
        listed(bins)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_lists_are_truncated() {
        let bins = (1..=12).map(|i| format!("K1/NL/A{i:02}")).collect();
        let AppError::Conflict(m) = bins_counting_error("huỷ phiếu", bins) else {
            panic!("cần 409");
        };
        assert!(m.starts_with("Không huỷ phiếu được vì vị trí đang kiểm kê: K1/NL/A01; "));
        assert!(m.contains("K1/NL/A10 và 2 chỗ khác"), "{m}");
        assert!(!m.contains("A11"), "{m}");
    }
}
