//! Số chứng từ theo tháng: `{loại}{YYMM}-{seq}`, vd `PO2611-0001` (seq tối thiểu 4 chữ số).

use sqlx::{Postgres, Transaction};

/// Tăng bộ đếm `(doc_type, tháng hiện tại theo giờ Việt Nam)` và trả số chứng từ mới.
///
/// Gọi trong transaction tạo chứng từ: dòng bộ đếm bị khoá tới khi commit (các chứng từ cùng
/// loại trong tháng tạo tuần tự), rollback thì số được trả lại — không có khoảng trống do lỗi.
/// `doc_type` khớp CHECK `chk_document_number_counters_doc_type` (2–10 chữ hoa).
pub async fn next_document_number(
    tx: &mut Transaction<'_, Postgres>,
    doc_type: &str,
) -> Result<String, sqlx::Error> {
    let (period, seq): (String, i32) = sqlx::query_as(
        "INSERT INTO document_number_counters (doc_type, period, last_seq) \
         VALUES ($1, to_char(now() AT TIME ZONE 'Asia/Ho_Chi_Minh', 'YYMM'), 1) \
         ON CONFLICT (doc_type, period) \
         DO UPDATE SET last_seq = document_number_counters.last_seq + 1 \
         RETURNING period, last_seq",
    )
    .bind(doc_type)
    .fetch_one(&mut **tx)
    .await?;
    Ok(format_number(doc_type, &period, seq))
}

fn format_number(doc_type: &str, period: &str, seq: i32) -> String {
    format!("{doc_type}{period}-{seq:04}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn number_pads_sequence_to_four_digits() {
        assert_eq!(format_number("PO", "2611", 1), "PO2611-0001");
        assert_eq!(format_number("GR", "2701", 9999), "GR2701-9999");
        assert_eq!(format_number("PO", "2611", 10000), "PO2611-10000");
    }
}
