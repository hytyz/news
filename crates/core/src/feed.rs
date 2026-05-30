use std::collections::HashSet;

use crate::extract::html_to_text;
use crate::url::{canonicalize, url_hash};

const MAX_IMAGES: usize = 5;

#[derive(Debug, Clone, PartialEq)]
pub struct NewArticle {
    pub url: String,
    pub url_hash: String,
    pub guid: Option<String>,
    pub title: String,
    pub published_at: i64,
    pub author: Option<Author>,
    pub content_text: Option<String>,
    pub word_count: i64,
    pub images: Vec<String>,
    pub language: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Author {
    pub display_name: String,
    pub name_normalized: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FeedError {
    Parse(String),
}

impl std::fmt::Display for FeedError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FeedError::Parse(e) => write!(f, "feed parse error: {e}"),
        }
    }
}

impl std::error::Error for FeedError {}

pub fn parse(
    bytes: &[u8],
    feed_url: &str,
    fetched_at: i64,
    fallback_lang: Option<&str>,
) -> Result<Vec<NewArticle>, FeedError> {
    let feed = feed_rs::parser::Builder::new()
        .base_uri(Some(feed_url))
        .build()
        .parse(bytes)
        .map_err(|e| FeedError::Parse(e.to_string()))?;

    let mut seen = HashSet::new();
    Ok(feed
        .entries
        .into_iter()
        .filter_map(|entry| to_article(entry, feed_url, fetched_at, fallback_lang))
        .filter(|a| seen.insert(a.url_hash.clone()))
        .collect())
}

fn to_article(
    entry: feed_rs::model::Entry,
    feed_url: &str,
    fetched_at: i64,
    fallback_lang: Option<&str>,
) -> Option<NewArticle> {
    let url = pick_link(&entry.links, feed_url)?;
    let content_text = entry
        .content
        .as_ref()
        .and_then(|c| c.body.as_deref())
        .map(html_to_text)
        .filter(|t| !t.is_empty())
        .or_else(|| {
            entry
                .summary
                .as_ref()
                .map(|s| html_to_text(&s.content))
                .filter(|t| !t.is_empty())
        });
    let title = entry
        .title
        .as_ref()
        .map(|t| html_to_text(&t.content).replace("\n\n", " "))
        .filter(|t| !t.is_empty())
        .or_else(|| content_text.as_deref().map(|c| crate::extract::snippet(c, 100)))
        .unwrap_or_else(|| "untitled".to_string());
    let published_at = entry
        .published
        .as_ref()
        .or(entry.updated.as_ref())
        .map(|d| d.timestamp().as_second())
        .map_or(fetched_at, |t| t.min(fetched_at));

    let language = crate::lang::detect_article(&title, content_text.as_deref().unwrap_or(""), fallback_lang);

    Some(NewArticle {
        language,
        url_hash: url_hash(&url),
        url,
        guid: Some(entry.id.clone()).filter(|id| !id.is_empty()),
        title,
        published_at,
        author: entry
            .authors
            .iter()
            .filter_map(|p| p.name.as_deref())
            .find_map(clean_author),
        word_count: content_text
            .as_deref()
            .map_or(0, |t| t.split_whitespace().count() as i64),
        content_text,
        images: images(&entry.media, feed_url),
    })
}

fn pick_link(links: &[feed_rs::model::Link], feed_url: &str) -> Option<String> {
    links
        .iter()
        .find(|l| l.rel.as_deref().is_none_or(|r| r == "alternate"))
        .or_else(|| links.first())
        .and_then(|l| resolve(&l.href, feed_url))
}

fn resolve(href: &str, base: &str) -> Option<String> {
    canonicalize(href).ok().or_else(|| {
        url::Url::parse(base)
            .ok()?
            .join(href.trim())
            .ok()
            .and_then(|u| canonicalize(u.as_str()).ok())
    })
}

fn images(media: &[feed_rs::model::MediaObject], feed_url: &str) -> Vec<String> {
    let from_content = media.iter().flat_map(|m| {
        m.content.iter().filter_map(|c| {
            let is_image = c
                .content_type
                .as_ref()
                .is_none_or(|t| t.to_string().starts_with("image/"));
            c.url.as_ref().filter(|_| is_image).map(|u| u.to_string())
        })
    });
    let from_thumbs = media
        .iter()
        .flat_map(|m| m.thumbnails.iter().map(|t| t.image.uri.clone()));

    let mut seen = HashSet::new();
    from_content
        .chain(from_thumbs)
        .filter_map(|u| resolve(&u, feed_url))
        .filter(|u| seen.insert(u.clone()))
        .take(MAX_IMAGES)
        .collect()
}

pub fn clean_author(raw: &str) -> Option<Author> {
    let raw = raw.trim();
    let name = match (raw.find('('), raw.rfind(')')) {
        (Some(open), Some(close)) if raw[..open].contains('@') && close > open => {
            &raw[open + 1..close]
        }
        _ => raw,
    };
    let display = name.split_whitespace().collect::<Vec<_>>().join(" ");
    let display = display.strip_prefix("By ").or_else(|| display.strip_prefix("by ")).unwrap_or(&display);
    if display.is_empty() || display.contains('@') {
        return None;
    }
    Some(Author {
        display_name: display.to_string(),
        name_normalized: display.to_lowercase(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const FEED_URL: &str = "https://example.com/feed.xml";
    const NOW: i64 = 1_800_000_000;

    fn rss(items: &str) -> Vec<u8> {
        format!(
            r#"<?xml version="1.0"?><rss version="2.0"
                xmlns:media="http://search.yahoo.com/mrss/"
                xmlns:content="http://purl.org/rss/1.0/modules/content/"
                xmlns:dc="http://purl.org/dc/elements/1.1/">
              <channel><title>T</title>{items}</channel></rss>"#
        )
        .into_bytes()
    }

    #[test]
    fn full_rss_item() {
        let bytes = rss(r#"<item>
            <title>Tom &amp;amp; Jerry</title>
            <link>https://example.com/a?utm_source=rss#x</link>
            <guid>abc-1</guid>
            <pubDate>Thu, 14 Jan 2027 08:00:00 GMT</pubDate>
            <dc:creator>Jane  Doe</dc:creator>
            <description>Short summary</description>
            <content:encoded><![CDATA[<p>First para.</p><p>Second &amp; last.</p>]]></content:encoded>
            <media:content url="https://cdn.example.com/1.jpg" medium="image" type="image/jpeg"/>
          </item>"#);
        let got = parse(&bytes, FEED_URL, NOW, None).expect("parses");
        assert_eq!(got.len(), 1);
        let a = &got[0];
        assert_eq!(a.url, "https://example.com/a");
        assert_eq!(a.url_hash, url_hash("https://example.com/a"));
        assert_eq!(a.guid.as_deref(), Some("abc-1"));
        assert_eq!(a.title, "Tom & Jerry");
        assert_eq!(a.published_at, NOW - 86_400);
        assert_eq!(a.content_text.as_deref(), Some("First para.\n\nSecond & last."));
        assert_eq!(a.word_count, 5);
        assert_eq!(
            a.author,
            Some(Author { display_name: "Jane Doe".into(), name_normalized: "jane doe".into() })
        );
        assert_eq!(a.images, vec!["https://cdn.example.com/1.jpg".to_string()]);
    }

    #[test]
    fn atom_entry() {
        let bytes = br#"<?xml version="1.0"?>
          <feed xmlns="http://www.w3.org/2005/Atom"><title>T</title><id>f</id>
            <updated>2027-01-14T00:00:00Z</updated>
            <entry><title>Atom item</title><id>urn:1</id>
              <link rel="alternate" href="https://example.com/atom"/>
              <link rel="replies" href="https://example.com/atom/comments"/>
              <updated>2027-01-14T00:00:00Z</updated>
              <author><name>Ann</name></author>
              <summary>Sum</summary>
            </entry></feed>"#;
        let got = parse(bytes, FEED_URL, NOW, None).expect("parses");
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].url, "https://example.com/atom");
        assert_eq!(got[0].content_text.as_deref(), Some("Sum"));
        assert_eq!(got[0].author.as_ref().map(|a| a.display_name.as_str()), Some("Ann"));
    }

    #[test]
    fn edge_cases() {
        let bytes = rss(r#"
            <item><title>no link</title></item>
            <item><title>relative</title><link>/rel/path</link></item>
            <item><title>dup 1</title><link>https://example.com/d?utm_medium=x</link></item>
            <item><title>dup 2</title><link>https://example.com/d</link></item>
            <item><title>future</title><link>https://example.com/f</link>
                  <pubDate>Fri, 01 Jan 2100 00:00:00 GMT</pubDate></item>
            <item><link>https://example.com/untitled</link></item>
            <item><link>https://example.com/titled-by-body</link>
                  <description>Body becomes the title</description></item>
        "#);
        let got = parse(&bytes, FEED_URL, NOW, None).expect("parses");
        let urls: Vec<&str> = got.iter().map(|a| a.url.as_str()).collect();
        assert_eq!(
            urls,
            [
                "https://example.com/rel/path",
                "https://example.com/d",
                "https://example.com/f",
                "https://example.com/untitled",
                "https://example.com/titled-by-body",
            ]
        );
        assert_eq!(got[1].title, "dup 1", "first duplicate wins");
        assert_eq!(got[2].published_at, NOW, "future dates are capped");
        assert_eq!(got[0].published_at, NOW, "missing date = fetch time");
        assert_eq!(got[3].title, "untitled");
        assert_eq!(got[4].title, "Body becomes the title");
        assert_eq!(got[3].content_text, None);
        assert_eq!(got[3].word_count, 0);
    }

    #[test]
    fn language_detected_with_fallback() {
        let bytes = rss(r#"
            <item><title>Центробанк повысил ставку</title><link>https://example.com/ru</link>
                  <description>Центральный банк в среду снова повысил процентные ставки, сославшись на устойчивую инфляцию.</description></item>
            <item><title>Hi</title><link>https://example.com/short</link></item>
        "#);
        let got = parse(&bytes, FEED_URL, NOW, Some("en")).expect("parses");
        assert_eq!(got[0].language.as_deref(), Some("ru"));
        assert_eq!(got[1].language.as_deref(), Some("en"));
        let none = parse(&bytes, FEED_URL, NOW, None).expect("parses");
        assert_eq!(none[1].language, None);
    }

    #[test]
    fn empty_and_invalid() {
        assert_eq!(parse(&rss(""), FEED_URL, NOW, None), Ok(vec![]));
        assert!(matches!(parse(b"", FEED_URL, NOW, None), Err(FeedError::Parse(_))));
        assert!(matches!(parse(b"<html>not a feed</html>", FEED_URL, NOW, None), Err(FeedError::Parse(_))));
    }

    #[test]
    fn clean_author_table() {
        let cases = [
            ("Jane Doe", Some("Jane Doe")),
            ("  Jane   Doe ", Some("Jane Doe")),
            ("By Jane Doe", Some("Jane Doe")),
            ("jane@example.com (Jane Doe)", Some("Jane Doe")),
            ("jane@example.com", None),
            ("", None),
            ("Reuters (Staff)", Some("Reuters (Staff)")),
            ("Анна Иванова", Some("Анна Иванова")),
        ];
        for (input, expected) in cases {
            assert_eq!(
                clean_author(input).map(|a| a.display_name),
                expected.map(String::from),
                "input: {input:?}"
            );
        }
        assert_eq!(
            clean_author("Анна Иванова").map(|a| a.name_normalized),
            Some("анна иванова".to_string())
        );
    }
}
