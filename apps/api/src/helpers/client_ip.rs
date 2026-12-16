use std::{
    net::{IpAddr, SocketAddr},
    sync::atomic::{AtomicBool, Ordering},
};

use axum::http::HeaderMap;
use ipnet::IpNet;

static WARNED_UNTRUSTED_FORWARDED: AtomicBool = AtomicBool::new(false);

fn is_trusted(ip: &IpAddr, trusted: &[IpNet]) -> bool {
    trusted.iter().any(|net| net.contains(ip))
}

pub fn client_ip(headers: &HeaderMap, peer: SocketAddr, trusted: &[IpNet]) -> IpAddr {
    let peer_ip = peer.ip().to_canonical();
    if !is_trusted(&peer_ip, trusted) {
        if headers.contains_key("x-forwarded-for")
            && !WARNED_UNTRUSTED_FORWARDED.swap(true, Ordering::Relaxed)
        {
            tracing::warn!(
                peer = %peer_ip,
                "bỏ qua X-Forwarded-For vì peer không nằm trong TRUSTED_PROXIES; nếu API chạy \
                 sau nginx/LB, đặt TRUSTED_PROXIES=<IP proxy> (chỉ báo một lần)"
            );
        }
        return peer_ip;
    }

    let xff: Vec<&str> = headers
        .get_all("x-forwarded-for")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if !xff.is_empty() {
        let mut nearest = peer_ip;
        for hop in xff.iter().rev() {
            let Ok(ip) = hop.parse::<IpAddr>().map(|ip| ip.to_canonical()) else {
                return nearest;
            };
            if !is_trusted(&ip, trusted) {
                return ip;
            }
            nearest = ip;
        }
        return nearest;
    }

    headers
        .get("x-real-ip")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<IpAddr>().ok())
        .map(|ip| ip.to_canonical())
        .unwrap_or(peer_ip)
}

#[cfg(test)]
mod tests {
    use axum::http::HeaderValue;
    use shared::config::parse_trusted_proxies;

    use super::*;

    fn peer(ip: &str) -> SocketAddr {
        SocketAddr::new(ip.parse().unwrap(), 40000)
    }

    fn headers(pairs: &[(&'static str, &str)]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for (k, v) in pairs {
            h.append(*k, HeaderValue::from_str(v).unwrap());
        }
        h
    }

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    #[test]
    fn untrusted_peer_cannot_spoof_headers() {
        let h = headers(&[("x-forwarded-for", "1.2.3.4"), ("x-real-ip", "5.6.7.8")]);
        assert_eq!(client_ip(&h, peer("203.0.113.9"), &[]), ip("203.0.113.9"));
        let trusted = parse_trusted_proxies("10.0.0.0/8").unwrap();
        assert_eq!(
            client_ip(&h, peer("203.0.113.9"), &trusted),
            ip("203.0.113.9")
        );
    }

    #[test]
    fn trusted_proxy_uses_rightmost_untrusted_hop() {
        let trusted = parse_trusted_proxies("10.0.0.0/8").unwrap();
        let h = headers(&[("x-forwarded-for", "6.6.6.6, 198.51.100.7")]);
        assert_eq!(
            client_ip(&h, peer("10.0.0.2"), &trusted),
            ip("198.51.100.7")
        );
    }

    #[test]
    fn chain_of_trusted_proxies_is_skipped() {
        let trusted = parse_trusted_proxies("10.0.0.0/8, 172.16.0.1").unwrap();
        let h = headers(&[
            ("x-forwarded-for", "198.51.100.7, 172.16.0.1"),
            ("x-forwarded-for", "10.1.1.1"),
        ]);
        assert_eq!(
            client_ip(&h, peer("10.0.0.2"), &trusted),
            ip("198.51.100.7")
        );

        let h = headers(&[("x-forwarded-for", "10.9.9.9, 10.1.1.1")]);
        assert_eq!(client_ip(&h, peer("10.0.0.2"), &trusted), ip("10.9.9.9"));
    }

    #[test]
    fn garbage_hop_falls_back_to_nearest_trusted() {
        let trusted = parse_trusted_proxies("10.0.0.0/8").unwrap();
        let h = headers(&[("x-forwarded-for", "198.51.100.7, khong-phai-ip")]);
        assert_eq!(client_ip(&h, peer("10.0.0.2"), &trusted), ip("10.0.0.2"));
    }

    #[test]
    fn ipv6_and_ipv4_mapped_peer() {
        let trusted = parse_trusted_proxies("127.0.0.1, fd00::/8").unwrap();
        let h = headers(&[("x-forwarded-for", "2001:db8::1")]);
        assert_eq!(client_ip(&h, peer("fd00::5"), &trusted), ip("2001:db8::1"));
        assert_eq!(
            client_ip(&h, peer("::ffff:127.0.0.1"), &trusted),
            ip("2001:db8::1")
        );
    }

    #[test]
    fn x_real_ip_only_without_forwarded_for() {
        let trusted = parse_trusted_proxies("127.0.0.1").unwrap();
        let h = headers(&[("x-real-ip", "198.51.100.7")]);
        assert_eq!(
            client_ip(&h, peer("127.0.0.1"), &trusted),
            ip("198.51.100.7")
        );
        let h = headers(&[("x-real-ip", "rac")]);
        assert_eq!(client_ip(&h, peer("127.0.0.1"), &trusted), ip("127.0.0.1"));
    }
}
