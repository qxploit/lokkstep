//! Rate limits of chat: messages per user and channel, typing events.
//!
//! Fixed windows: at most `limit` hits per `window` for one key. With Redis
//! the counter is shared by every API instance (`INCR` + `PEXPIRE`); without
//! it, or when Redis fails, an in-process counter is used (enough for a
//! single instance, and never blocks chat because Redis is down).

use std::{
    collections::HashMap,
    sync::Mutex,
    time::{Duration, Instant},
};

use redis::aio::ConnectionManager;

use crate::AppError;

/// Messages per window for people.
pub const MESSAGES_PER_WINDOW: u32 = 10;
/// Messages per window for bots (separate bucket per bot).
pub const BOT_MESSAGES_PER_WINDOW: u32 = 30;
/// Window of the message limits.
pub const MESSAGE_WINDOW: Duration = Duration::from_secs(10);
/// One typing event per this interval, per user and channel.
pub const TYPING_WINDOW: Duration = Duration::from_secs(3);

/// Prefix of the Redis keys used for counters.
const REDIS_PREFIX: &str = "lokkstep:ratelimit:";
/// The in-process map is pruned when it grows past this many keys.
const PRUNE_THRESHOLD: usize = 10_000;

/// Counts hits per key in fixed windows.
#[derive(Default)]
pub struct RateLimiter {
    /// key -> (window start, hits in the window)
    local: Mutex<HashMap<String, (Instant, u32)>>,
}

impl RateLimiter {
    /// Records one hit for `key`, or fails with RATE_LIMITED when the key
    /// already used its `limit` in the current window.
    pub async fn hit(
        &self,
        redis: Option<&ConnectionManager>,
        key: &str,
        limit: u32,
        window: Duration,
    ) -> Result<(), AppError> {
        let hits = match redis {
            Some(redis) => match Self::hit_redis(redis, key, window).await {
                Ok(hits) => hits,
                Err(error) => {
                    tracing::warn!(%error, "Redis rate limit failed, counting in process");
                    self.hit_local(key, window, Instant::now())
                }
            },
            None => self.hit_local(key, window, Instant::now()),
        };
        if hits > limit {
            return Err(AppError::Validation {
                code: "RATE_LIMITED",
                message: format!(
                    "Slow down: try again in {} seconds.",
                    window.as_secs().max(1)
                ),
            });
        }
        Ok(())
    }

    async fn hit_redis(
        redis: &ConnectionManager,
        key: &str,
        window: Duration,
    ) -> Result<u32, redis::RedisError> {
        let mut connection = redis.clone();
        let full_key = format!("{REDIS_PREFIX}{key}");
        let hits: u32 = redis::cmd("INCR")
            .arg(&full_key)
            .query_async(&mut connection)
            .await?;
        if hits == 1 {
            let _: () = redis::cmd("PEXPIRE")
                .arg(&full_key)
                .arg(window.as_millis() as u64)
                .query_async(&mut connection)
                .await?;
        }
        Ok(hits)
    }

    /// In-process counter; returns the hits in the current window,
    /// including this one.
    fn hit_local(&self, key: &str, window: Duration, now: Instant) -> u32 {
        let mut counters = self.local.lock().unwrap_or_else(|p| p.into_inner());
        if counters.len() > PRUNE_THRESHOLD {
            counters.retain(|_, (start, _)| now.duration_since(*start) < window);
        }
        let entry = counters.entry(key.to_string()).or_insert((now, 0));
        if now.duration_since(entry.0) >= window {
            *entry = (now, 0);
        }
        entry.1 += 1;
        entry.1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_windows_count_and_reset() {
        let limiter = RateLimiter::default();
        let start = Instant::now();
        let window = Duration::from_secs(10);
        for expected in 1..=3 {
            assert_eq!(limiter.hit_local("a", window, start), expected);
        }
        assert_eq!(
            limiter.hit_local("b", window, start),
            1,
            "keys are separate"
        );
        assert_eq!(
            limiter.hit_local("a", window, start + Duration::from_secs(10)),
            1,
            "new window"
        );
    }

    #[tokio::test]
    async fn the_hit_over_the_limit_is_refused() {
        let limiter = RateLimiter::default();
        for _ in 0..2 {
            limiter.hit(None, "k", 2, TYPING_WINDOW).await.unwrap();
        }
        let error = limiter.hit(None, "k", 2, TYPING_WINDOW).await.unwrap_err();
        assert_eq!(error.code(), "RATE_LIMITED");
    }
}
