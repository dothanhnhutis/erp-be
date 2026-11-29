//! Đồng bộ đơn vị tính chuẩn (`domain::uoms::STANDARD_UOMS`) — một bước của `sync_system`.
//!
//! - Thêm đơn vị còn thiếu với `is_system = TRUE` (trigger `trg_uoms_protect_system` khoá lại).
//! - Không ghi đè tên (admin có thể đổi) và không bật lại đơn vị admin đã tắt.
//! - Lệch với code (mã đã bị người dùng chiếm, khác nhóm / tỉ lệ) hoặc đơn vị hệ thống không còn
//!   trong code → chỉ cảnh báo, không tự sửa: đổi tỉ lệ khi đã có tồn kho làm sai số liệu.

use domain::uoms::STANDARD_UOMS;
use rust_decimal::Decimal;
use sqlx::{Postgres, Transaction};

#[derive(Debug, Default)]
pub struct UomSyncReport {
    pub created: u64,
    pub conflicting: Vec<String>,
    pub orphans: Vec<String>,
}

pub async fn sync_standard_uoms(
    tx: &mut Transaction<'_, Postgres>,
) -> Result<UomSyncReport, sqlx::Error> {
    let codes: Vec<&str> = STANDARD_UOMS.iter().map(|u| u.code).collect();
    let names: Vec<&str> = STANDARD_UOMS.iter().map(|u| u.name).collect();
    let dimensions: Vec<&str> = STANDARD_UOMS.iter().map(|u| u.dimension.as_str()).collect();
    let ratios: Vec<Decimal> = STANDARD_UOMS.iter().map(|u| u.ratio_to_anchor).collect();

    let mut report = UomSyncReport {
        created: sqlx::query(
            r#"
            INSERT INTO uoms (code, name, dimension, ratio_to_anchor, is_system)
            SELECT code, name, dimension, ratio, TRUE
            FROM UNNEST($1::text[], $2::text[], $3::text[], $4::numeric[])
                AS t(code, name, dimension, ratio)
            ON CONFLICT (code) DO NOTHING
            "#,
        )
        .bind(&codes)
        .bind(&names)
        .bind(&dimensions)
        .bind(&ratios)
        .execute(&mut **tx)
        .await?
        .rows_affected(),
        ..Default::default()
    };

    report.conflicting = sqlx::query_scalar(
        r#"
        SELECT u.code
        FROM uoms u
        JOIN UNNEST($1::text[], $2::text[], $3::numeric[]) AS t(code, dimension, ratio)
            ON t.code = u.code
        WHERE NOT u.is_system
           OR u.dimension <> t.dimension
           OR u.ratio_to_anchor IS DISTINCT FROM t.ratio
        ORDER BY u.code
        "#,
    )
    .bind(&codes)
    .bind(&dimensions)
    .bind(&ratios)
    .fetch_all(&mut **tx)
    .await?;
    for code in &report.conflicting {
        tracing::warn!(
            uom = %code,
            "mã đơn vị chuẩn đã có trong DB nhưng không phải đơn vị hệ thống hoặc khác nhóm / tỉ lệ; \
             không tự sửa — kiểm tra tay"
        );
    }

    report.orphans = sqlx::query_scalar(
        "SELECT code FROM uoms WHERE is_system AND code <> ALL($1::text[]) ORDER BY code",
    )
    .bind(&codes)
    .fetch_all(&mut **tx)
    .await?;
    for code in &report.orphans {
        tracing::warn!(
            uom = %code,
            "đơn vị hệ thống có trong DB nhưng không còn trong code; không tự xoá — dọn tay nếu chắc chắn"
        );
    }

    Ok(report)
}
