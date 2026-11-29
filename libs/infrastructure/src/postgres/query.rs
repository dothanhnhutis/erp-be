//! Tiện ích dựng câu truy vấn.

use domain::pagination::{SortKey, SortOrder};
use sqlx::{Postgres, QueryBuilder};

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

/// Ghép điều kiện lọc: điều kiện đầu mở bằng ` WHERE `, các điều kiện sau nối bằng ` AND `.
///
/// ```ignore
/// let mut cond = Where::default();
/// if let Some(s) = status { cond.next(&mut qb).push("r.status = ").push_bind(s); }
/// ```
#[derive(Debug, Default)]
pub struct Where {
    started: bool,
}

impl Where {
    pub fn next<'q>(&mut self, qb: &'q mut QueryBuilder<Postgres>) -> &'q mut QueryBuilder<Postgres> {
        let sep = if self.started { " AND " } else { " WHERE " };
        self.started = true;
        qb.push(sep)
    }
}

/// Điều kiện "một trong các cột chứa `q`": `(c1 ILIKE $n ESCAPE '\' OR c2 ILIKE $n ...)`.
/// `columns` là biểu thức SQL tĩnh, không nối chuỗi từ input.
pub fn push_contains_any(
    cond: &mut Where,
    qb: &mut QueryBuilder<Postgres>,
    columns: &[&'static str],
    q: &str,
) {
    let pattern = contains_pattern(q);
    let qb = cond.next(qb);
    qb.push("(");
    for (i, column) in columns.iter().enumerate() {
        if i > 0 {
            qb.push(" OR ");
        }
        qb.push(*column)
            .push(" ILIKE ")
            .push_bind(pattern.clone())
            .push(" ESCAPE '\\'");
    }
    qb.push(")");
}

/// ` ORDER BY c1 DIR1[ NULLS ...], c2 DIR2…, <id_col> DIR1`.
///
/// `column` ánh xạ cột → (biểu thức SQL tĩnh, hậu tố `NULLS` tĩnh hoặc `""`): không nối chuỗi
/// từ input. `id_col` cùng hướng khoá đầu → thứ tự xác định khi trùng giá trị, và giữ nguyên
/// hành vi cũ khi chỉ có một cột. Không có khoá → chỉ sắp theo `id` tăng dần.
pub fn order_by<F: Copy>(
    keys: &[SortKey<F>],
    column: impl Fn(F) -> (&'static str, &'static str),
    id_col: &'static str,
) -> String {
    let mut sql = String::from(" ORDER BY ");
    for key in keys {
        let (expr, nulls) = column(key.field);
        sql.push_str(expr);
        sql.push(' ');
        sql.push_str(key.order.as_sql());
        sql.push_str(nulls);
        sql.push_str(", ");
    }
    let id_order = keys.first().map_or(SortOrder::Asc, |k| k.order);
    sql.push_str(id_col);
    sql.push(' ');
    sql.push_str(id_order.as_sql());
    sql
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn order_by_joins_keys_and_appends_id_in_first_direction() {
        let col = |c: char| match c {
            'a' => ("lower(t.a)", " NULLS LAST"),
            _ => ("t.b", ""),
        };
        let keys = [SortKey::new('b', SortOrder::Desc), SortKey::new('a', SortOrder::Asc)];
        assert_eq!(
            order_by(&keys, col, "t.id"),
            " ORDER BY t.b DESC, lower(t.a) ASC NULLS LAST, t.id DESC"
        );
        assert_eq!(order_by::<char>(&[], col, "t.id"), " ORDER BY t.id ASC");
    }

    #[test]
    fn where_opens_with_where_then_and() {
        let mut qb = QueryBuilder::<Postgres>::new("SELECT 1 FROM t");
        let mut cond = Where::default();
        assert_eq!(qb.sql().as_str(), "SELECT 1 FROM t");
        cond.next(&mut qb).push("a = 1");
        cond.next(&mut qb).push("b = 2");
        assert_eq!(qb.sql().as_str(), "SELECT 1 FROM t WHERE a = 1 AND b = 2");
    }

    #[test]
    fn contains_any_ors_columns_inside_one_condition() {
        let mut qb = QueryBuilder::<Postgres>::new("SELECT 1 FROM t");
        let mut cond = Where::default();
        cond.next(&mut qb).push("a = 1");
        push_contains_any(&mut cond, &mut qb, &["t.code", "t.name"], "x");
        assert_eq!(
            qb.sql().as_str(),
            "SELECT 1 FROM t WHERE a = 1 AND (t.code ILIKE $1 ESCAPE '\\' OR t.name ILIKE $2 ESCAPE '\\')"
        );
    }

    #[test]
    fn escapes_wildcards() {
        assert_eq!(escape_like("50%_off\\x"), "50\\%\\_off\\\\x");
        assert_eq!(contains_pattern("ab"), "%ab%");
        assert_eq!(escape_like("Nguyễn"), "Nguyễn");
    }
}
