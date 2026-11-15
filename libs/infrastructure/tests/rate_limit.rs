//! Bộ đếm rate limit trên Redis thật.
//! Chạy: cargo test -p infrastructure --test rate_limit  (cần REDIS_URL)
//! Mỗi test dùng tiền tố khoá ngẫu nhiên và tự xoá khoá của mình.

use domain::cache::{RateKey, RateLimiter};
use infrastructure::cache::{connect::init_redis, rate_limit::RedisRateLimiter};
use uuid::Uuid;

async fn limiter() -> RedisRateLimiter {
    let url = std::env::var("REDIS_URL").expect("cần REDIS_URL để chạy test rate limit");
    RedisRateLimiter::new(init_redis(&url).await.expect("kết nối Redis"))
}

fn keys(n: usize) -> Vec<String> {
    let prefix = format!("rl:test:{}", Uuid::now_v7());
    (0..n).map(|i| format!("{prefix}:{i}")).collect()
}

async fn cleanup(l: &RedisRateLimiter, keys: &[String]) {
    for k in keys {
        l.reset(k).await.unwrap();
    }
}

#[tokio::test]
async fn hit_counts_and_starts_window_on_first_hit() {
    let l = limiter().await;
    let k = keys(1);
    let rk = [RateKey {
        key: k[0].clone(),
        window_secs: 60,
    }];

    let first = l.hit(&rk).await.unwrap();
    assert_eq!(first[0].count, 1);
    assert!((59..=60).contains(&first[0].ttl_secs), "{first:?}");

    let second = l.hit(&rk).await.unwrap();
    assert_eq!(second[0].count, 2);
    // Lần đếm sau không gia hạn cửa sổ.
    assert!(second[0].ttl_secs <= first[0].ttl_secs, "{second:?}");

    cleanup(&l, &k).await;
}

#[tokio::test]
async fn peek_does_not_increment_and_missing_key_is_zero() {
    let l = limiter().await;
    let k = keys(2);
    l.hit(&[RateKey {
        key: k[0].clone(),
        window_secs: 900,
    }])
    .await
    .unwrap();

    for _ in 0..2 {
        let seen = l.peek(&k).await.unwrap();
        assert_eq!(seen[0].count, 1);
        assert!((899..=900).contains(&seen[0].ttl_secs), "{seen:?}");
        assert_eq!((seen[1].count, seen[1].ttl_secs), (0, 0));
    }

    cleanup(&l, &k).await;
}

#[tokio::test]
async fn one_call_hits_many_keys_with_own_windows() {
    let l = limiter().await;
    let k = keys(3);
    let rk: Vec<RateKey> = k
        .iter()
        .zip([900, 3600, 60])
        .map(|(key, window_secs)| RateKey {
            key: key.clone(),
            window_secs,
        })
        .collect();

    l.hit(&rk).await.unwrap();
    let counts = l.hit(&rk).await.unwrap();
    assert_eq!(counts.iter().map(|c| c.count).collect::<Vec<_>>(), [2, 2, 2]);
    assert!(counts[0].ttl_secs > 800 && counts[0].ttl_secs <= 900);
    assert!(counts[1].ttl_secs > 3500 && counts[1].ttl_secs <= 3600);
    assert!(counts[2].ttl_secs <= 60);

    cleanup(&l, &k).await;
}

#[tokio::test]
async fn reset_clears_counter() {
    let l = limiter().await;
    let k = keys(1);
    let rk = [RateKey {
        key: k[0].clone(),
        window_secs: 60,
    }];
    l.hit(&rk).await.unwrap();
    l.hit(&rk).await.unwrap();

    l.reset(&k[0]).await.unwrap();
    assert_eq!(l.peek(&k).await.unwrap()[0].count, 0);
    assert_eq!(l.hit(&rk).await.unwrap()[0].count, 1);

    cleanup(&l, &k).await;
}
