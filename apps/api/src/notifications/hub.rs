use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

use application::{dto::notification::NotificationResponse, errors::AppError};
use domain::entities::notification::NotificationEvent;
use infrastructure::messaging::notification_bus::BusSignal;
use tokio::sync::mpsc;
use uuid::Uuid;

use crate::state::NotificationSvc;

pub const MAX_STREAMS_PER_USER: usize = 5;
pub const TOO_MANY_STREAMS: &str =
    "Đã mở quá nhiều kết nối nhận thông báo; hãy đóng bớt tab ERP rồi thử lại";
const CONNECTION_BUFFER: usize = 32;

#[derive(Debug, Clone, PartialEq)]
pub enum HubEvent {
    Notification(Box<NotificationResponse>),
    UnreadCount(u64),
    Resync,
}

type Connections = HashMap<Uuid, Vec<(u64, mpsc::Sender<HubEvent>)>>;

#[derive(Default)]
struct Registry {
    conns: Mutex<Connections>,
    next_id: AtomicU64,
}

impl Registry {
    fn lock(&self) -> std::sync::MutexGuard<'_, Connections> {
        self.conns.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn users(&self) -> Vec<Uuid> {
        self.lock().keys().copied().collect()
    }

    fn has(&self, user_id: Uuid) -> bool {
        self.lock().contains_key(&user_id)
    }

    fn remove(&self, user_id: Uuid, conn_id: u64) {
        let mut conns = self.lock();
        if let Some(list) = conns.get_mut(&user_id) {
            list.retain(|(id, _)| *id != conn_id);
            if list.is_empty() {
                conns.remove(&user_id);
            }
        }
    }

    fn send(&self, user_id: Uuid, event: &HubEvent) {
        let mut conns = self.lock();
        if let Some(list) = conns.get_mut(&user_id) {
            list.retain(|(conn_id, tx)| match tx.try_send(event.clone()) {
                Ok(()) => true,
                Err(mpsc::error::TrySendError::Full(_)) => {
                    tracing::warn!(%user_id, conn_id, "kết nối SSE đọc chậm, đóng để nối lại");
                    false
                }
                Err(mpsc::error::TrySendError::Closed(_)) => false,
            });
            if list.is_empty() {
                conns.remove(&user_id);
            }
        }
    }

    fn broadcast(&self, event: &HubEvent) {
        for user_id in self.users() {
            self.send(user_id, event);
        }
    }
}

#[derive(Clone)]
pub struct NotificationHub {
    registry: Arc<Registry>,
}

pub struct Subscription {
    pub events: mpsc::Receiver<HubEvent>,
    _guard: Registration,
}

struct Registration {
    registry: Arc<Registry>,
    user_id: Uuid,
    conn_id: u64,
}

impl Drop for Registration {
    fn drop(&mut self) {
        self.registry.remove(self.user_id, self.conn_id);
    }
}

impl NotificationHub {
    pub fn start(service: Arc<NotificationSvc>, signals: mpsc::Receiver<BusSignal>) -> Self {
        let hub = Self {
            registry: Arc::default(),
        };
        tokio::spawn(dispatch(hub.registry.clone(), service, signals));
        hub
    }

    pub fn register(&self, user_id: Uuid) -> Result<Subscription, AppError> {
        let (tx, rx) = mpsc::channel(CONNECTION_BUFFER);
        let conn_id = self.registry.next_id.fetch_add(1, Ordering::Relaxed);
        {
            let mut conns = self.registry.lock();
            let list = conns.entry(user_id).or_default();
            list.retain(|(_, tx)| !tx.is_closed());
            if list.len() >= MAX_STREAMS_PER_USER {
                return Err(AppError::TooManyRequests {
                    message: TOO_MANY_STREAMS.into(),
                    retry_after_secs: 30,
                });
            }
            list.push((conn_id, tx));
        }
        Ok(Subscription {
            events: rx,
            _guard: Registration {
                registry: self.registry.clone(),
                user_id,
                conn_id,
            },
        })
    }
}

async fn dispatch(
    registry: Arc<Registry>,
    service: Arc<NotificationSvc>,
    mut signals: mpsc::Receiver<BusSignal>,
) {
    while let Some(signal) = signals.recv().await {
        match signal {
            BusSignal::Event(NotificationEvent::Created { id }) => {
                push_created(&registry, &service, id).await;
            }
            BusSignal::Event(NotificationEvent::Read { user_id }) => {
                if !registry.has(user_id) {
                    continue;
                }
                match service.unread_count_of(user_id).await {
                    Ok(count) => registry.send(user_id, &HubEvent::UnreadCount(count)),
                    Err(e) => tracing::warn!(%user_id, "đếm thông báo chưa đọc lỗi: {e}"),
                }
            }
            BusSignal::Reconnected => registry.broadcast(&HubEvent::Resync),
        }
    }
    tracing::info!("hub thông báo đã dừng");
}

async fn push_created(registry: &Registry, service: &NotificationSvc, id: Uuid) {
    let online = registry.users();
    let (notification, users) = match service.for_push(id, &online).await {
        Ok(Some(found)) => found,
        Ok(None) => return,
        Err(e) => {
            tracing::warn!(%id, "đọc thông báo để đẩy SSE lỗi: {e}");
            return;
        }
    };
    let counts: HashMap<Uuid, u64> = match service.unread_counts(&users).await {
        Ok(counts) => counts.into_iter().collect(),
        Err(e) => {
            tracing::warn!(%id, "đếm thông báo chưa đọc lỗi: {e}");
            HashMap::new()
        }
    };
    let event = HubEvent::Notification(Box::new(notification));
    for user_id in users {
        registry.send(user_id, &event);
        if let Some(count) = counts.get(&user_id) {
            registry.send(user_id, &HubEvent::UnreadCount(*count));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hub() -> NotificationHub {
        NotificationHub {
            registry: Arc::default(),
        }
    }

    #[tokio::test]
    async fn limits_streams_per_user_and_frees_slots_on_drop() {
        let hub = hub();
        let user = Uuid::now_v7();
        let mut subs: Vec<_> = (0..MAX_STREAMS_PER_USER)
            .map(|_| hub.register(user).unwrap())
            .collect();
        assert!(matches!(
            hub.register(user),
            Err(AppError::TooManyRequests { .. })
        ));
        let other = hub.register(Uuid::now_v7()).unwrap();
        subs.pop();
        let _again = hub.register(user).unwrap();
        drop(other);
        assert_eq!(hub.registry.users(), vec![user]);
    }

    #[tokio::test]
    async fn sends_to_every_tab_and_drops_slow_connections() {
        let hub = hub();
        let user = Uuid::now_v7();
        let mut a = hub.register(user).unwrap();
        let mut b = hub.register(user).unwrap();
        hub.registry.send(user, &HubEvent::UnreadCount(2));
        assert_eq!(a.events.recv().await, Some(HubEvent::UnreadCount(2)));
        assert_eq!(b.events.recv().await, Some(HubEvent::UnreadCount(2)));

        for i in 0..=CONNECTION_BUFFER as u64 {
            hub.registry.send(user, &HubEvent::UnreadCount(i));
            assert_eq!(a.events.recv().await, Some(HubEvent::UnreadCount(i)));
        }
        let mut drained = 0;
        while b.events.recv().await.is_some() {
            drained += 1;
        }
        assert_eq!(drained, CONNECTION_BUFFER);

        hub.registry.broadcast(&HubEvent::Resync);
        assert_eq!(a.events.recv().await, Some(HubEvent::Resync));
    }
}
