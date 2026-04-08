use chrono::{DateTime, Datelike};

pub fn relative(then: i64, now: i64) -> String {
    let secs = now - then;
    match secs {
        s if s < 60 => "just now".to_string(),
        s if s < 3_600 => format!("{} min ago", s / 60),
        s if s < 86_400 => format!("{} h ago", s / 3_600),
        s if s < 7 * 86_400 => format!("{} d ago", s / 86_400),
        _ => {
            let (Some(t), Some(n)) = (DateTime::from_timestamp(then, 0), DateTime::from_timestamp(now, 0))
            else {
                return String::new();
            };
            let fmt = if t.year() == n.year() {
                "%b %-d"
            } else {
                "%b %-d %Y"
            };
            t.format(fmt).to_string().to_lowercase()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000;

    #[test]
    fn relative_table() {
        let cases = [
            (NOW, "just now"),
            (NOW + 500, "just now"),
            (NOW - 59, "just now"),
            (NOW - 60, "1 min ago"),
            (NOW - 3_599, "59 min ago"),
            (NOW - 3_600, "1 h ago"),
            (NOW - 86_399, "23 h ago"),
            (NOW - 86_400, "1 d ago"),
            (NOW - 6 * 86_400, "6 d ago"),
            (NOW - 7 * 86_400, "jan 8"),
            (NOW - 30 * 86_400, "dec 16 2026"),
        ];
        for (then, expected) in cases {
            assert_eq!(relative(then, NOW), expected, "then: {then}");
        }
    }
}
