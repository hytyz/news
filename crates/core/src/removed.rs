use url::Url;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Present,
    Removed,
    Unknown,
}

fn is_site_root(u: &Url) -> bool {
    let path = u.path().trim_end_matches('/');
    path.is_empty()
        || matches!(
            path.to_ascii_lowercase().as_str(),
            "/index.html" | "/index.php" | "/home" | "/en" | "/ru"
        )
}

pub fn verdict(status: u16, final_url: &str, original_url: &str) -> Verdict {
    match status {
        404 | 410 => Verdict::Removed,
        200..=299 => match (Url::parse(final_url), Url::parse(original_url)) {
            (Ok(f), Ok(o)) if f != o && is_site_root(&f) && !is_site_root(&o) => Verdict::Removed,
            _ => Verdict::Present,
        },
        _ => Verdict::Unknown,
    }
}

pub fn due_for_check(checked_at: Option<i64>, now: i64, min_interval_secs: i64) -> bool {
    checked_at.is_none_or(|t| now - t >= min_interval_secs)
}

pub fn recheck_on_open(checked_at: Option<i64>, removed: bool, now: i64) -> bool {
    !removed && due_for_check(checked_at, now, 86_400)
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "https://news.example.com/2027/01/story";

    #[test]
    fn verdict_table() {
        use Verdict::*;
        let cases = [
            (200, A, Present),
            (200, "https://news.example.com/2027/01/story-renamed", Present),
            (200, "https://news.example.com/", Removed),
            (200, "https://news.example.com", Removed),
            (200, "https://news.example.com/index.html", Removed),
            (200, "https://news.example.com/en/", Removed),
            (404, A, Removed),
            (410, A, Removed),
            (403, A, Unknown),
            (429, A, Unknown),
            (500, A, Unknown),
            (503, A, Unknown),
            (200, "not a url", Present),
        ];
        for (status, final_url, expected) in cases {
            assert_eq!(verdict(status, final_url, A), expected, "{status} {final_url}");
        }
    }

    #[test]
    fn root_article_is_not_removed_by_staying_at_root() {
        assert_eq!(verdict(200, "https://a.example/", "https://a.example/"), Verdict::Present);
    }

    #[test]
    fn recheck_on_open_table() {
        let now = 1_800_000_000;
        assert!(recheck_on_open(None, false, now));
        assert!(!recheck_on_open(None, true, now));
        assert!(!recheck_on_open(Some(now - 3600), false, now));
        assert!(recheck_on_open(Some(now - 86_400), false, now));
    }

    #[test]
    fn due_for_check_table() {
        let now = 1_800_000_000;
        let day = 86_400;
        let cases = [
            (None, true),
            (Some(now), false),
            (Some(now - day + 1), false),
            (Some(now - day), true),
            (Some(0), true),
        ];
        for (checked, expected) in cases {
            assert_eq!(due_for_check(checked, now, day), expected, "{checked:?}");
        }
    }
}
