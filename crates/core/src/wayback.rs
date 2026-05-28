use chrono::NaiveDateTime;
use serde::Deserialize;

use crate::extract::FetchStatus;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    pub timestamp: String,
    pub original: String,
}

impl Snapshot {
    pub fn raw_url(&self) -> String {
        format!("https://web.archive.org/web/{}id_/{}", self.timestamp, self.original)
    }

    pub fn view_url(&self) -> String {
        format!("https://web.archive.org/web/{}/{}", self.timestamp, self.original)
    }

    pub fn taken_at(&self) -> Option<i64> {
        NaiveDateTime::parse_from_str(&self.timestamp, "%Y%m%d%H%M%S")
            .ok()
            .map(|d| d.and_utc().timestamp())
    }
}

pub fn allowed(removed: bool, source_paywalled: bool, status: FetchStatus) -> bool {
    removed && !source_paywalled && matches!(status, FetchStatus::Excerpt | FetchStatus::Blocked)
}

fn encode(url: &str) -> String {
    url::form_urlencoded::byte_serialize(url.as_bytes()).collect()
}

pub fn availability_url(article_url: &str) -> String {
    format!("https://archive.org/wayback/available?url={}", encode(article_url))
}

pub fn cdx_url(article_url: &str, limit: usize) -> String {
    format!(
        "https://web.archive.org/cdx/search/cdx?url={}&output=json&fl=timestamp,original&filter=statuscode:200&limit=-{}",
        encode(article_url),
        limit.max(1)
    )
}

#[derive(Deserialize)]
struct Available {
    archived_snapshots: Option<Archived>,
}

#[derive(Deserialize)]
struct Archived {
    closest: Option<Closest>,
}

#[derive(Deserialize)]
struct Closest {
    available: Option<bool>,
    url: Option<String>,
    timestamp: Option<String>,
    status: Option<String>,
}

pub fn parse_available(json: &str, article_url: &str) -> Option<Snapshot> {
    let closest = serde_json::from_str::<Available>(json)
        .ok()?
        .archived_snapshots?
        .closest?;
    let ok = closest.available.unwrap_or(false)
        && closest.status.as_deref().is_none_or(|s| s == "200")
        && closest.url.is_some();
    if !ok {
        return None;
    }
    Some(Snapshot { timestamp: closest.timestamp?, original: article_url.to_string() })
}

pub fn parse_cdx(json: &str) -> Vec<Snapshot> {
    let rows: Vec<Vec<String>> = serde_json::from_str(json).unwrap_or_default();
    let mut snaps: Vec<Snapshot> = rows
        .into_iter()
        .skip(1)
        .filter_map(|r| match r.as_slice() {
            [timestamp, original, ..] if timestamp.len() == 14 => {
                Some(Snapshot { timestamp: timestamp.clone(), original: original.clone() })
            }
            _ => None,
        })
        .collect();
    snaps.sort_by(|a, b| b.timestamp.cmp(&a.timestamp));
    snaps.dedup_by(|a, b| a.timestamp == b.timestamp);
    snaps
}

pub fn candidates(available: Option<Snapshot>, cdx: Vec<Snapshot>, max: usize) -> Vec<Snapshot> {
    let mut out: Vec<Snapshot> = available.into_iter().collect();
    for s in cdx {
        if !out.iter().any(|o| o.timestamp == s.timestamp) {
            out.push(s);
        }
    }
    out.truncate(max);
    out
}

pub fn better_than_excerpt(snapshot_chars: usize, excerpt_chars: usize) -> bool {
    snapshot_chars > excerpt_chars
}

#[cfg(test)]
mod tests {
    use super::*;

    const URL: &str = "https://news.example.com/a?id=1";

    fn snap(ts: &str) -> Snapshot {
        Snapshot { timestamp: ts.into(), original: URL.into() }
    }

    #[test]
    fn urls() {
        assert_eq!(
            availability_url(URL),
            "https://archive.org/wayback/available?url=https%3A%2F%2Fnews.example.com%2Fa%3Fid%3D1"
        );
        assert!(cdx_url(URL, 5).ends_with("&limit=-5"));
        assert!(cdx_url(URL, 0).ends_with("&limit=-1"));
        let s = snap("20270114080000");
        assert_eq!(s.raw_url(), "https://web.archive.org/web/20270114080000id_/https://news.example.com/a?id=1");
        assert_eq!(s.view_url(), "https://web.archive.org/web/20270114080000/https://news.example.com/a?id=1");
        assert_eq!(s.taken_at(), Some(1_799_913_600));
        assert_eq!(snap("garbage").taken_at(), None);
    }

    #[test]
    fn allowed_table() {
        use FetchStatus::*;
        let cases = [
            (true, false, Excerpt, true),
            (true, false, Blocked, true),
            (true, false, Ok, false),
            (true, false, Paywalled, false),
            (true, true, Excerpt, false),
            (true, true, Blocked, false),
            (false, false, Excerpt, false),
        ];
        for (removed, paywalled, status, expected) in cases {
            assert_eq!(allowed(removed, paywalled, status), expected, "{removed} {paywalled} {status:?}");
        }
    }

    #[test]
    fn parse_available_table() {
        let ok = r#"{"url":"x","archived_snapshots":{"closest":{"status":"200","available":true,"url":"http://web.archive.org/web/20270114080000/https://news.example.com/a","timestamp":"20270114080000"}}}"#;
        assert_eq!(parse_available(ok, URL), Some(snap("20270114080000")));
        let none = r#"{"url":"x","archived_snapshots":{}}"#;
        assert_eq!(parse_available(none, URL), None);
        let not_ok = r#"{"archived_snapshots":{"closest":{"status":"404","available":true,"url":"u","timestamp":"20270114080000"}}}"#;
        assert_eq!(parse_available(not_ok, URL), None);
        let unavailable = r#"{"archived_snapshots":{"closest":{"available":false,"url":"u","timestamp":"20270114080000"}}}"#;
        assert_eq!(parse_available(unavailable, URL), None);
        assert_eq!(parse_available("", URL), None);
        assert_eq!(parse_available("not json", URL), None);
    }

    #[test]
    fn parse_cdx_table() {
        let json = r#"[["timestamp","original"],["20260101000000","https://news.example.com/a"],["20270101000000","https://news.example.com/a"],["bad","x"],["20270101000000","https://news.example.com/a"]]"#;
        let got = parse_cdx(json);
        assert_eq!(got.iter().map(|s| s.timestamp.as_str()).collect::<Vec<_>>(), ["20270101000000", "20260101000000"]);
        assert!(parse_cdx("[]").is_empty());
        assert!(parse_cdx("").is_empty());
        assert!(parse_cdx(r#"[["timestamp","original"]]"#).is_empty());
    }

    #[test]
    fn candidates_table() {
        let cdx = vec![snap("3"), snap("2"), snap("1")];
        let got = candidates(Some(snap("2")), cdx.clone(), 5);
        assert_eq!(got.iter().map(|s| s.timestamp.as_str()).collect::<Vec<_>>(), ["2", "3", "1"]);
        assert_eq!(candidates(None, cdx.clone(), 2).len(), 2);
        assert!(candidates(None, vec![], 5).is_empty());
        assert_eq!(candidates(Some(snap("9")), vec![], 0).len(), 0);
    }

    #[test]
    fn better_than_excerpt_table() {
        assert!(better_than_excerpt(1000, 300));
        assert!(!better_than_excerpt(300, 300));
        assert!(!better_than_excerpt(0, 0));
    }
}
