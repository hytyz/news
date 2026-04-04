use std::collections::HashSet;

use crate::extract::html_to_text;
use crate::url::url_hash;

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
        .filter_map(|entry| to_article(entry, feed_url, fetched_at))
        .filter(|a| seen.insert(a.url_hash.clone()))
        .collect())
}

fn to_article(
    entry: feed_rs::model::Entry,
    feed_url: &str,
    fetched_at: i64,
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

    Some(NewArticle {
        url_hash: url_hash(&url),
        url,
        guid: Some(entry.id.clone()).filter(|id| !id.is_empty()),
        title,
        published_at,
        author: None,
        word_count: content_text
            .as_deref()
            .map_or(0, |t| t.split_whitespace().count() as i64),
        content_text,
        images: Vec::new(),
    })
}

fn pick_link(links: &[feed_rs::model::Link], _feed_url: &str) -> Option<String> {
    links.first().map(|l| l.href.clone())
}
