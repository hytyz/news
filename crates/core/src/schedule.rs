use chrono::DateTime;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FetchOutcome {
    Fresh,
    NotModified,
    RateLimited { retry_after_secs: Option<i64> },
    Failed,
}

pub fn outcome_for_status(status: u16, retry_after_secs: Option<i64>) -> FetchOutcome {
    match status {
        304 => FetchOutcome::NotModified,
        200..=299 => FetchOutcome::Fresh,
        429 | 503 => FetchOutcome::RateLimited { retry_after_secs },
        _ => FetchOutcome::Failed,
    }
}

pub fn parse_retry_after(header: &str, now: i64) -> Option<i64> {
    let header = header.trim();
    header
        .parse::<i64>()
        .ok()
        .filter(|s| *s >= 0)
        .or_else(|| {
            DateTime::parse_from_rfc2822(header)
                .ok()
                .map(|d| (d.timestamp() - now).max(0))
        })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NextFetch {
    pub next_fetch_at: i64,
    pub consecutive_failures: i64,
}

fn backoff_secs(interval_min: i64, failures: i64, max_backoff_min: i64) -> i64 {
    let exp = failures.clamp(0, 20) as u32;
    let minutes = interval_min.max(1).saturating_mul(1_i64 << exp);
    minutes.min(max_backoff_min.max(interval_min)).saturating_mul(60)
}

pub fn next_after(
    outcome: FetchOutcome,
    interval_min: i64,
    consecutive_failures: i64,
    max_backoff_min: i64,
    now: i64,
) -> NextFetch {
    match outcome {
        FetchOutcome::Fresh | FetchOutcome::NotModified => NextFetch {
            next_fetch_at: now + interval_min.max(1) * 60,
            consecutive_failures: 0,
        },
        FetchOutcome::Failed => {
            let failures = consecutive_failures + 1;
            NextFetch {
                next_fetch_at: now + backoff_secs(interval_min, failures, max_backoff_min),
                consecutive_failures: failures,
            }
        }
        FetchOutcome::RateLimited { retry_after_secs } => {
            let failures = consecutive_failures + 1;
            let ours = backoff_secs(interval_min, failures, max_backoff_min);
            NextFetch {
                next_fetch_at: now + ours.max(retry_after_secs.unwrap_or(0)),
                consecutive_failures: failures,
            }
        }
    }
}

const MIN_HOST_BACKOFF_SECS: i64 = 3600;
const MAX_QUEUE_DELAY_SECS: i64 = 43_200;

pub fn host_backoff_until(retry_after_secs: Option<i64>, now: i64) -> i64 {
    now + retry_after_secs.unwrap_or(0).max(MIN_HOST_BACKOFF_SECS)
}

pub fn retry_delay_secs(blocked_until: i64, now: i64) -> Option<u32> {
    (blocked_until > now).then(|| (blocked_until - now).min(MAX_QUEUE_DELAY_SECS) as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000;

    #[test]
    fn status_table() {
        use FetchOutcome::*;
        let cases = [
            (200, Fresh),
            (204, Fresh),
            (304, NotModified),
            (429, RateLimited { retry_after_secs: Some(60) }),
            (503, RateLimited { retry_after_secs: Some(60) }),
            (403, Failed),
            (404, Failed),
            (500, Failed),
            (301, Failed),
        ];
        for (status, expected) in cases {
            assert_eq!(outcome_for_status(status, Some(60)), expected, "status {status}");
        }
    }

    #[test]
    fn retry_after_table() {
        let cases = [
            ("120", Some(120)),
            (" 0 ", Some(0)),
            ("-5", None),
            ("soon", None),
            ("", None),
            ("Fri, 15 Jan 2027 09:00:00 GMT", Some(3600)),
            ("Thu, 01 Jan 2026 00:00:00 GMT", Some(0)),
        ];
        for (header, expected) in cases {
            assert_eq!(parse_retry_after(header, NOW), expected, "header {header:?}");
        }
    }

    #[test]
    fn host_backoff_table() {
        assert_eq!(host_backoff_until(None, NOW), NOW + 3600);
        assert_eq!(host_backoff_until(Some(60), NOW), NOW + 3600);
        assert_eq!(host_backoff_until(Some(7200), NOW), NOW + 7200);
        assert_eq!(host_backoff_until(Some(-5), NOW), NOW + 3600);
    }

    #[test]
    fn retry_delay_table() {
        assert_eq!(retry_delay_secs(0, NOW), None);
        assert_eq!(retry_delay_secs(NOW, NOW), None);
        assert_eq!(retry_delay_secs(NOW + 90, NOW), Some(90));
        assert_eq!(retry_delay_secs(NOW + 100_000, NOW), Some(43_200));
    }

    #[test]
    fn next_after_table() {
        use FetchOutcome::*;
        let cases = [
            (Fresh, 15, 0, 1440, 15 * 60, 0),
            (NotModified, 15, 3, 1440, 15 * 60, 0),
            (Fresh, 0, 0, 1440, 60, 0),
            (Failed, 15, 0, 1440, 30 * 60, 1),
            (Failed, 15, 1, 1440, 60 * 60, 2),
            (Failed, 15, 2, 1440, 120 * 60, 3),
            (Failed, 15, 10, 1440, 1440 * 60, 11),
            (Failed, 15, 1_000, 1440, 1440 * 60, 1_001),
            (RateLimited { retry_after_secs: None }, 15, 0, 1440, 30 * 60, 1),
            (RateLimited { retry_after_secs: Some(10) }, 15, 0, 1440, 30 * 60, 1),
            (RateLimited { retry_after_secs: Some(7_200) }, 15, 0, 1440, 7_200, 1),
            (RateLimited { retry_after_secs: Some(200_000) }, 15, 0, 1440, 200_000, 1),
        ];
        for (outcome, interval, before, cap, wait, after) in cases {
            let got = next_after(outcome, interval, before, cap, NOW);
            assert_eq!(
                got,
                NextFetch { next_fetch_at: NOW + wait, consecutive_failures: after },
                "{outcome:?} interval={interval} failures={before}"
            );
        }
    }
}
