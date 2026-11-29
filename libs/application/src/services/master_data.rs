//! Chuẩn hoá dữ liệu dùng chung (kho, đơn vị tính, hàng hoá, nhà cung cấp, chứng từ).
//!
//! - Mã: trim + viết hoa, chỉ chữ cái không dấu / số / `.` `_` `-`, bắt đầu bằng chữ hoặc số —
//!   khớp CHECK `chk_*_code` trong DB.
//! - Số thập phân: phải vừa cột `NUMERIC(p, s)` — Postgres làm tròn thầm phần thập phân dư nên
//!   phải chặn ở đây.

use rust_decimal::Decimal;

use crate::errors::AppError;

/// Giới hạn của một cột `NUMERIC(p, s)`: `max_scale` = s, `int_digits` = p − s.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DecimalLimit {
    pub max_scale: u32,
    pub int_digits: u32,
    /// `true` → chấp nhận 0 (vd đơn giá hàng tặng); `false` → phải > 0.
    pub allow_zero: bool,
}

/// Không âm (hoặc > 0), tối đa `max_scale` chữ số thập phân và `int_digits` chữ số phần nguyên;
/// sai → 422 với `message`. Trả về giá trị đã bỏ số 0 thừa.
pub fn check_decimal(
    value: Decimal,
    limit: DecimalLimit,
    message: &str,
) -> Result<Decimal, AppError> {
    let value = value.normalize();
    let above_min = if limit.allow_zero {
        value >= Decimal::ZERO
    } else {
        value > Decimal::ZERO
    };
    if !above_min || value.scale() > limit.max_scale || value.trunc() >= ten_pow(limit.int_digits) {
        return Err(AppError::Validation(message.into()));
    }
    Ok(value)
}

/// 10^n (n ≤ 28).
pub fn ten_pow(n: u32) -> Decimal {
    Decimal::from_i128_with_scale(10i128.pow(n), 0)
}

pub fn invalid_code_message(max_chars: usize) -> String {
    format!(
        "Mã chỉ gồm chữ cái không dấu, số và các ký tự . _ - \
         (bắt đầu bằng chữ hoặc số, tối đa {max_chars} ký tự)"
    )
}

/// Trim, viết hoa; sai định dạng hoặc dài quá `max_chars` → 422.
pub fn normalize_code(code: &str, max_chars: usize) -> Result<String, AppError> {
    let code = code.trim().to_ascii_uppercase();
    let mut chars = code.chars();
    let valid = code.len() <= max_chars
        && chars.next().is_some_and(|c| c.is_ascii_alphanumeric())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
    if !valid {
        return Err(AppError::Validation(invalid_code_message(max_chars)));
    }
    Ok(code)
}

/// Trim; rỗng hoặc quá `max_chars` ký tự → 422 với `required_message`.
pub fn normalize_name(
    name: &str,
    max_chars: usize,
    required_message: &str,
) -> Result<String, AppError> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > max_chars {
        return Err(AppError::Validation(required_message.into()));
    }
    Ok(name.to_owned())
}

/// Trim; rỗng → không có giá trị (địa chỉ, tên gọi khác...). Độ dài do DTO chặn.
pub fn normalize_optional_text(text: &str) -> Option<String> {
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_is_trimmed_uppercased_and_checked() {
        assert_eq!(normalize_code("  kho-01 ", 20).unwrap(), "KHO-01");
        assert_eq!(normalize_code("a1.b_2", 20).unwrap(), "A1.B_2");
        assert_eq!(normalize_code(&"x".repeat(40), 40).unwrap().len(), 40);
        for bad in [
            "",
            "   ",
            "-A1",
            ".A",
            "A 1",
            "KHO/01",
            "KHOĐÁ",
            &"x".repeat(21),
        ] {
            let err = normalize_code(bad, 20).unwrap_err();
            assert!(
                matches!(&err, AppError::Validation(m) if *m == invalid_code_message(20)),
                "{bad:?}: {err:?}"
            );
        }
        assert!(invalid_code_message(40).contains("tối đa 40 ký tự"));
    }

    #[test]
    fn name_is_trimmed_and_bounded_by_chars() {
        assert_eq!(
            normalize_name("  Kho chính ", 150, "x").unwrap(),
            "Kho chính"
        );
        assert!(normalize_name(&"ệ".repeat(150), 150, "x").is_ok());
        assert!(
            matches!(normalize_name("   ", 150, "Nhập tên"), Err(AppError::Validation(m)) if m == "Nhập tên")
        );
        assert!(normalize_name(&"a".repeat(151), 150, "x").is_err());
    }

    #[test]
    fn decimals_respect_scale_integer_digits_and_zero_rule() {
        use std::str::FromStr;
        let d = |s: &str| Decimal::from_str(s).unwrap();
        let qty = DecimalLimit {
            max_scale: 3,
            int_digits: 12,
            allow_zero: false,
        };
        let price = DecimalLimit {
            max_scale: 4,
            int_digits: 11,
            allow_zero: true,
        };
        assert_eq!(
            check_decimal(d("2.500"), qty, "x").unwrap().to_string(),
            "2.5"
        );
        assert!(check_decimal(d("999999999999.999"), qty, "x").is_ok());
        for bad in ["0", "-1", "1.2345", "1000000000000"] {
            assert!(
                matches!(check_decimal(d(bad), qty, "sai"), Err(AppError::Validation(m)) if m == "sai"),
                "{bad}"
            );
        }
        assert!(check_decimal(d("0"), price, "x").is_ok());
        assert!(check_decimal(d("-0.0001"), price, "x").is_err());
        assert!(check_decimal(d("99999999999.9999"), price, "x").is_ok());
        assert!(check_decimal(d("100000000000"), price, "x").is_err());
        assert_eq!(ten_pow(12), Decimal::from(1_000_000_000_000u64));
        assert_eq!(ten_pow(0), Decimal::ONE);
    }

    #[test]
    fn optional_text_blank_is_none() {
        assert_eq!(normalize_optional_text("  Q1 ").as_deref(), Some("Q1"));
        assert_eq!(normalize_optional_text("   "), None);
    }
}
