use news_core::analysis::{
    key_terms, local_matches, matching_source, outlet, parse_results, plain_query, publisher_url, search_query, search_url, Floors, Nearby, WebResult,
};
use news_core::embed::{decode_i8, dot};
use news_core::feed::NewArticle;
use news_core::url::url_hash;
use worker::{console_error, D1Database, Env, Result};

use crate::{db, enrich, ingest, pages, ui};

const TERMS: usize = 5;

pub struct Found {
    pub result: WebResult,
    pub known: bool,
    pub known_cluster: Option<i64>,
}

pub struct FindView {
    pub local: Vec<ui::Card>,
    pub web: Vec<Found>,
    pub web_note: Option<&'static str>,
    pub query: String,
}

async fn local(db: &D1Database, cluster_id: i64, now: i64) -> Result<Vec<ui::Card>> {
    let Some((own_bytes, own_subtopic)) = db::cluster_centroid(db, cluster_id).await? else {
        return Ok(Vec::new());
    };
    let Some(own) = decode_i8(&own_bytes) else {
        return Ok(Vec::new());
    };
    let days: i64 = db::setting(db, "analysis_window_days").await?;
    let floors = Floors {
        any: db::setting(db, "analysis_similarity").await?,
        same_topic: db::setting(db, "analysis_topic_similarity").await?,
    };
    let limit: usize = db::setting(db, "analysis_local_limit").await?;
    let candidates: Vec<Nearby> = db::long_form_centroids(db, now - days * 86_400)
        .await?
        .into_iter()
        .filter_map(|r| {
            let v = decode_i8(&r.centroid)?;
            Some(Nearby { cluster_id: r.id, similarity: dot(&own, &v), content_types: r.content_types, subtopic: r.subtopic })
        })
        .collect();
    let ids: Vec<i64> = local_matches(&candidates, cluster_id, own_subtopic.as_deref(), floors, limit).into_iter().map(|(id, _)| id).collect();
    let rows = db::cards_by_id(db, &ids).await?;
    let mut cards = pages::cards(db, &rows, &[]).await?;
    cards.sort_by_key(|c| ids.iter().position(|id| *id == c.id));
    Ok(cards)
}

async fn web(env: &Env, db: &D1Database, query: &str) -> Result<(Vec<Found>, Option<&'static str>)> {
    let limit: usize = db::setting(db, "analysis_web_limit").await?;
    let fetched = match enrich::polite_get(env, &search_url(query), "application/rss+xml, application/xml").await {
        Ok(Some(f)) if (200..300).contains(&f.status) => f,
        Ok(Some(f)) => {
            console_error!("analysis: search returned http {}", f.status);
            return Ok((Vec::new(), Some("the web search did not answer right now")));
        }
        Ok(None) => return Ok((Vec::new(), Some("the web search is not available to automated readers right now"))),
        Err(e) => {
            console_error!("analysis: search failed: {e}");
            return Ok((Vec::new(), Some("the web search did not answer right now")));
        }
    };
    let results = parse_results(&fetched.body, limit);
    let hashes: Vec<String> = results.iter().map(|r| r.url_hash.clone()).collect();
    let known = db::known_urls(db, &hashes).await?;
    let found = results
        .into_iter()
        .map(|r| {
            let hit = known.iter().find(|k| k.url_hash == r.url_hash);
            Found { known: hit.is_some(), known_cluster: hit.and_then(|k| k.cluster_id), result: r }
        })
        .collect();
    Ok((found, None))
}

pub async fn find(env: &Env, cluster_id: i64, headline: &str) -> Result<FindView> {
    let db = db::db(env)?;
    let now = ingest::now();
    let terms = key_terms(headline, TERMS);
    let local = local(&db, cluster_id, now).await?;
    let mut query = search_query(&terms);
    let (mut web, mut web_note) = web(env, &db, &query).await?;
    if web.is_empty() && web_note.is_none() {
        query = plain_query(&terms);
        (web, web_note) = self::web(env, &db, &query).await?;
    }
    Ok(FindView { local, web, web_note, query })
}

pub enum Added {
    Attached,
    AlreadyKnown(i64),
    Invalid,
}

pub async fn add(env: &Env, cluster_id: i64, link: &str, title: &str, summary: Option<&str>, published_at: Option<i64>) -> Result<Added> {
    let db = db::db(env)?;
    let now = ingest::now();
    let Some(url) = publisher_url(link) else {
        return Ok(Added::Invalid);
    };
    let title = title.trim();
    if title.is_empty() {
        return Ok(Added::Invalid);
    }
    let hash = url_hash(&url);
    if let Some(k) = db::known_urls(&db, std::slice::from_ref(&hash)).await?.into_iter().next() {
        return Ok(Added::AlreadyKnown(k.cluster_id.unwrap_or(cluster_id)));
    }
    let host = outlet(&url);
    let source_id = match matching_source(&db::source_urls(&db).await?, &url) {
        Some(id) => id,
        None => match db::found_source(&db, &host, &format!("https://{host}/")).await? {
            Some(id) => id,
            None => return Ok(Added::Invalid),
        },
    };
    let text = summary.map(str::to_string).filter(|s| !s.trim().is_empty());
    let article = NewArticle {
        language: news_core::lang::detect_article(title, text.as_deref().unwrap_or(""), None),
        url_hash: hash.clone(),
        url,
        guid: None,
        title: title.to_string(),
        published_at: published_at.unwrap_or(now).min(now),
        author: None,
        word_count: text.as_deref().map_or(0, |t| t.split_whitespace().count() as i64),
        content_text: text,
        images: Vec::new(),
    };
    db::insert_articles(&db, source_id, now, std::slice::from_ref(&article)).await?;
    Ok(match db::attach_article(&db, &hash, cluster_id, now).await? {
        Some(_) => Added::Attached,
        None => Added::Invalid,
    })
}
