use std::{collections::VecDeque, convert::Infallible, sync::Arc, time::Duration};

use application::{
    dto::notification::UnreadCountResponse, errors::AppError, security::tokens::Claims,
};
use axum::response::sse::{Event, KeepAlive, Sse};
use futures_lite::{Stream, stream};
use infrastructure::messaging::notification_bus::stopped;
use tokio::{
    sync::watch,
    time::{Instant, Interval, MissedTickBehavior, interval_at},
};
use uuid::Uuid;

use super::hub::{HubEvent, Subscription};
use crate::state::AppAuthService;

pub const KEEP_ALIVE: Duration = Duration::from_secs(25);
const SESSION_CHECK_EVERY: Duration = Duration::from_secs(60);

pub struct StreamContext {
    pub initial: VecDeque<HubEvent>,
    pub subscription: Subscription,
    pub auth: Arc<AppAuthService>,
    pub claims: Claims,
    pub shutdown: watch::Receiver<bool>,
}

struct State {
    ctx: StreamContext,
    ticker: Interval,
}

pub fn sse(ctx: StreamContext) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let mut ticker = interval_at(Instant::now() + SESSION_CHECK_EVERY, SESSION_CHECK_EVERY);
    ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let events = stream::unfold(State { ctx, ticker }, |mut st| async move {
        loop {
            if let Some(event) = st.ctx.initial.pop_front() {
                return Some((Ok(to_event(event)), st));
            }
            tokio::select! {
                event = st.ctx.subscription.events.recv() => match event {
                    Some(event) => st.ctx.initial.push_back(event),
                    None => return None,
                },
                _ = st.ticker.tick() => {
                    if !session_alive(&st.ctx).await {
                        return None;
                    }
                }
                () = stopped(&mut st.ctx.shutdown) => return None,
            }
        }
    });
    Sse::new(events).keep_alive(KeepAlive::new().interval(KEEP_ALIVE))
}

async fn session_alive(ctx: &StreamContext) -> bool {
    match ctx.auth.authentication(&ctx.claims).await {
        Ok(_) => true,
        Err(AppError::Unauthorized(reason)) => {
            tracing::info!(user_id = %ctx.claims.sub, "đóng SSE thông báo: {reason}");
            false
        }
        Err(e) => {
            tracing::warn!(user_id = %ctx.claims.sub, "kiểm phiên của SSE lỗi: {e}");
            true
        }
    }
}

fn to_event(event: HubEvent) -> Event {
    let built = match event {
        HubEvent::Notification(n) => Event::default()
            .event("notification")
            .id(n.id.to_string())
            .json_data(&*n),
        HubEvent::UnreadCount(count) => Event::default()
            .event("unread_count")
            .json_data(UnreadCountResponse { count }),
        HubEvent::Resync => Ok(resync()),
    };
    built.unwrap_or_else(|e| {
        tracing::warn!("dựng sự kiện SSE lỗi: {e}");
        resync()
    })
}

fn resync() -> Event {
    Event::default()
        .event("resync")
        .id(Uuid::now_v7().to_string())
        .data("{}")
}
