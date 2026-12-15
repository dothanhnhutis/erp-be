use crate::entities::notification::{NotificationEntity, NotificationType};

#[derive(Debug, Clone)]
pub struct OutboxMessage {
    pub topic: &'static str,
    pub payload: String,
}

pub const STORAGE_DELETE_PUBLIC: &str = "storage.delete_public";

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DeletePublicObjectsJob {
    pub keys: Vec<String>,
}

pub const STORAGE_DELETE_PRIVATE: &str = "storage.delete_private";

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DeletePrivateObjectsJob {
    pub keys: Vec<String>,
}

pub const NOTIFICATION_CREATE: &str = "notification.create";

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CreateNotificationJob {
    pub id: uuid::Uuid,
    #[serde(rename = "type")]
    pub kind: NotificationType,
    pub entity_type: NotificationEntity,
    pub entity_id: uuid::Uuid,
    pub actor_id: Option<uuid::Uuid>,
}

impl CreateNotificationJob {
    pub fn new(
        kind: NotificationType,
        entity_type: NotificationEntity,
        entity_id: uuid::Uuid,
        actor_id: Option<uuid::Uuid>,
    ) -> Self {
        Self {
            id: uuid::Uuid::now_v7(),
            kind,
            entity_type,
            entity_id,
            actor_id,
        }
    }

    pub fn to_outbox(&self) -> Result<OutboxMessage, serde_json::Error> {
        Ok(OutboxMessage {
            topic: NOTIFICATION_CREATE,
            payload: serde_json::to_string(self)?,
        })
    }
}

pub const NOTIFICATION_RECALL: &str = "notification.recall";

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RecallNotificationsJob {
    pub entity_type: NotificationEntity,
    pub entity_id: uuid::Uuid,
}

impl RecallNotificationsJob {
    pub fn to_outbox(&self) -> Result<OutboxMessage, serde_json::Error> {
        Ok(OutboxMessage {
            topic: NOTIFICATION_RECALL,
            payload: serde_json::to_string(self)?,
        })
    }
}

pub const EMAIL_NOTIFICATION: &str = "email.notification";

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct NotificationEmailJob {
    pub notification_id: uuid::Uuid,
}

impl NotificationEmailJob {
    pub fn to_outbox(&self) -> Result<OutboxMessage, serde_json::Error> {
        Ok(OutboxMessage {
            topic: EMAIL_NOTIFICATION,
            payload: serde_json::to_string(self)?,
        })
    }
}
