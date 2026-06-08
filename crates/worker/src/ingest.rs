use std::time::Duration;

use news_core::feed;
use news_core::schedule::{next_after, outcome_for_status, parse_retry_after, FetchOutcome};
use serde::{Deserialize, Serialize};
use worker::{console_error, console_log, D1Database, Env, Result};

use crate::db::{self, FetchRecord};
use crate::net::{self, Fetched};

#[derive(Clone, Serialize, Deserialize)]
pub struct IngestJob {
    pub source_id: i64,
}

pub fn now() -> i64 {
    (worker::Date::now().as_millis() / 1000) as i64
}

pub async fn enqueue_due(env: &Env) -> Result<usize> {
    let ids = db::claim_due_sources(&db::db(env)?, now()).await?;
    if ids.is_empty() {
        return Ok(0);
    }
    let jobs: Vec<IngestJob> = ids.iter().map(|&source_id| IngestJob { source_id }).collect();
    let count = jobs.len();
    for chunk in jobs.chunks(100) {
        env.queue("INGEST")?.send_batch(chunk.to_vec()).await?;
    }
    Ok(count)
}

const FEED_TIMEOUT: Duration = Duration::from_secs(20);
const FEED_ACCEPT: &str =
    "application/rss+xml, application/atom+xml, application/feed+json, application/xml;q=0.9, */*;q=0.8";

async fn conditional_get(
    url: &str,
    user_agent: &str,
    etag: Option<&str>,
    last_modified: Option<&str>,
    max_bytes: usize,
) -> Result<Fetched> {
    let conditional = [("If-None-Match", etag), ("If-Modified-Since", last_modified)];
    let headers: Vec<(&str, &str)> = [("User-Agent", user_agent), ("Accept", FEED_ACCEPT)]
        .into_iter()
        .chain(conditional.into_iter().filter_map(|(k, v)| v.map(|v| (k, v))))
        .collect();
    net::get_with(url, &headers, FEED_TIMEOUT, max_bytes).await
}

pub async fn process(env: &Env, job: &IngestJob) -> Result<()> {
    let db = db::db(env)?;
    let Some(source) = db::source_for_fetch(&db, job.source_id).await? else {
        console_log!("ingest: source_id={} no longer exists, skipping", job.source_id);
        return Ok(());
    };
    if source.enabled == 0 {
        return Ok(());
    }
    let user_agent: String = db::setting(&db, "user_agent").await?;
    let max_backoff: i64 = db::setting(&db, "max_backoff_minutes").await?;
    let max_bytes: usize = db::setting(&db, "page_max_bytes").await?;
    let at = now();

    let fetched = conditional_get(
        &source.url,
        &user_agent,
        source.etag.as_deref(),
        source.last_modified.as_deref(),
        max_bytes,
    )
    .await;

    match fetched {
        Err(e) => {
            let msg = format!("fetch failed: {e}");
            console_error!("ingest: source_id={} {}: {msg}", source.id, source.name);
            failure(&db, &source, at, None, &msg, FetchOutcome::Failed, max_backoff).await
        }
        Ok(f) if f.too_large => {
            let msg = format!("feed larger than {max_bytes} bytes");
            console_error!("ingest: source_id={} {}: {msg}", source.id, source.name);
            failure(&db, &source, at, Some(f.status), &msg, FetchOutcome::Failed, max_backoff).await
        }
        Ok(f) => {
            let retry = f.retry_after.as_deref().and_then(|h| parse_retry_after(h, at));
            match outcome_for_status(f.status, retry) {
                FetchOutcome::Fresh => store(env, &db, &source, at, f, max_backoff).await,
                FetchOutcome::NotModified => {
                    let next = next_after(
                        FetchOutcome::NotModified,
                        source.fetch_interval_min,
                        source.consecutive_failures,
                        max_backoff,
                        at,
                    );
                    db::record_fetch(
                        &db,
                        &FetchRecord {
                            source_id: source.id,
                            at,
                            http_status: Some(304),
                            items_new: 0,
                            error: None,
                            next,
                            etag: None,
                            last_modified: None,
                        },
                    )
                    .await
                }
                outcome => {
                    let msg = format!("http {}", f.status);
                    console_error!("ingest: source_id={} {}: {msg}", source.id, source.name);
                    failure(&db, &source, at, Some(f.status), &msg, outcome, max_backoff).await
                }
            }
        }
    }
}

async fn store(
    env: &Env,
    db: &D1Database,
    source: &db::SourceForFetch,
    at: i64,
    f: Fetched,
    max_backoff: i64,
) -> Result<()> {
    match feed::parse(&f.body, &source.url, at, source.language.as_deref()) {
        Err(e) => {
            let msg = e.to_string();
            console_error!("ingest: source_id={} {}: {msg}", source.id, source.name);
            failure(db, source, at, Some(f.status), &msg, FetchOutcome::Failed, max_backoff).await
        }
        Ok(articles) => {
            let items_new = db::insert_articles(db, source.id, at, &articles).await?;
            db::link_new_clusters(db).await?;
            if let Err(e) = crate::enrich::enqueue_for_new(env, db, source.id, at).await {
                console_error!("ingest: source_id={} enqueue enrich failed: {e}", source.id);
            }
            let next = next_after(
                FetchOutcome::Fresh,
                source.fetch_interval_min,
                source.consecutive_failures,
                max_backoff,
                at,
            );
            console_log!(
                "ingest: source_id={} {}: {} items, {} new",
                source.id,
                source.name,
                articles.len(),
                items_new
            );
            db::record_fetch(
                db,
                &FetchRecord {
                    source_id: source.id,
                    at,
                    http_status: Some(i64::from(f.status)),
                    items_new,
                    error: None,
                    next,
                    etag: f.etag.as_deref(),
                    last_modified: f.last_modified.as_deref(),
                },
            )
            .await
        }
    }
}

async fn failure(
    db: &D1Database,
    source: &db::SourceForFetch,
    at: i64,
    status: Option<u16>,
    msg: &str,
    outcome: FetchOutcome,
    max_backoff: i64,
) -> Result<()> {
    let next = next_after(
        outcome,
        source.fetch_interval_min,
        source.consecutive_failures,
        max_backoff,
        at,
    );
    db::record_fetch(
        db,
        &FetchRecord {
            source_id: source.id,
            at,
            http_status: status.map(i64::from),
            items_new: 0,
            error: Some(msg),
            next,
            etag: None,
            last_modified: None,
        },
    )
    .await
}
