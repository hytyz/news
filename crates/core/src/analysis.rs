use url::Url;

use crate::url::{canonicalize, url_hash};

const STOPWORDS: [&str; 62] = [
    "the", "and", "for", "with", "from", "that", "this", "after", "over", "into", "about", "says", "said", "will", "has",
    "have", "had", "was", "were", "are", "its", "his", "her", "their", "they", "them", "than", "then", "but", "not", "new",
    "how", "why", "what", "who", "when", "where", "which", "while", "amid", "under", "more", "most", "less", "out", "off",
    "upon", "onto", "per", "via", "can", "could", "would", "should", "may", "might", "been", "being", "also", "just", "us",
    "one",
];

const GENERIC: [&str; 40] = [
    "approve", "approves", "approved", "launch", "launches", "plan", "plans", "planned", "deploy", "deploys", "get", "gets",
    "win", "wins", "set", "sets", "report", "reports", "regulator", "regulators", "official", "officials", "announce",
    "announces", "announced", "warn", "warns", "face", "faces", "move", "moves", "make", "makes", "take", "takes", "call",
    "calls", "year", "years", "week",
];

pub const LONG_FORM: [&str; 3] = ["analysis", "feature", "opinion"];

fn is_term(word: &str) -> bool {
    let lower = word.to_lowercase();
    let has_digit = word.chars().any(|c| c.is_ascii_digit());
    let acronym = word.chars().count() >= 2 && word.chars().all(|c| c.is_uppercase() || c.is_ascii_digit());
    (word.chars().count() >= 3 || has_digit || acronym) && !STOPWORDS.contains(&lower.as_str()) && !GENERIC.contains(&lower.as_str())
}

fn distinctive(word: &str) -> bool {
    let mut chars = word.chars();
    let rest_upper = chars.next().is_some() && chars.any(|c| c.is_uppercase());
    rest_upper || word.chars().any(|c| c.is_ascii_digit())
}

pub fn key_terms(headline: &str, max: usize) -> Vec<String> {
    let mut seen: Vec<String> = Vec::new();
    let words = headline
        .split(|c: char| !(c.is_alphanumeric() || c == '-' || c == '\''))
        .map(|w| w.trim_matches(|c: char| c == '-' || c == '\''))
        .filter(|w| !w.is_empty() && is_term(w));
    for w in words {
        let lower = w.to_lowercase();
        if !seen.iter().any(|s| s.to_lowercase() == lower) {
            seen.push(w.to_string());
        }
    }
    let (strong, plain): (Vec<String>, Vec<String>) = seen.into_iter().partition(|w| distinctive(w));
    strong.into_iter().chain(plain).take(max).collect()
}

pub fn plain_query(terms: &[String]) -> String {
    terms.join(" ")
}

pub fn search_query(terms: &[String]) -> String {
    format!("{} (analysis OR explainer OR opinion)", terms.join(" "))
}

pub fn search_url(query: &str) -> String {
    let mut url = Url::parse("https://www.bing.com/news/search").expect("constant url parses");
    url.query_pairs_mut().append_pair("q", query).append_pair("format", "rss").append_pair("mkt", "en-CA");
    url.into()
}

pub fn publisher_url(link: &str) -> Option<String> {
    let url = Url::parse(link.trim()).ok()?;
    let host = url.host_str()?.to_ascii_lowercase();
    let target = if host == "bing.com" || host.ends_with(".bing.com") {
        url.query_pairs().find(|(k, _)| k == "url").map(|(_, v)| v.into_owned())?
    } else {
        link.trim().to_string()
    };
    canonicalize(&target).ok()
}

pub fn outlet(url: &str) -> String {
    Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(|h| h.trim_start_matches("www.").to_string()))
        .unwrap_or_default()
}

pub fn matching_source(sources: &[(i64, String)], url: &str) -> Option<i64> {
    let target = outlet(url);
    if target.is_empty() {
        return None;
    }
    let same = |source_url: &str| {
        let host = outlet(source_url);
        host == target || host.strip_prefix("feeds.").is_some_and(|h| h == target)
    };
    sources.iter().filter(|(_, u)| same(u)).map(|(id, _)| *id).min()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebResult {
    pub title: String,
    pub url: String,
    pub url_hash: String,
    pub outlet: String,
    pub published_at: Option<i64>,
    pub summary: Option<String>,
}

pub fn parse_results(xml: &[u8], max: usize) -> Vec<WebResult> {
    let Ok(feed) = feed_rs::parser::parse(xml) else {
        return Vec::new();
    };
    let mut out: Vec<WebResult> = Vec::new();
    for entry in feed.entries {
        let Some(url) = entry.links.first().and_then(|l| publisher_url(&l.href)) else {
            continue;
        };
        let hash = url_hash(&url);
        if out.iter().any(|r| r.url_hash == hash) {
            continue;
        }
        let title = entry.title.map(|t| t.content.trim().to_string()).filter(|t| !t.is_empty());
        let Some(title) = title else {
            continue;
        };
        out.push(WebResult {
            title,
            outlet: outlet(&url),
            url,
            url_hash: hash,
            published_at: entry.published.or(entry.updated).map(|d| d.timestamp().as_second()),
            summary: entry.summary.map(|s| s.content.trim().to_string()).filter(|s| !s.is_empty()),
        });
        if out.len() >= max {
            break;
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq)]
pub struct Nearby {
    pub cluster_id: i64,
    pub similarity: f32,
    pub content_types: Vec<String>,
    pub subtopic: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Floors {
    pub any: f32,
    pub same_topic: f32,
}

const GENERIC_TOPIC_WORDS: [&str; 14] = [
    "conflict", "war", "crisis", "news", "policy", "politics", "relations", "update", "updates", "market", "industry",
    "and", "the", "of",
];

fn topic_words(subtopic: &str) -> Vec<String> {
    subtopic
        .split(|c: char| !c.is_alphanumeric())
        .map(str::to_lowercase)
        .filter(|w| w.chars().count() >= 2 && !GENERIC_TOPIC_WORDS.contains(&w.as_str()))
        .collect()
}

pub fn shares_topic(a: Option<&str>, b: Option<&str>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => {
            let left = topic_words(a);
            topic_words(b).iter().any(|w| left.contains(w))
        }
        _ => false,
    }
}

pub fn local_matches(candidates: &[Nearby], own: i64, own_subtopic: Option<&str>, floors: Floors, limit: usize) -> Vec<(i64, f32)> {
    let close_enough = |c: &Nearby| {
        c.similarity >= floors.any || (c.similarity >= floors.same_topic && shares_topic(own_subtopic, c.subtopic.as_deref()))
    };
    let mut kept: Vec<(i64, f32)> = candidates
        .iter()
        .filter(|c| c.cluster_id != own && close_enough(c))
        .filter(|c| c.content_types.iter().any(|t| LONG_FORM.contains(&t.as_str())))
        .map(|c| (c.cluster_id, c.similarity))
        .collect();
    kept.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    kept.truncate(limit);
    kept
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_terms_table() {
        let cases: [(&str, usize, Vec<&str>); 6] = [
            (
                "US Regulators Approve SpaceX Plan to Launch One Million Satellites for Space Data Centres",
                5,
                vec!["SpaceX", "Million", "Satellites", "Space", "Data"],
            ),
            ("The FCC and the EU: why it matters", 6, vec!["FCC", "EU", "matters"]),
            ("Path of Exile 2 league delayed, delayed again", 10, vec!["2", "Path", "Exile", "league", "delayed", "again"]),
            ("Суд в Томске взыскал 5,4 миллиарда рублей", 4, vec!["5", "4", "Суд", "Томске"]),
            ("Nvidia's H200 export plan approved", 5, vec!["H200", "Nvidia's", "export"]),
            ("", 6, vec![]),
        ];
        for (headline, max, expected) in cases {
            assert_eq!(key_terms(headline, max), expected, "{headline}");
        }
    }

    #[test]
    fn search_url_is_encoded() {
        let q = search_query(&["SpaceX".to_string(), "FCC".to_string()]);
        assert_eq!(q, "SpaceX FCC (analysis OR explainer OR opinion)");
        assert_eq!(plain_query(&["SpaceX".to_string(), "FCC".to_string()]), "SpaceX FCC");
        let url = search_url(&q);
        assert!(url.starts_with("https://www.bing.com/news/search?q=SpaceX+FCC+%28analysis"), "{url}");
        assert!(url.ends_with("&format=rss&mkt=en-CA"));
    }

    #[test]
    fn publisher_url_table() {
        let cases = [
            (
                "http://www.bing.com/news/apiclick.aspx?ref=FexRss&aid=&url=https%3a%2f%2fwww.cbc.ca%2fnews%2fa-1%3futm_source%3dx&mkt=en-ca",
                Some("https://www.cbc.ca/news/a-1"),
            ),
            ("https://example.com/story?id=3&utm_medium=rss", Some("https://example.com/story?id=3")),
            ("http://www.bing.com/news/apiclick.aspx?ref=FexRss", None),
            ("not a url", None),
            ("http://www.bing.com/news/apiclick.aspx?url=javascript%3aalert(1)", None),
        ];
        for (link, expected) in cases {
            assert_eq!(publisher_url(link).as_deref(), expected, "{link}");
        }
        assert_eq!(outlet("https://www.cbc.ca/news/a"), "cbc.ca");
    }

    #[test]
    fn parse_results_decodes_and_dedupes() {
        let xml = br#"<?xml version="1.0"?><rss version="2.0" xmlns:News="https://www.bing.com/news/search?q=x&amp;format=rss"><channel><title>t</title>
<item><title>First</title><link>http://www.bing.com/news/apiclick.aspx?url=https%3a%2f%2fwww.cbc.ca%2fa</link><description>Lead one</description><pubDate>Thu, 26 Nov 2026 07:31:00 GMT</pubDate></item>
<item><title>Dupe</title><link>http://www.bing.com/news/apiclick.aspx?url=https%3a%2f%2fwww.cbc.ca%2fa%3futm_source%3drss</link></item>
<item><title>Broken</title><link>http://www.bing.com/news/apiclick.aspx?ref=x</link></item>
<item><title>Second</title><link>http://www.bing.com/news/apiclick.aspx?url=https%3a%2f%2fwww.cnet.com%2fb</link></item>
</channel></rss>"#;
        let got = parse_results(xml, 10);
        assert_eq!(got.iter().map(|r| r.title.as_str()).collect::<Vec<_>>(), vec!["First", "Second"]);
        assert_eq!(got[0].url, "https://www.cbc.ca/a");
        assert_eq!(got[0].outlet, "cbc.ca");
        assert_eq!(got[0].summary.as_deref(), Some("Lead one"));
        assert!(got[0].published_at.is_some());
        assert_eq!(parse_results(xml, 1).len(), 1);
        assert!(parse_results(b"garbage", 5).is_empty());
    }

    #[test]
    fn matching_source_by_host() {
        let sources = vec![
            (3, "https://www.cbc.ca/webfeed/rss/rss-world".to_string()),
            (7, "https://feeds.bbci.co.uk/news/world/rss.xml".to_string()),
            (2, "https://cbc.ca/other".to_string()),
            (9, "https://example.org/".to_string()),
        ];
        assert_eq!(matching_source(&sources, "https://www.cbc.ca/news/a"), Some(2));
        assert_eq!(matching_source(&sources, "https://bbci.co.uk/x"), Some(7));
        assert_eq!(matching_source(&sources, "https://www.cnet.com/x"), None);
        assert_eq!(matching_source(&sources, "nope"), None);
        assert_eq!(matching_source(&[], "https://cbc.ca/a"), None);
    }

    #[test]
    fn shares_topic_table() {
        let cases = [
            (Some("ukraine conflict"), Some("ukraine russia war"), true),
            (Some("israel-hamas conflict"), Some("ukraine russia war"), false),
            (Some("israel-hamas conflict"), Some("ukraine-russia conflict"), false),
            (Some("US iran relations"), Some("iran nuclear deal"), true),
            (Some("ukraine"), None, false),
            (None, None, false),
        ];
        for (a, b, expected) in cases {
            assert_eq!(shares_topic(a, b), expected, "{a:?} {b:?}");
        }
    }

    #[test]
    fn local_matches_keep_long_form_above_floor() {
        let n = |id, sim, types: &[&str], topic: &str| Nearby {
            cluster_id: id,
            similarity: sim,
            content_types: types.iter().map(|t| t.to_string()).collect(),
            subtopic: Some(topic.to_string()),
        };
        let floors = Floors { any: 0.6, same_topic: 0.45 };
        let cands = vec![
            n(1, 0.9, &["analysis"], "x"),
            n(2, 0.95, &["report"], "ukraine"),
            n(3, 0.7, &["opinion", "report"], "x"),
            n(4, 0.5, &["analysis"], "ukraine russia war"),
            n(5, 0.99, &["feature"], "ukraine"),
            n(6, 0.5, &["feature"], "gaza war"),
            n(7, 0.4, &["analysis"], "ukraine"),
        ];
        assert_eq!(local_matches(&cands, 5, Some("ukraine conflict"), floors, 10), vec![(1, 0.9), (3, 0.7), (4, 0.5)]);
        assert_eq!(local_matches(&cands, 5, None, floors, 10), vec![(1, 0.9), (3, 0.7)]);
        assert_eq!(local_matches(&cands, 5, Some("ukraine"), floors, 1), vec![(1, 0.9)]);
        assert!(local_matches(&[], 1, None, floors, 5).is_empty());
    }
}
