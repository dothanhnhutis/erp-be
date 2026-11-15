//! Layer HTTP dùng chung: CORS và nén response. Gắn ở [`crate::router::create_routes`],
//! thứ tự từ ngoài vào: CORS → nén → (`/api`: rate limit → auth → giới hạn route → handler).
//! CORS ngoài cùng: preflight `OPTIONS` được trả lời ngay (không tính rate limit, không chạm
//! auth) và mọi response — kể cả 401/429 — đều có header CORS để frontend đọc được lỗi.

use std::time::Duration;

use axum::http::{HeaderName, HeaderValue, Method, header};
use tower_http::{
    compression::{
        CompressionLayer,
        predicate::{And, DefaultPredicate, Predicate, SizeAbove},
    },
    cors::{AllowOrigin, CorsLayer},
};

use crate::middlewares::rate_limit::{LIMIT_HEADER, REMAINING_HEADER, RESET_HEADER};

/// Response nhỏ hơn mức này không nén: lợi ích không đáng, và response chứa token
/// (login/refresh, ~500 byte) không bị nén → tránh rủi ro kiểu BREACH.
pub const MIN_COMPRESS_BYTES: u64 = 1024;

/// Preflight được trình duyệt cache trong bao lâu.
const PREFLIGHT_MAX_AGE: Duration = Duration::from_secs(3600);

/// Header mobile/desktop gửi refresh token (xem `extractors::refresh_token`).
const REFRESH_TOKEN_HEADER: HeaderName = HeaderName::from_static("x-refresh-token");

/// CORS cho đúng danh sách origin (đã kiểm tra ở `parse_cors_origins`). Rỗng → `None` (tắt CORS:
/// chỉ cùng origin gọi được, vd frontend và `/api` cùng domain qua nginx).
///
/// `allow_credentials(true)` vì web dùng cookie httpOnly → không dùng được wildcard ở bất kỳ đâu.
pub fn cors_layer(origins: &[String]) -> Option<CorsLayer> {
    let origins: Vec<HeaderValue> = origins
        .iter()
        .filter_map(|o| HeaderValue::from_str(o).ok())
        .collect();
    if origins.is_empty() {
        return None;
    }
    Some(
        CorsLayer::new()
            .allow_origin(AllowOrigin::list(origins))
            .allow_credentials(true)
            .allow_methods([
                Method::GET,
                Method::POST,
                Method::PUT,
                Method::PATCH,
                Method::DELETE,
            ])
            .allow_headers([
                header::CONTENT_TYPE,
                header::AUTHORIZATION,
                header::ACCEPT,
                REFRESH_TOKEN_HEADER,
            ])
            // Không thuộc nhóm header an toàn mặc định → phải expose thì JS mới đọc được.
            .expose_headers([
                LIMIT_HEADER,
                REMAINING_HEADER,
                RESET_HEADER,
                header::RETRY_AFTER,
            ])
            .max_age(PREFLIGHT_MAX_AGE),
    )
}

/// Nén gzip / br / zstd / deflate theo `Accept-Encoding`; bỏ qua ảnh, SSE, gRPC và response
/// dưới [`MIN_COMPRESS_BYTES`]. Tự thêm `Vary: accept-encoding`.
pub fn compression_layer() -> CompressionLayer<And<DefaultPredicate, SizeAbove>> {
    CompressionLayer::new()
        .compress_when(DefaultPredicate::new().and(SizeAbove::new(MIN_COMPRESS_BYTES)))
}

#[cfg(test)]
mod tests {
    use axum::{
        Json, Router,
        body::Body,
        http::{Request, Response, StatusCode},
        routing::get,
    };
    use serde_json::json;
    use tower::ServiceExt;

    use super::*;

    const WEB: &str = "http://localhost:3000";

    fn app() -> Router {
        let router = Router::new()
            .route(
                "/big",
                get(|| async { Json(json!({ "data": "a".repeat(2048) })) }),
            )
            .route(
                "/small",
                get(|| async { Json(json!({ "data": "a".repeat(150) })) }),
            )
            .layer(compression_layer());
        router.layer(cors_layer(&[WEB.to_owned()]).unwrap())
    }

    async fn send(req: Request<Body>) -> Response<Body> {
        app().oneshot(req).await.unwrap()
    }

    fn header<'a>(res: &'a Response<Body>, name: &str) -> Option<&'a str> {
        res.headers().get(name).and_then(|v| v.to_str().ok())
    }

    fn preflight(origin: &str) -> Request<Body> {
        Request::builder()
            .method(Method::OPTIONS)
            .uri("/big")
            .header(header::ORIGIN, origin)
            .header(header::ACCESS_CONTROL_REQUEST_METHOD, "POST")
            .header(header::ACCESS_CONTROL_REQUEST_HEADERS, "content-type")
            .body(Body::empty())
            .unwrap()
    }

    fn get_with(uri: &str, headers: &[(header::HeaderName, &str)]) -> Request<Body> {
        let mut b = Request::builder().uri(uri);
        for (k, v) in headers {
            b = b.header(k, *v);
        }
        b.body(Body::empty()).unwrap()
    }

    #[test]
    fn no_origins_means_no_cors() {
        assert!(cors_layer(&[]).is_none());
    }

    #[tokio::test]
    async fn preflight_from_allowed_origin() {
        let res = send(preflight(WEB)).await;
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(header(&res, "access-control-allow-origin"), Some(WEB));
        assert_eq!(header(&res, "access-control-allow-credentials"), Some("true"));
        assert_eq!(header(&res, "access-control-max-age"), Some("3600"));
        assert!(header(&res, "access-control-allow-methods").unwrap().contains("POST"));
        assert!(
            header(&res, "access-control-allow-headers")
                .unwrap()
                .contains("content-type")
        );
    }

    #[tokio::test]
    async fn unknown_origin_gets_no_allow_header() {
        let res = send(preflight("http://evil.example")).await;
        assert_eq!(header(&res, "access-control-allow-origin"), None);

        let res = send(get_with("/small", &[(header::ORIGIN, "http://evil.example")])).await;
        assert_eq!(header(&res, "access-control-allow-origin"), None);
    }

    #[tokio::test]
    async fn actual_response_exposes_rate_limit_headers() {
        let res = send(get_with("/small", &[(header::ORIGIN, WEB)])).await;
        assert_eq!(header(&res, "access-control-allow-origin"), Some(WEB));
        let exposed = header(&res, "access-control-expose-headers").unwrap();
        for h in [
            "x-ratelimit-limit",
            "x-ratelimit-remaining",
            "x-ratelimit-reset",
            "retry-after",
        ] {
            assert!(exposed.contains(h), "{exposed}");
        }
    }

    #[tokio::test]
    async fn compresses_large_json_by_accept_encoding() {
        for enc in ["gzip", "br", "zstd"] {
            let res = send(get_with("/big", &[(header::ACCEPT_ENCODING, enc)])).await;
            assert_eq!(header(&res, "content-encoding"), Some(enc));
            assert!(header(&res, "vary").unwrap().contains("accept-encoding"));
        }
    }

    #[tokio::test]
    async fn skips_small_responses_and_clients_without_accept_encoding() {
        let res = send(get_with("/small", &[(header::ACCEPT_ENCODING, "gzip")])).await;
        assert_eq!(header(&res, "content-encoding"), None);

        let res = send(get_with("/big", &[])).await;
        assert_eq!(header(&res, "content-encoding"), None);
    }
}
