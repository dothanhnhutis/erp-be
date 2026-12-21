use std::net::{IpAddr, SocketAddr};

use application::authz::Actor;
use axum::{
    extract::{ConnectInfo, Request, State},
    middleware::Next,
    response::Response,
};
use domain::cache::{RateCount, RateKey, RateLimiter};
use uuid::Uuid;

use crate::{
    helpers::client_ip::client_ip,
    middlewares::rate_limit::{decide, human_wait, merge_into, too_many},
    state::AppState,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    Ip,
    User,
}

#[derive(Debug, Clone, Copy)]
pub struct Rule {
    pub scope: Scope,
    pub limit: u64,
    pub window_secs: u64,
}

#[derive(Debug)]
pub struct RoutePolicy {
    pub name: &'static str,
    pub rules: &'static [Rule],
}

pub mod policy {
    use super::{
        RoutePolicy, Rule,
        Scope::{Ip, User},
    };

    pub static FORGOT_PASSWORD: RoutePolicy = RoutePolicy {
        name: "forgot_password",
        rules: &[
            Rule {
                scope: Ip,
                limit: 5,
                window_secs: 15 * 60,
            },
            Rule {
                scope: Ip,
                limit: 20,
                window_secs: 24 * 60 * 60,
            },
        ],
    };

    pub static DELIVERY_LINK: RoutePolicy = RoutePolicy {
        name: "delivery_link",
        rules: &[Rule {
            scope: Ip,
            limit: 60,
            window_secs: 15 * 60,
        }],
    };

    pub static TOKEN_LINK: RoutePolicy = RoutePolicy {
        name: "token_link",
        rules: &[Rule {
            scope: Ip,
            limit: 30,
            window_secs: 15 * 60,
        }],
    };

    pub static AVATAR_UPLOAD: RoutePolicy = RoutePolicy {
        name: "avatar_upload",
        rules: &[Rule {
            scope: User,
            limit: 10,
            window_secs: 60 * 60,
        }],
    };

    pub static ITEM_FILE_UPLOAD: RoutePolicy = RoutePolicy {
        name: "item_file_upload",
        rules: &[Rule {
            scope: User,
            limit: 60,
            window_secs: 60 * 60,
        }],
    };

    pub static COA_UPLOAD: RoutePolicy = RoutePolicy {
        name: "coa_upload",
        rules: &[Rule {
            scope: User,
            limit: 60,
            window_secs: 60 * 60,
        }],
    };

    pub static DOSSIER_DOWNLOAD: RoutePolicy = RoutePolicy {
        name: "dossier_download",
        rules: &[Rule {
            scope: User,
            limit: 30,
            window_secs: 60 * 60,
        }],
    };

    pub static INVOICE_FILE_UPLOAD: RoutePolicy = RoutePolicy {
        name: "invoice_file_upload",
        rules: &[Rule {
            scope: User,
            limit: 60,
            window_secs: 60 * 60,
        }],
    };
}

#[derive(Clone)]
pub struct RouteLimit {
    state: AppState,
    policy: &'static RoutePolicy,
}

impl RouteLimit {
    pub fn new(state: AppState, policy: &'static RoutePolicy) -> Self {
        Self { state, policy }
    }
}

pub fn route_key(policy: &RoutePolicy, rule: &Rule, ip: IpAddr, user: Option<Uuid>) -> String {
    let who = match (rule.scope, user) {
        (Scope::User, Some(id)) => format!("u:{id}"),
        _ => format!("ip:{ip}"),
    };
    format!("rl:route:{}:{}:{who}", policy.name, rule.window_secs)
}

pub async fn route_limit(
    State(rl): State<RouteLimit>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    req: Request,
    next: Next,
) -> Response {
    let ip = client_ip(req.headers(), peer, &rl.state.config.trusted_proxies);
    let user = req.extensions().get::<Actor>().and_then(Actor::user_id);
    let keys: Vec<RateKey> = rl
        .policy
        .rules
        .iter()
        .map(|rule| RateKey {
            key: route_key(rl.policy, rule, ip, user),
            window_secs: rule.window_secs,
        })
        .collect();

    let counts = match rl.state.rate_limiter.hit(&keys).await {
        Ok(c) => c,
        Err(e) => {
            tracing::warn!(
                policy = rl.policy.name,
                "route limit: không đếm được, cho qua: {e}"
            );
            return next.run(req).await;
        }
    };
    let buckets: Vec<(u64, RateCount)> = rl
        .policy
        .rules
        .iter()
        .map(|r| r.limit)
        .zip(counts)
        .collect();

    let (retry_after, info) = decide(&buckets);
    if let Some(secs) = retry_after {
        tracing::info!(policy = rl.policy.name, %ip, retry_after_secs = secs, "route limit: chặn");
        return too_many(
            format!(
                "Bạn thao tác quá nhiều lần, vui lòng thử lại sau {}",
                human_wait(secs)
            ),
            secs,
            info,
        );
    }

    let mut res = next.run(req).await;
    if let Some(info) = info {
        merge_into(&mut res, info);
    }
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    #[test]
    fn keys_per_window_and_scope() {
        let p = &policy::FORGOT_PASSWORD;
        let keys: Vec<String> = p
            .rules
            .iter()
            .map(|r| route_key(p, r, ip("198.51.100.7"), None))
            .collect();
        assert_eq!(
            keys,
            [
                "rl:route:forgot_password:900:ip:198.51.100.7",
                "rl:route:forgot_password:86400:ip:198.51.100.7"
            ]
        );
    }

    #[test]
    fn user_scope_uses_actor_or_falls_back_to_ip() {
        static PER_USER: RoutePolicy = RoutePolicy {
            name: "demo",
            rules: &[Rule {
                scope: Scope::User,
                limit: 10,
                window_secs: 3600,
            }],
        };
        let rule = &PER_USER.rules[0];
        let id = Uuid::now_v7();
        assert_eq!(
            route_key(&PER_USER, rule, ip("1.1.1.1"), Some(id)),
            format!("rl:route:demo:3600:u:{id}")
        );
        assert_eq!(
            route_key(&PER_USER, rule, ip("1.1.1.1"), None),
            "rl:route:demo:3600:ip:1.1.1.1"
        );
        let ip_rule = &policy::TOKEN_LINK.rules[0];
        assert_eq!(
            route_key(&policy::TOKEN_LINK, ip_rule, ip("1.1.1.1"), Some(id)),
            "rl:route:token_link:900:ip:1.1.1.1"
        );
    }

    #[test]
    fn policies_have_rules_and_distinct_names() {
        let all = [
            &policy::FORGOT_PASSWORD,
            &policy::TOKEN_LINK,
            &policy::DELIVERY_LINK,
        ];
        for p in all {
            assert!(!p.rules.is_empty(), "{}", p.name);
            assert!(
                p.rules.iter().all(|r| r.limit > 0 && r.window_secs > 0),
                "{}",
                p.name
            );
        }
        let mut names: Vec<_> = all.iter().map(|p| p.name).collect();
        names.dedup();
        assert_eq!(names.len(), all.len());
    }
}
