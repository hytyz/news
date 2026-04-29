#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cutoffs {
    pub stories_before: i64,
    pub fetch_log_before: i64,
}

pub fn cutoffs(now: i64, retention_days: i64, fetch_log_days: i64) -> Cutoffs {
    Cutoffs {
        stories_before: now - retention_days.max(1) * 86_400,
        fetch_log_before: now - fetch_log_days.max(1) * 86_400,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000;
    const DAY: i64 = 86_400;

    #[test]
    fn cutoffs_table() {
        let cases = [
            (90, 14, NOW - 90 * DAY, NOW - 14 * DAY),
            (1, 1, NOW - DAY, NOW - DAY),
            (0, -5, NOW - DAY, NOW - DAY),
        ];
        for (r, f, stories, log) in cases {
            assert_eq!(
                cutoffs(NOW, r, f),
                Cutoffs { stories_before: stories, fetch_log_before: log },
                "retention {r} fetch_log {f}"
            );
        }
    }
}
