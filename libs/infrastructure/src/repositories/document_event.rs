use std::str::FromStr;

use domain::{
    entities::{
        document_event::{DocumentAction, DocumentEventRecord, DocumentType},
        purchase_order::UserRef,
    },
    errors::DomainError,
    repositories::RepoError,
};
use sqlx::{
    PgConnection,
    types::{
        chrono::{DateTime, Utc},
        uuid::Uuid,
    },
};

use crate::persistence::error::map_sqlx_error;

type EventRow = (
    Uuid,
    String,
    Option<String>,
    Uuid,
    Option<String>,
    String,
    DateTime<Utc>,
);

pub(crate) async fn record_event(
    conn: &mut PgConnection,
    document_type: DocumentType,
    document_id: Uuid,
    action: DocumentAction,
    reason: Option<&str>,
    user_id: Uuid,
) -> Result<(), RepoError> {
    sqlx::query(
        "INSERT INTO document_events (document_type, document_id, action, reason, created_by) \
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(document_type.as_str())
    .bind(document_id)
    .bind(action.as_str())
    .bind(reason)
    .bind(user_id)
    .execute(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    Ok(())
}

pub(crate) async fn fetch_events(
    conn: &mut PgConnection,
    document_type: DocumentType,
    document_id: Uuid,
) -> Result<Vec<DocumentEventRecord>, RepoError> {
    let rows: Vec<EventRow> = sqlx::query_as(
        "SELECT e.id, e.action, e.reason, u.id, u.username, u.email, e.created_at \
         FROM document_events e JOIN users u ON u.id = e.created_by \
         WHERE e.document_type = $1 AND e.document_id = $2 \
         ORDER BY e.created_at, e.id",
    )
    .bind(document_type.as_str())
    .bind(document_id)
    .fetch_all(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    Ok(rows
        .into_iter()
        .map(|(id, action, reason, uid, username, email, created_at)| {
            Ok(DocumentEventRecord {
                id,
                action: DocumentAction::from_str(&action)?,
                reason,
                created_by: UserRef {
                    id: uid,
                    username,
                    email,
                },
                created_at,
            })
        })
        .collect::<Result<_, DomainError>>()?)
}
