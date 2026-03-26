use sha2::{Digest, Sha256};
use url::Url;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UrlError {
    Invalid(String),
    UnsupportedScheme(String),
}

impl std::fmt::Display for UrlError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            UrlError::Invalid(e) => write!(f, "invalid url: {e}"),
            UrlError::UnsupportedScheme(s) => write!(f, "unsupported scheme: {s}"),
        }
    }
}

impl std::error::Error for UrlError {}

const TRACKING_PARAMS: [&str; 17] = [
    "fbclid", "gclid", "dclid", "msclkid", "yclid", "igshid", "mc_cid", "mc_eid", "_ga",
    "ref", "ref_src", "cmpid", "ncid", "ocid", "sr_share", "at_medium", "at_campaign",
];

fn is_tracking(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    key.starts_with("utm_") || TRACKING_PARAMS.contains(&key.as_str())
}

pub fn canonicalize(raw: &str) -> Result<String, UrlError> {
    let mut url = Url::parse(raw.trim()).map_err(|e| UrlError::Invalid(e.to_string()))?;
    match url.scheme() {
        "http" | "https" => {}
        other => return Err(UrlError::UnsupportedScheme(other.to_string())),
    }
    url.set_fragment(None);

    let mut kept: Vec<(String, String)> = url
        .query_pairs()
        .filter(|(k, _)| !is_tracking(k))
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    kept.sort();

    if kept.is_empty() {
        url.set_query(None);
    } else {
        url.query_pairs_mut().clear().extend_pairs(kept);
    }
    Ok(url.into())
}

pub fn url_hash(canonical: &str) -> String {
    Sha256::digest(canonical.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonicalize_table() {
        let cases = [
            ("https://Example.COM/a", "https://example.com/a"),
            ("https://example.com/a#comments", "https://example.com/a"),
            ("https://example.com:443/a", "https://example.com/a"),
            ("http://example.com:80/a", "http://example.com/a"),
            ("https://example.com/a?utm_source=rss&utm_medium=feed", "https://example.com/a"),
            ("https://example.com/a?UTM_Source=x", "https://example.com/a"),
            ("https://example.com/a?id=5&fbclid=abc", "https://example.com/a?id=5"),
            ("https://example.com/a?b=2&a=1", "https://example.com/a?a=1&b=2"),
            ("https://example.com/a?", "https://example.com/a"),
            ("  https://example.com/a  ", "https://example.com/a"),
            ("https://example.com/путь", "https://example.com/%D0%BF%D1%83%D1%82%D1%8C"),
            ("https://example.com/a/", "https://example.com/a/"),
        ];
        for (input, expected) in cases {
            assert_eq!(canonicalize(input).as_deref(), Ok(expected), "input: {input:?}");
        }
    }

    #[test]
    fn canonicalize_rejects() {
        assert!(matches!(canonicalize(""), Err(UrlError::Invalid(_))));
        assert!(matches!(canonicalize("not a url"), Err(UrlError::Invalid(_))));
        assert!(matches!(canonicalize("/relative/path"), Err(UrlError::Invalid(_))));
        assert_eq!(
            canonicalize("mailto:a@example.com"),
            Err(UrlError::UnsupportedScheme("mailto".into()))
        );
        assert_eq!(
            canonicalize("javascript:alert(1)"),
            Err(UrlError::UnsupportedScheme("javascript".into()))
        );
    }

    #[test]
    fn variants_share_a_hash() {
        let a = canonicalize("https://Example.com/a?utm_source=x#top").map(|c| url_hash(&c));
        let b = canonicalize("https://example.com/a").map(|c| url_hash(&c));
        assert_eq!(a, b);
    }

    #[test]
    fn hash_is_sha256_hex() {
        assert_eq!(
            url_hash(""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(url_hash("https://example.com/a").len(), 64);
        assert_ne!(url_hash("https://example.com/a"), url_hash("https://example.com/b"));
    }
}
