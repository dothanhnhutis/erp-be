use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    str::FromStr,
    sync::LazyLock,
};

use domain::{
    entities::{
        audit_log::{
            AUDIT_TABLES, AuditAction, AuditLogDetail, AuditLogRecord, AuditTable, LabelPart,
            SYSTEM_ACTORS, audit_table,
        },
        purchase_order::UserRef,
    },
    repositories::{
        RepoError,
        audit_log::{AuditActorFilter, AuditCursor, AuditLogFilter, AuditLogRepo, AuditLogSlice},
    },
};
use serde_json::{Map, Value};
use sqlx::{
    PgPool, Postgres, QueryBuilder,
    types::{
        Json,
        chrono::{DateTime, Utc},
        uuid::Uuid,
    },
};

use crate::{persistence::error::map_sqlx_error, postgres::query::Where};

const MAX_LABEL_DEPTH: usize = 4;

const ENTRY_COLUMNS: &str = "l.id, l.table_name, l.record_id, l.action, l.changed_by, \
     l.changed_at, l.transaction_id, \
     ARRAY(SELECT jsonb_object_keys(COALESCE(l.new_data, l.old_data))) AS changed_fields, \
     CASE WHEN l.action <> 'UPDATE' THEN \
         (SELECT jsonb_object_agg(e.key, e.value) \
          FROM jsonb_each_text(COALESCE(l.new_data, l.old_data)) e \
          WHERE e.key = ANY(";

const ENTRY_COLUMNS_END: &str = ")) END AS label_data";

static LABEL_COLUMNS: LazyLock<Vec<&'static str>> = LazyLock::new(|| {
    AUDIT_TABLES
        .iter()
        .flat_map(|t| t.parts.iter().flat_map(|p| p.columns()))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
});

#[derive(Clone)]
pub struct PgAuditLogRepo {
    pool: PgPool,
}

impl PgAuditLogRepo {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

#[derive(sqlx::FromRow)]
struct EntryRow {
    id: Uuid,
    table_name: String,
    record_id: String,
    action: String,
    changed_by: String,
    changed_at: DateTime<Utc>,
    transaction_id: Option<String>,
    changed_fields: Vec<String>,
    label_data: Option<Json<Map<String, Value>>>,
}

#[derive(sqlx::FromRow)]
struct DetailRow {
    #[sqlx(flatten)]
    entry: EntryRow,
    old_data: Option<Value>,
    new_data: Option<Value>,
}

type RecordKey = (&'static str, String);

type CurrentRow = (String, String, Option<Json<Map<String, Value>>>);

type Fields = BTreeMap<String, String>;

fn text_fields(data: &Map<String, Value>) -> Fields {
    data.iter()
        .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned())))
        .collect()
}

fn key_fields(table: &AuditTable, record_id: &str) -> Fields {
    let values: Vec<&str> = match table.keys {
        [_] => vec![record_id],
        keys => record_id.splitn(keys.len(), ':').collect(),
    };
    table
        .keys
        .iter()
        .zip(values)
        .map(|(k, v)| ((*k).to_owned(), v.to_owned()))
        .collect()
}

#[derive(Default)]
struct Labels {
    records: HashMap<RecordKey, Fields>,
}

impl Labels {
    fn add(&mut self, table: &'static AuditTable, record_id: &str, logged: Option<Fields>) {
        let fields = self
            .records
            .entry((table.name, record_id.to_owned()))
            .or_insert_with(|| key_fields(table, record_id));
        fields.extend(logged.unwrap_or_default());
    }

    fn references(&self) -> Vec<(&'static AuditTable, String)> {
        let mut found = BTreeSet::new();
        for ((name, _), fields) in &self.records {
            let Some(table) = audit_table(name) else {
                continue;
            };
            for part in table.parts {
                if let LabelPart::Ref { column, table } = part
                    && let Some(id) = fields.get(*column)
                {
                    found.insert((*table, id.clone()));
                }
            }
        }
        found
            .into_iter()
            .filter(|key| !self.records.contains_key(key))
            .filter_map(|(name, id)| Some((audit_table(name)?, id)))
            .collect()
    }

    fn label(&self, name: &str, record_id: &str, depth: usize) -> Option<String> {
        let table = audit_table(name)?;
        let fields = self.records.get(&(table.name, record_id.to_owned()))?;
        let parts: Vec<String> = table
            .parts
            .iter()
            .filter_map(|part| self.part(*part, fields, depth))
            .collect();
        (!parts.is_empty()).then(|| parts.join(" · "))
    }

    fn part(&self, part: LabelPart, fields: &Fields, depth: usize) -> Option<String> {
        let value = |column: &str| fields.get(column).filter(|v| !v.is_empty());
        match part {
            LabelPart::Column(column) => value(column).cloned(),
            LabelPart::FirstOf(columns) => columns.iter().find_map(|c| value(c)).cloned(),
            LabelPart::Prefixed(prefix, column) => value(column).map(|v| format!("{prefix}{v}")),
            LabelPart::Month(column) => {
                let (year, rest) = value(column)?.split_once('-')?;
                Some(format!("{}/{year}", rest.get(..2)?))
            }
            LabelPart::Ref { column, table } if depth < MAX_LABEL_DEPTH => {
                self.label(table, value(column)?, depth + 1)
            }
            LabelPart::Ref { .. } => None,
        }
    }
}

fn push_filters(qb: &mut QueryBuilder<Postgres>, f: &AuditLogFilter, after: Option<AuditCursor>) {
    let mut cond = Where::default();
    cond.next(qb).push("l.changed_at >= ").push_bind(f.from);
    cond.next(qb).push("l.changed_at < ").push_bind(f.until);
    if let Some(after) = after {
        cond.next(qb)
            .push("l.changed_at <= ")
            .push_bind(after.changed_at);
        cond.next(qb)
            .push("(l.changed_at, l.id) < (")
            .push_bind(after.changed_at)
            .push(", ")
            .push_bind(after.id)
            .push(")");
    }
    if let Some(table_name) = &f.table_name {
        cond.next(qb)
            .push("l.table_name = ")
            .push_bind(table_name.clone());
    }
    if let Some(record_id) = &f.record_id {
        cond.next(qb)
            .push("l.record_id = ")
            .push_bind(record_id.clone());
    }
    if let Some(action) = f.action {
        cond.next(qb).push("l.action = ").push_bind(action.as_str());
    }
    match f.changed_by {
        Some(AuditActorFilter::System) => {
            cond.next(qb)
                .push("l.changed_by = ANY(")
                .push_bind(SYSTEM_ACTORS.to_vec())
                .push(")");
        }
        Some(AuditActorFilter::User(id)) => {
            cond.next(qb)
                .push("l.changed_by = ")
                .push_bind(id.to_string());
        }
        None => {}
    }
    if let Some(transaction_id) = &f.transaction_id {
        cond.next(qb)
            .push("l.transaction_id = ")
            .push_bind(transaction_id.clone());
    }
}

pub fn push_page_query(
    qb: &mut QueryBuilder<Postgres>,
    filter: &AuditLogFilter,
    after: Option<AuditCursor>,
    rows: i64,
) {
    qb.push("SELECT ")
        .push(ENTRY_COLUMNS)
        .push_bind(LABEL_COLUMNS.clone())
        .push(ENTRY_COLUMNS_END)
        .push(" FROM (SELECT * FROM audit_logs l");
    push_filters(qb, filter, after);
    qb.push(" ORDER BY l.changed_at DESC, l.id DESC LIMIT ")
        .push_bind(rows)
        .push(") l ORDER BY l.changed_at DESC, l.id DESC");
}

impl PgAuditLogRepo {
    async fn existing_tables(&self) -> Result<BTreeSet<String>, RepoError> {
        let names: Vec<&str> = AUDIT_TABLES.iter().map(|t| t.name).collect();
        let found: Vec<String> = sqlx::query_scalar(
            "SELECT c.relname::TEXT FROM pg_class c \
             WHERE c.relnamespace = 'public'::REGNAMESPACE AND c.relkind IN ('r', 'p') \
               AND c.relname = ANY($1)",
        )
        .bind(names)
        .fetch_all(&self.pool)
        .await
        .map_err(map_sqlx_error)?;
        Ok(found.into_iter().collect())
    }

    async fn load_current(
        &self,
        wanted: Vec<(&'static AuditTable, String)>,
        existing: &BTreeSet<String>,
        labels: &mut Labels,
    ) -> Result<(), RepoError> {
        let mut by_table: BTreeMap<&'static str, Vec<Uuid>> = BTreeMap::new();
        for (table, id) in wanted {
            labels.add(table, &id, None);
            let loadable =
                matches!(table.keys, ["id" | "file_id"]) && existing.contains(table.name);
            if loadable && let Ok(id) = Uuid::parse_str(&id) {
                by_table.entry(table.name).or_default().push(id);
            }
        }
        if by_table.is_empty() {
            return Ok(());
        }
        let mut qb = QueryBuilder::<Postgres>::new("");
        for (i, (name, ids)) in by_table.into_iter().enumerate() {
            let Some(table) = audit_table(name) else {
                continue;
            };
            let key = table.keys[0];
            if i > 0 {
                qb.push(" UNION ALL ");
            }
            qb.push(format!(
                "SELECT '{name}' AS table_name, t.{key}::TEXT AS record_id, \
                 (SELECT jsonb_object_agg(e.key, e.value) \
                  FROM jsonb_each_text(to_jsonb(t)) e WHERE e.key = ANY("
            ))
            .push_bind(LABEL_COLUMNS.clone())
            .push(format!(")) AS fields FROM {name} t WHERE t.{key} = ANY("))
            .push_bind(ids)
            .push(")");
        }
        let rows: Vec<CurrentRow> = qb
            .build_query_as()
            .fetch_all(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        for (name, id, fields) in rows {
            if let Some(table) = audit_table(&name) {
                labels.add(table, &id, fields.map(|f| text_fields(&f.0)));
            }
        }
        Ok(())
    }

    async fn labels(&self, rows: &[EntryRow]) -> Result<Labels, RepoError> {
        let mut labels = Labels::default();
        let mut wanted = BTreeMap::new();
        for row in rows {
            let Some(table) = audit_table(&row.table_name) else {
                continue;
            };
            labels.add(
                table,
                &row.record_id,
                row.label_data.as_ref().map(|d| text_fields(&d.0)),
            );
            wanted.insert((table.name, row.record_id.clone()), table);
        }
        if wanted.is_empty() {
            return Ok(labels);
        }
        let existing = self.existing_tables().await?;
        let mut wanted: Vec<_> = wanted
            .into_iter()
            .map(|((_, id), table)| (table, id))
            .collect();
        for _ in 0..MAX_LABEL_DEPTH {
            self.load_current(wanted, &existing, &mut labels).await?;
            wanted = labels.references();
            if wanted.is_empty() {
                break;
            }
        }
        Ok(labels)
    }

    async fn users(&self, rows: &[EntryRow]) -> Result<HashMap<Uuid, UserRef>, RepoError> {
        let ids: BTreeSet<Uuid> = rows
            .iter()
            .filter_map(|r| Uuid::parse_str(&r.changed_by).ok())
            .collect();
        if ids.is_empty() {
            return Ok(HashMap::new());
        }
        let users: Vec<(Uuid, Option<String>, String)> =
            sqlx::query_as("SELECT id, username, email FROM users WHERE id = ANY($1)")
                .bind(ids.into_iter().collect::<Vec<_>>())
                .fetch_all(&self.pool)
                .await
                .map_err(map_sqlx_error)?;
        Ok(users
            .into_iter()
            .map(|(id, username, email)| {
                (
                    id,
                    UserRef {
                        id,
                        username,
                        email,
                    },
                )
            })
            .collect())
    }

    async fn records(&self, rows: Vec<EntryRow>) -> Result<Vec<AuditLogRecord>, RepoError> {
        let labels = self.labels(&rows).await?;
        let users = self.users(&rows).await?;
        rows.into_iter()
            .map(|r| {
                let actor = Uuid::parse_str(&r.changed_by).ok();
                let mut changed_fields = r.changed_fields;
                changed_fields.sort_unstable();
                Ok(AuditLogRecord {
                    id: r.id,
                    record_label: labels.label(&r.table_name, &r.record_id, 0),
                    table_name: r.table_name,
                    record_id: r.record_id,
                    action: AuditAction::from_str(&r.action)?,
                    changed_by: actor.and_then(|id| users.get(&id).cloned()),
                    is_system: actor.is_none(),
                    changed_at: r.changed_at,
                    transaction_id: r.transaction_id,
                    changed_fields,
                })
            })
            .collect()
    }
}

impl AuditLogRepo for PgAuditLogRepo {
    async fn list(
        &self,
        filter: &AuditLogFilter,
        after: Option<AuditCursor>,
        limit: u32,
    ) -> Result<AuditLogSlice, RepoError> {
        let mut qb = QueryBuilder::<Postgres>::new("");
        push_page_query(&mut qb, filter, after, i64::from(limit) + 1);
        let mut rows: Vec<EntryRow> = qb
            .build_query_as()
            .fetch_all(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        let limit = limit as usize;
        let more = rows.len() > limit;
        rows.truncate(limit);
        let next = rows.last().filter(|_| more).map(|last| AuditCursor {
            changed_at: last.changed_at,
            id: last.id,
        });
        Ok(AuditLogSlice {
            items: self.records(rows).await?,
            next,
        })
    }

    async fn find(
        &self,
        id: Uuid,
        changed_at: DateTime<Utc>,
    ) -> Result<Option<AuditLogDetail>, RepoError> {
        let mut qb = QueryBuilder::<Postgres>::new("SELECT ");
        qb.push(ENTRY_COLUMNS)
            .push_bind(LABEL_COLUMNS.clone())
            .push(ENTRY_COLUMNS_END)
            .push(", l.old_data, l.new_data FROM audit_logs l WHERE l.id = ")
            .push_bind(id)
            .push(" AND l.changed_at = ")
            .push_bind(changed_at);
        let row: Option<DetailRow> = qb
            .build_query_as()
            .fetch_optional(&self.pool)
            .await
            .map_err(map_sqlx_error)?;
        let Some(DetailRow {
            entry,
            old_data,
            new_data,
        }) = row
        else {
            return Ok(None);
        };
        let record = self.records(vec![entry]).await?.pop();
        Ok(record.map(|record| AuditLogDetail {
            record,
            old_data,
            new_data,
        }))
    }
}
