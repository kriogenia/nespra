use std::{future::Future, time::Duration};

use reqwest::header::{HeaderMap, RETRY_AFTER};

/// Retry behaviour for failed requests.
///
/// Only transient failures are retried. Each attempt has its own timeout, and
/// the wait between attempts grows exponentially with full jitter.
/// A `Retry-After` header in seconds is honoured instead, up to `max_backoff`.
///
/// [`SearchError::is_retryable`]: crate::error::SearchError::is_retryable
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct RetryPolicy {
    /// Total number of attempts, the first one included.
    pub max_attempts: u32,
    /// Upper bound of the wait before the first retry.
    pub initial_backoff: Duration,
    /// Cap of the wait between attempts.
    pub max_backoff: Duration,
}

impl RetryPolicy {
    /// Policy that makes up to `max_attempts` attempts with the default backoff.
    pub fn new(max_attempts: u32) -> Self {
        Self {
            max_attempts: max_attempts.max(1),
            ..Self::default()
        }
    }

    /// Policy that never retries.
    pub fn none() -> Self {
        Self::new(1)
    }

    /// Sets the upper bound of the wait before the first retry.
    pub fn initial_backoff(mut self, backoff: Duration) -> Self {
        self.initial_backoff = backoff;
        self
    }

    /// Sets the cap of the wait between attempts.
    pub fn max_backoff(mut self, backoff: Duration) -> Self {
        self.max_backoff = backoff;
        self
    }

    /// Wait before the next attempt, being `retry` the zero-based number of the retry.
    pub(crate) fn backoff(&self, retry: u32, retry_after: Option<Duration>) -> Duration {
        if let Some(retry_after) = retry_after {
            return retry_after.min(self.max_backoff);
        }
        let ceiling = self
            .initial_backoff
            .saturating_mul(2u32.saturating_pow(retry))
            .min(self.max_backoff);
        ceiling.mul_f64(fastrand::f64())
    }
}

impl RetryPolicy {
    /// Runs the attempts until one succeeds, fails with an error that is not retryable,
    /// or the policy runs out of attempts, waiting between them.
    pub(crate) async fn run<T, E, F, Fut>(
        &self,
        is_retryable: impl Fn(&E) -> bool,
        mut attempt: F,
    ) -> Result<T, E>
    where
        F: FnMut() -> Fut,
        Fut: Future<Output = Result<T, Failure<E>>>,
    {
        let mut number = 1;
        loop {
            match attempt().await {
                Err(failure) if number < self.max_attempts && is_retryable(&failure.error) => {
                    tokio::time::sleep(self.backoff(number - 1, failure.retry_after)).await;
                    number += 1;
                }
                result => return result.map_err(|failure| failure.error),
            }
        }
    }
}

/// Failed attempt, with the wait requested by the server if any.
pub(crate) struct Failure<E> {
    pub(crate) error: E,
    pub(crate) retry_after: Option<Duration>,
}

impl<E> From<E> for Failure<E> {
    fn from(error: E) -> Self {
        Failure {
            error,
            retry_after: None,
        }
    }
}

/// Reads a `Retry-After` header expressed in seconds, the date form is ignored.
pub(crate) fn retry_after(headers: &HeaderMap) -> Option<Duration> {
    headers
        .get(RETRY_AFTER)?
        .to_str()
        .ok()?
        .trim()
        .parse()
        .ok()
        .map(Duration::from_secs)
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            max_attempts: 3,
            initial_backoff: Duration::from_millis(100),
            max_backoff: Duration::from_secs(5),
        }
    }
}

#[cfg(test)]
mod test {
    use super::*;

    #[test]
    fn test_backoff_grows_and_is_capped() {
        let policy = RetryPolicy::default();
        for _ in 0..100 {
            assert!(policy.backoff(0, None) <= Duration::from_millis(100));
            assert!(policy.backoff(2, None) <= Duration::from_millis(400));
            assert!(policy.backoff(30, None) <= Duration::from_secs(5));
        }
    }

    #[test]
    fn test_retry_after_is_honoured_up_to_the_cap() {
        let policy = RetryPolicy::default();
        assert_eq!(
            policy.backoff(0, Some(Duration::from_secs(2))),
            Duration::from_secs(2)
        );
        assert_eq!(
            policy.backoff(0, Some(Duration::from_secs(60))),
            Duration::from_secs(5)
        );
    }

    fn headers(value: &'static str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(RETRY_AFTER, value.parse().unwrap());
        headers
    }

    #[test]
    fn test_retry_after_in_seconds() {
        assert_eq!(retry_after(&headers("3")), Some(Duration::from_secs(3)));
        assert_eq!(retry_after(&headers(" 10 ")), Some(Duration::from_secs(10)));
    }

    #[test]
    fn test_retry_after_ignores_other_forms() {
        assert_eq!(retry_after(&headers("Wed, 21 Oct 2026 07:28:00 GMT")), None);
        assert_eq!(retry_after(&headers("soon")), None);
        assert_eq!(retry_after(&HeaderMap::new()), None);
    }

    #[test]
    fn test_none_and_minimum_attempts() {
        assert_eq!(RetryPolicy::none().max_attempts, 1);
        assert_eq!(RetryPolicy::new(0).max_attempts, 1);
    }
}
