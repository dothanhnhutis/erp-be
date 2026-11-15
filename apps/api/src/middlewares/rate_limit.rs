//! Giới hạn tần suất cho toàn `/api` (đếm trong Redis, dùng chung mọi instance API).
//!
//! - Có access token hợp lệ (Bearer hoặc cookie) → đếm theo user: `rl:req:u:{user_id}`,
//!   `RATE_LIMIT_USER_PER_MIN`. Cả văn phòng dùng chung IP không chặn lẫn nhau.
//! - Không có token / token sai / hết hạn → đếm theo IP: `rl:req:ip:{ip}`,
//!   `RATE_LIMIT_ANON_PER_MIN`.
//!
//! Chỉ verify chữ ký JWT (không gọi DB). Chạy TRƯỚC `require_auth` và trước giới hạn riêng
//! của route ([`super::route_limit`]) → request bị chặn không tốn query DB. Redis lỗi → cho qua.
//!
//! Header `X-RateLimit-Limit / -Remaining / -Reset` (Reset = số giây còn lại) được ghi ở ĐÂY,
//! một chỗ duy nhất: bucket chặt nhất giữa bucket chung và [`RateInfo`] mà giới hạn route
//! để lại trong extensions của response.

use std::net::SocketAddr;

use application::{errors::AppError, security::tokens::verify_access};
use axum::{
    extract::{ConnectInfo, Request, State},
    http::{HeaderMap, HeaderName, HeaderValue},
    middleware::Next,
    response::{IntoResponse, Response},
};
use axum_extra::extract::CookieJar;
use domain::cache::{RateCount, RateKey, RateLimiter};

use crate::{
    errors::ApiError,
    helpers::{
        client_ip::client_ip,
        token::{bearer_token, cookie_token},
    },
    state::AppState,
};

const WINDOW_SECS: u64 = 60;

pub const LIMIT_HEADER: HeaderName = HeaderName::from_static("x-ratelimit-limit");
pub const REMAINING_HEADER: HeaderName = HeaderName::from_static("x-ratelimit-remaining");
pub const RESET_HEADER: HeaderName = HeaderName::from_static("x-ratelimit-reset");

/// Trạng thái một bucket sau khi đếm request hiện tại — nguồn cho header `X-RateLimit-*`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RateInfo {
    pub limit: u64,
    pub remaining: u64,
    /// Số giây tới khi cửa sổ hết (cùng đơn vị với `Retry-After`).
    pub reset_secs: u64,
}

impl RateInfo {
    fn of(limit: u64, count: RateCount) -> Self {
        Self {
            limit,
            remaining: limit.saturating_sub(count.count),
            reset_secs: count.ttl_secs,
        }
    }

    /// Bucket chặt hơn: còn ít lượt hơn; bằng nhau → bucket hết hạn muộn hơn.
    pub fn tighter(self, other: Self) -> Self {
        if (other.remaining, std::cmp::Reverse(other.reset_secs))
            < (self.remaining, std::cmp::Reverse(self.reset_secs))
        {
            other
        } else {
            self
        }
    }
}

/// Từ các bucket vừa đếm `(ngưỡng, bộ đếm)`: bucket nào vượt ngưỡng → `retry_after`
/// (TTL lớn nhất trong các bucket đang chặn); kèm bucket chặt nhất để ghi header.
pub fn decide(buckets: &[(u64, RateCount)]) -> (Option<u64>, Option<RateInfo>) {
    let retry_after = buckets
        .iter()
        .filter(|(limit, c)| c.count > *limit)
        .map(|(_, c)| c.ttl_secs.max(1))
        .max();
    let info = buckets
        .iter()
        .map(|(limit, c)| RateInfo::of(*limit, *c))
        .reduce(RateInfo::tighter);
    (retry_after, info)
}

pub fn apply_headers(headers: &mut HeaderMap, info: &RateInfo) {
    headers.insert(LIMIT_HEADER, HeaderValue::from(info.limit));
    headers.insert(REMAINING_HEADER, HeaderValue::from(info.remaining));
    headers.insert(RESET_HEADER, HeaderValue::from(info.reset_secs));
}

/// "N giây" khi dưới 2 phút, ngược lại "N phút" (làm tròn lên).
pub fn human_wait(secs: u64) -> String {
    if secs < 120 {
        format!("{secs} giây")
    } else {
        format!("{} phút", secs.div_ceil(60))
    }
}

/// 429 + `Retry-After`; `info` đi kèm trong extensions để middleware chung ghi header.
pub fn too_many(message: String, retry_after_secs: u64, info: Option<RateInfo>) -> Response {
    let mut res = ApiError::Domain(AppError::TooManyRequests {
        message,
        retry_after_secs,
    })
    .into_response();
    if let Some(info) = info {
        res.extensions_mut().insert(info);
    }
    res
}

/// Gộp `info` vào `RateInfo` đã có trong extensions của response (giữ bucket chặt hơn).
pub fn merge_into(res: &mut Response, info: RateInfo) {
    let merged = match res.extensions().get::<RateInfo>() {
        Some(existing) => existing.tighter(info),
        None => info,
    };
    res.extensions_mut().insert(merged);
}

pub async fn rate_limit(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    req: Request,
    next: Next,
) -> Response {
    let config = &state.config;
    let headers = req.headers();
    let jar = CookieJar::from_headers(headers);
    let user_id = bearer_token(headers)
        .or_else(|| cookie_token(&jar, &config.access_token_name))
        .and_then(|token| verify_access(&config.jwt_dec, &token).ok())
        .map(|claims| claims.sub);

    let (key, limit) = match user_id {
        Some(id) => (format!("rl:req:u:{id}"), config.rate_limit_user_per_min),
        None => (
            format!(
                "rl:req:ip:{}",
                client_ip(headers, peer, &config.trusted_proxies)
            ),
            config.rate_limit_anon_per_min,
        ),
    };

    let own = if limit == 0 {
        None
    } else {
        match state
            .rate_limiter
            .hit(&[RateKey {
                key,
                window_secs: WINDOW_SECS,
            }])
            .await
        {
            Ok(counts) => {
                let buckets: Vec<(u64, RateCount)> =
                    counts.first().map(|c| (u64::from(limit), *c)).into_iter().collect();
                let (retry_after, info) = decide(&buckets);
                if let Some(secs) = retry_after {
                    let mut res = too_many(
                        format!(
                            "Bạn gửi quá nhiều yêu cầu, vui lòng thử lại sau {}",
                            human_wait(secs)
                        ),
                        secs,
                        info,
                    );
                    if let Some(info) = info {
                        apply_headers(res.headers_mut(), &info);
                    }
                    return res;
                }
                info
            }
            Err(e) => {
                tracing::warn!("rate limit: không đếm được, cho qua: {e}");
                None
            }
        }
    };

    let mut res = next.run(req).await;
    if let Some(info) = own {
        merge_into(&mut res, info);
    }
    if let Some(info) = res.extensions().get::<RateInfo>().copied() {
        apply_headers(res.headers_mut(), &info);
    }
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    fn count(count: u64, ttl_secs: u64) -> RateCount {
        RateCount { count, ttl_secs }
    }

    #[test]
    fn decide_under_limit_reports_remaining() {
        let (retry, info) = decide(&[(5, count(1, 900))]);
        assert_eq!(retry, None);
        assert_eq!(
            info,
            Some(RateInfo {
                limit: 5,
                remaining: 4,
                reset_secs: 900
            })
        );
    }

    #[test]
    fn decide_blocks_with_largest_ttl_of_exceeded_buckets() {
        // Bucket 15 phút vượt (6 > 5), bucket ngày vượt (21 > 20), bucket thứ ba chưa vượt.
        let (retry, info) = decide(&[
            (5, count(6, 800)),
            (20, count(21, 86_000)),
            (100, count(3, 59)),
        ]);
        assert_eq!(retry, Some(86_000));
        // Header: remaining không âm; hai bucket cùng 0 lượt → bucket hết hạn muộn hơn.
        assert_eq!(
            info,
            Some(RateInfo {
                limit: 20,
                remaining: 0,
                reset_secs: 86_000
            })
        );

        let (retry, _) = decide(&[(5, count(6, 800)), (20, count(6, 86_000))]);
        assert_eq!(retry, Some(800));
    }

    #[test]
    fn decide_exactly_at_limit_is_allowed() {
        let (retry, info) = decide(&[(5, count(5, 10))]);
        assert_eq!(retry, None);
        assert_eq!(info.unwrap().remaining, 0);
        assert_eq!(decide(&[]), (None, None));
    }

    #[test]
    fn tighter_prefers_fewer_remaining_then_later_reset() {
        let general = RateInfo {
            limit: 120,
            remaining: 119,
            reset_secs: 60,
        };
        let route = RateInfo {
            limit: 5,
            remaining: 4,
            reset_secs: 900,
        };
        assert_eq!(general.tighter(route), route);
        assert_eq!(route.tighter(general), route);

        let soon = RateInfo {
            limit: 5,
            remaining: 0,
            reset_secs: 10,
        };
        let late = RateInfo {
            limit: 20,
            remaining: 0,
            reset_secs: 5000,
        };
        assert_eq!(soon.tighter(late), late);
        assert_eq!(late.tighter(soon), late);
    }

    #[test]
    fn headers_are_numeric() {
        let mut h = HeaderMap::new();
        apply_headers(
            &mut h,
            &RateInfo {
                limit: 5,
                remaining: 0,
                reset_secs: 899,
            },
        );
        assert_eq!(h["x-ratelimit-limit"], "5");
        assert_eq!(h["x-ratelimit-remaining"], "0");
        assert_eq!(h["x-ratelimit-reset"], "899");
    }

    #[test]
    fn human_wait_switches_to_minutes() {
        assert_eq!(human_wait(59), "59 giây");
        assert_eq!(human_wait(119), "119 giây");
        assert_eq!(human_wait(900), "15 phút");
        assert_eq!(human_wait(901), "16 phút");
        assert_eq!(human_wait(86_400), "1440 phút");
    }

    #[test]
    fn merge_keeps_tighter_bucket() {
        let mut res = Response::new(axum::body::Body::empty());
        let route = RateInfo {
            limit: 5,
            remaining: 2,
            reset_secs: 700,
        };
        merge_into(&mut res, route);
        merge_into(
            &mut res,
            RateInfo {
                limit: 120,
                remaining: 100,
                reset_secs: 30,
            },
        );
        assert_eq!(res.extensions().get::<RateInfo>(), Some(&route));
    }
}
