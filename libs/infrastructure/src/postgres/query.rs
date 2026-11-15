//! Tiện ích dựng câu truy vấn.

/// Escape ký tự đặc biệt của `LIKE`/`ILIKE` (`\`, `%`, `_`) để tìm đúng chuỗi người dùng nhập.
/// Dùng kèm `ESCAPE '\'` trong SQL.
pub fn escape_like(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if matches!(c, '\\' | '%' | '_') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Mẫu "chứa chuỗi" cho `ILIKE $1 ESCAPE '\'`.
pub fn contains_pattern(q: &str) -> String {
    format!("%{}%", escape_like(q))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_wildcards() {
        assert_eq!(escape_like("50%_off\\x"), "50\\%\\_off\\\\x");
        assert_eq!(contains_pattern("ab"), "%ab%");
        assert_eq!(escape_like("Nguyễn"), "Nguyễn");
    }
}
