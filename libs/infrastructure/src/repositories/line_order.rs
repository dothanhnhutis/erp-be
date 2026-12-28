use domain::repositories::RepoError;
use sqlx::{AssertSqlSafe, PgConnection, types::uuid::Uuid};

use crate::persistence::error::map_sqlx_error;

pub(crate) struct LineTable {
    pub table: &'static str,
    pub parent: &'static str,
}

pub(crate) async fn apply_order(
    conn: &mut PgConnection,
    LineTable { table, parent }: LineTable,
    doc_id: Uuid,
    line_ids: &[Uuid],
) -> Result<bool, RepoError> {
    let mut current: Vec<Uuid> = sqlx::query_scalar(AssertSqlSafe(format!(
        "SELECT id FROM {table} WHERE {parent} = $1"
    )))
    .bind(doc_id)
    .fetch_all(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    let mut wanted = line_ids.to_vec();
    current.sort_unstable();
    wanted.sort_unstable();
    if current != wanted {
        return Ok(false);
    }

    sqlx::query(AssertSqlSafe(format!(
        "UPDATE {table} l SET line_no = o.line_no::int \
         FROM unnest($2::uuid[]) WITH ORDINALITY AS o(id, line_no) \
         WHERE l.{parent} = $1 AND l.id = o.id AND l.line_no <> o.line_no"
    )))
    .bind(doc_id)
    .bind(line_ids)
    .execute(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    Ok(true)
}
