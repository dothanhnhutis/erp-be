use chrono::{DateTime, NaiveDate, Utc};
use domain::{
    entities::audit_log::{
        AuditAction, AuditLogDetail, AuditLogRecord, AuditTable, SYSTEM_ACTOR, audit_table,
    },
    repositories::audit_log::{AuditActorFilter, AuditCursor},
};
use serde::{Deserialize, Deserializer, Serialize, de};
use serde_json::{Map, Value};
use uuid::Uuid;
use validator::Validate;

use crate::dto::{auth::serialize_dt_to_3millis, purchasing::UserRefResponse};

pub const DEFAULT_AUDIT_LIMIT: u32 = 50;
pub const REDACTED: &str = "***REDACTED***";
pub const INVALID_ACTOR: &str = "changed_by phải là mã người dùng hoặc SYSTEM";
pub const INVALID_CURSOR: &str = "cursor không hợp lệ";

const SENSITIVE_WORDS: [&str; 10] = [
    "password",
    "passwd",
    "passphrase",
    "matkhau",
    "secret",
    "token",
    "hash",
    "credential",
    "privatekey",
    "apikey",
];
const SENSITIVE_SEGMENTS: [&str; 7] = ["pwd", "otp", "pin", "salt", "jwt", "cookie", "signature"];
const HARMLESS_FIELDS: [&str; 1] = ["password_changed_at"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActorParam(pub AuditActorFilter);

impl<'de> Deserialize<'de> for ActorParam {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        let raw = raw.trim();
        if raw == SYSTEM_ACTOR {
            return Ok(Self(AuditActorFilter::System));
        }
        Uuid::parse_str(raw)
            .map(|id| Self(AuditActorFilter::User(id)))
            .map_err(|_| de::Error::custom(INVALID_ACTOR))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CursorParam(pub AuditCursor);

impl CursorParam {
    pub fn parse(raw: &str) -> Option<Self> {
        let (millis, id) = raw.split_once('_')?;
        Some(Self(AuditCursor {
            changed_at: DateTime::from_timestamp_millis(millis.parse().ok()?)?,
            id: Uuid::parse_str(id).ok()?,
        }))
    }

    pub fn encode(cursor: AuditCursor) -> String {
        format!(
            "{}_{}",
            cursor.changed_at.timestamp_millis(),
            cursor.id.simple()
        )
    }
}

impl<'de> Deserialize<'de> for CursorParam {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Self::parse(&raw).ok_or_else(|| de::Error::custom(INVALID_CURSOR))
    }
}

#[derive(Debug, Default, Deserialize, Validate)]
pub struct AuditLogListQuery {
    #[validate(length(max = 100, message = "Tên bảng tối đa 100 ký tự"))]
    pub table_name: Option<String>,
    #[validate(length(max = 255, message = "Mã bản ghi tối đa 255 ký tự"))]
    pub record_id: Option<String>,
    pub action: Option<AuditAction>,
    pub changed_by: Option<ActorParam>,
    #[validate(length(max = 100, message = "Mã giao dịch tối đa 100 ký tự"))]
    pub transaction_id: Option<String>,
    pub from: Option<NaiveDate>,
    pub to: Option<NaiveDate>,
    pub cursor: Option<CursorParam>,
    #[validate(range(min = 1, max = 100, message = "Số dòng mỗi lần tải phải từ 1 đến 100"))]
    pub limit: Option<u32>,
}

#[derive(Debug, Deserialize, Validate)]
pub struct AuditLogKeyQuery {
    pub changed_at: DateTime<Utc>,
}

#[derive(Debug, Serialize)]
pub struct AuditTableResponse {
    pub table_name: &'static str,
    pub label: &'static str,
}

impl From<&'static AuditTable> for AuditTableResponse {
    fn from(t: &'static AuditTable) -> Self {
        Self {
            table_name: t.name,
            label: t.label,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct AuditLogResponse {
    pub id: Uuid,
    pub table_name: String,
    pub table_label: String,
    pub record_id: String,
    pub record_label: Option<String>,
    pub action: AuditAction,
    pub changed_by: Option<UserRefResponse>,
    pub is_system: bool,
    #[serde(serialize_with = "serialize_dt_to_3millis")]
    pub changed_at: DateTime<Utc>,
    pub transaction_id: Option<String>,
    pub changed_fields: Vec<String>,
}

impl From<AuditLogRecord> for AuditLogResponse {
    fn from(r: AuditLogRecord) -> Self {
        Self {
            id: r.id,
            table_label: audit_table(&r.table_name)
                .map_or_else(|| r.table_name.clone(), |t| t.label.to_owned()),
            table_name: r.table_name,
            record_id: r.record_id,
            record_label: r.record_label,
            action: r.action,
            changed_by: r.changed_by.map(Into::into),
            is_system: r.is_system,
            changed_at: r.changed_at,
            transaction_id: r.transaction_id,
            changed_fields: r.changed_fields,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct AuditLogPage {
    pub items: Vec<AuditLogResponse>,
    pub next_cursor: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct AuditLogDetailResponse {
    #[serde(flatten)]
    pub entry: AuditLogResponse,
    pub old_data: Option<Value>,
    pub new_data: Option<Value>,
}

impl From<AuditLogDetail> for AuditLogDetailResponse {
    fn from(d: AuditLogDetail) -> Self {
        Self {
            entry: d.record.into(),
            old_data: d.old_data.map(redact),
            new_data: d.new_data.map(redact),
        }
    }
}

pub fn is_sensitive_field(name: &str) -> bool {
    if HARMLESS_FIELDS.contains(&name) {
        return false;
    }
    let lower = name.to_lowercase();
    let compact: String = lower.chars().filter(|c| c.is_alphanumeric()).collect();
    SENSITIVE_WORDS.iter().any(|w| compact.contains(w))
        || lower
            .split(|c: char| !c.is_alphanumeric())
            .any(|segment| SENSITIVE_SEGMENTS.contains(&segment))
}

pub fn redact(value: Value) -> Value {
    match value {
        Value::Object(fields) => Value::Object(
            fields
                .into_iter()
                .map(|(name, value)| {
                    let value = if !value.is_null() && is_sensitive_field(&name) {
                        Value::String(REDACTED.to_owned())
                    } else {
                        redact(value)
                    };
                    (name, value)
                })
                .collect::<Map<_, _>>(),
        ),
        Value::Array(items) => Value::Array(items.into_iter().map(redact).collect()),
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn sensitive_names_are_found_whatever_the_spelling() {
        for name in [
            "password",
            "password_hash",
            "PasswordHash",
            "new_password",
            "token_hash",
            "refresh_token",
            "accessToken",
            "client_secret",
            "SMTP_SECRET",
            "api_key",
            "private-key",
            "content_hash",
            "mat_khau",
            "login_otp",
            "pin",
            "user_pwd",
            "credentials",
        ] {
            assert!(is_sensitive_field(name), "{name}");
        }
        for name in [
            "email",
            "password_changed_at",
            "shipping_fee",
            "opening_number",
            "notes",
            "item_id",
            "unit_price",
            "cosalted",
            "revision",
        ] {
            assert!(!is_sensitive_field(name), "{name}");
        }
    }

    #[test]
    fn redaction_reaches_nested_values_and_keeps_null() {
        let out = redact(json!({
            "email": "a@erp.vn",
            "password_hash": "$argon2id$abc",
            "refresh_token": null,
            "api_key": { "value": "lo-ra" },
            "payload": { "token": "lo-ra", "list": [{ "secret": "lo-ra", "qty": 1 }] },
        }));
        assert_eq!(
            out,
            json!({
                "email": "a@erp.vn",
                "password_hash": REDACTED,
                "refresh_token": null,
                "api_key": REDACTED,
                "payload": { "token": REDACTED, "list": [{ "secret": REDACTED, "qty": 1 }] },
            })
        );
        assert!(!out.to_string().contains("lo-ra"));
    }

    #[test]
    fn cursor_round_trips_and_rejects_garbage() {
        let cursor = AuditCursor {
            changed_at: DateTime::from_timestamp_millis(1_797_500_000_123).unwrap(),
            id: Uuid::now_v7(),
        };
        let raw = CursorParam::encode(cursor);
        assert_eq!(CursorParam::parse(&raw), Some(CursorParam(cursor)));
        for bad in ["", "123", "abc_def", "1_2", "99999999999999999999_x"] {
            assert_eq!(CursorParam::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn actor_is_a_user_id_or_system() {
        let id = Uuid::now_v7();
        let parse = |v: Value| serde_json::from_value::<ActorParam>(v);
        assert_eq!(parse(json!("SYSTEM")).unwrap().0, AuditActorFilter::System);
        assert_eq!(
            parse(json!(id.to_string().to_uppercase())).unwrap().0,
            AuditActorFilter::User(id)
        );
        assert!(parse(json!("SEEDER")).is_err());
    }
}
