use std::time::Duration;

use news_core::extract::{
    extract_page, is_challenge, is_html, judge, needs_page, note, page_published, FetchStatus, Page,
};
use news_core::feed::clean_author;
use news_core::images::merge;
use news_core::lang::detect;
use news_core::removed::{verdict, Verdict};
use news_core::robots::{agent_token, allowed, from_response};
use news_core::schedule::{host_backoff_until, parse_retry_after, retry_delay_secs};
use news_core::wayback;
use serde::{Deserialize, Serialize};
use worker::{console_error, console_log, D1Database, Env, Result, Url};

use crate::{db, net};

const PAGE_TIMEOUT: Duration = Duration::from_secs(15);
const SMALL_TIMEOUT: Duration = Duration::from_secs(10);
const SMALL_MAX_BYTES: usize = 512_000;
const HTML_ACCEPT: &str = "text/html,application/xhtml+xml;q=0.9,*/*;q=0.5";
const MAX_IMAGES: usize = 5;
const BACKLOG_LIMIT: i64 = 100;
const RECHECK_LIMIT: i64 = 200;

#[derive(Clone, Serialize, Deserialize)]
pub struct EnrichJob {
    pub enrich: i64,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct RecheckJob {
    pub recheck: i64,
}

pub enum Outcome {
    Done,
    RetryIn(u32),
}

struct Ctx {
    db: D1Database,
    user_agent: String,
    max_bytes: usize,
    robots_ttl_secs: i64,
    wayback_max: usize,
    now: i64,
}

async fn ctx(env: &Env) -> Result<Ctx> {
    let db = db::db(env)?;
    let user_agent: String = db::setting(&db, "user_agent").await?;
    let max_bytes: usize = db::setting(&db, "page_max_bytes").await?;
    let robots_ttl_hours: i64 = db::setting(&db, "robots_ttl_hours").await?;
    let wayback_max: usize = db::setting(&db, "wayback_max_snapshots").await?;
    Ok(Ctx {
        db,
        user_agent,
        max_bytes,
        robots_ttl_secs: robots_ttl_hours * 3600,
        wayback_max,
        now: crate::ingest::now(),
    })
}

fn host_and_path(url: &str) -> Option<(String, String)> {
    let u = Url::parse(url).ok()?;
    let host = u.host_str()?.to_string();
    let path = match u.query() {
        Some(q) => format!("{}?{q}", u.path()),
        None => u.path().to_string(),
    };
    Some((host, path))
}

enum Robots {
    Allowed,
    Disallowed,
    Unavailable,
}

async fn robots_check(c: &Ctx, host: &str, path: &str, cached: Option<&db::HostRow>) -> Result<Robots> {
    let fresh = cached.and_then(|h| {
        let current = h.robots_fetched_at.is_some_and(|t| c.now - t < c.robots_ttl_secs);
        current.then(|| h.robots_txt.clone()).flatten()
    });
    let body = match fresh {
        Some(b) => b,
        None => {
            let url = format!("https://{host}/robots.txt");
            let resp = net::get(&url, &c.user_agent, "text/plain", SMALL_TIMEOUT, SMALL_MAX_BYTES).await;
            let (status, text) = match &resp {
                Ok(f) => (Some(f.status), f.text()),
                Err(_) => (None, String::new()),
            };
            match from_response(status, &text) {
                Some(b) => {
                    db::save_robots(&c.db, host, &b, c.now).await?;
                    b
                }
                None => return Ok(Robots::Unavailable),
            }
        }
    };
    Ok(if allowed(&body, agent_token(&c.user_agent), path) {
        Robots::Allowed
    } else {
        Robots::Disallowed
    })
}

enum Gate {
    Go,
    Stop(Outcome),
}

async fn gate(c: &Ctx, id: i64, url: &str, on_robots: Option<&str>) -> Result<Gate> {
    let Some((host, path)) = host_and_path(url) else {
        return Ok(Gate::Stop(Outcome::Done));
    };
    let host_row = db::host(&c.db, &host).await?;
    if let Some(delay) = host_row.as_ref().and_then(|h| retry_delay_secs(h.blocked_until, c.now)) {
        return Ok(Gate::Stop(Outcome::RetryIn(delay)));
    }
    match robots_check(c, &host, &path, host_row.as_ref()).await? {
        Robots::Allowed => Ok(Gate::Go),
        Robots::Disallowed => {
            match on_robots {
                Some(status) => db::save_fetch_status(&c.db, id, status, Some("robots")).await?,
                None => db::mark_checked(&c.db, id, c.now, false).await?,
            }
            Ok(Gate::Stop(Outcome::Done))
        }
        Robots::Unavailable => {
            let until = host_backoff_until(None, c.now);
            db::block_host(&c.db, &host, until).await?;
            if let Some(status) = on_robots {
                db::save_fetch_status(&c.db, id, status, Some("robots unavailable")).await?;
            }
            let delay = retry_delay_secs(until, c.now).unwrap_or(0);
            Ok(Gate::Stop(Outcome::RetryIn(delay)))
        }
    }
}

async fn note_rate_limit(c: &Ctx, url: &str, f: &net::Fetched) -> Result<()> {
    if !matches!(f.status, 429 | 503) {
        return Ok(());
    }
    let Some((host, _)) = host_and_path(url) else {
        return Ok(());
    };
    let retry = f.retry_after.as_deref().and_then(|h| parse_retry_after(h, c.now));
    db::block_host(&c.db, &host, host_backoff_until(retry, c.now)).await
}

pub async fn enrich(env: &Env, job: &EnrichJob) -> Result<Outcome> {
    let c = ctx(env).await?;
    let Some(row) = db::enrich_row(&c.db, job.enrich).await? else {
        return Ok(Outcome::Done);
    };
    if row.content_origin != "feed" {
        return Ok(Outcome::Done);
    }
    if let Gate::Stop(o) = gate(&c, row.id, &row.url, Some(FetchStatus::Blocked.as_str())).await? {
        return Ok(o);
    }

    let fetched = match net::get(&row.url, &c.user_agent, HTML_ACCEPT, PAGE_TIMEOUT, c.max_bytes).await {
        Ok(f) => f,
        Err(e) => {
            console_error!("enrich: article_id={} fetch failed: {e}", row.id);
            let msg = format!("fetch failed: {e}");
            db::save_fetch_status(&c.db, row.id, FetchStatus::Excerpt.as_str(), Some(&msg)).await?;
            return Ok(Outcome::Done);
        }
    };
    note_rate_limit(&c, &row.url, &fetched).await?;
    let removed = verdict(fetched.status, &fetched.final_url, &row.url) == Verdict::Removed;
    let excerpt_chars = row.content_text.as_deref().map_or(0, |t| t.chars().count());
    let success = (200..300).contains(&fetched.status);

    if success && (fetched.too_large || !is_html(fetched.content_type.as_deref())) {
        let msg = if fetched.too_large { "page too large" } else { "not an html page" };
        db::save_fetch_status(&c.db, row.id, FetchStatus::Excerpt.as_str(), Some(msg)).await?;
        db::mark_checked(&c.db, row.id, c.now, removed).await?;
        return Ok(Outcome::Done);
    }

    let html = fetched.text();
    let challenge = is_challenge(&html);
    let page = if success && !removed { extract_page(&html, &fetched.final_url) } else { Page::default() };
    let status = judge(
        fetched.status,
        challenge,
        page.text.chars().count(),
        excerpt_chars,
        row.source_paywalled != 0,
        removed,
    );
    console_log!("enrich: article_id={} http {} -> {}", row.id, fetched.status, status.as_str());

    if status == FetchStatus::Ok {
        return save_page(&c, &row, &page).await.map(|_| Outcome::Done);
    }
    let msg = note(status, fetched.status, challenge, removed);
    db::save_fetch_status(&c.db, row.id, status.as_str(), msg.as_deref()).await?;
    db::mark_checked(&c.db, row.id, c.now, removed).await?;
    if wayback::allowed(removed, row.source_paywalled != 0, status) {
        try_wayback(&c, row.id, &row.url, excerpt_chars, row.source_language.as_deref()).await;
    }
    Ok(Outcome::Done)
}

async fn save_page(c: &Ctx, row: &db::EnrichRow, page: &Page) -> Result<()> {
    let fallback = page.language.as_deref().or(row.source_language.as_deref());
    let language = detect(&page.text, fallback);
    let images = merge(&db::parse_images(row.images_json.as_deref()), &page.images, MAX_IMAGES);
    let images_json = serde_json::to_string(&images).unwrap_or_else(|_| "[]".into());
    let author_id = match (row.author_id, page.author.as_deref().and_then(clean_author)) {
        (None, Some(a)) => db::author_id_for(&c.db, &a).await?,
        _ => None,
    };
    db::save_extracted(
        &c.db,
        &db::Extracted {
            id: row.id,
            content_text: &page.text,
            word_count: page.text.split_whitespace().count() as i64,
            language: language.as_deref(),
            images_json: &images_json,
            author_id,
            published_at: page_published(row.published_at, row.fetched_at, page.published_at),
            now: c.now,
        },
    )
    .await
}

pub async fn recheck(env: &Env, job: &RecheckJob) -> Result<Outcome> {
    let c = ctx(env).await?;
    let Some(row) = db::enrich_row(&c.db, job.recheck).await? else {
        return Ok(Outcome::Done);
    };
    if row.removed_at.is_some() {
        return Ok(Outcome::Done);
    }
    if let Gate::Stop(o) = gate(&c, row.id, &row.url, None).await? {
        return Ok(o);
    }
    let fetched = match net::get(&row.url, &c.user_agent, HTML_ACCEPT, PAGE_TIMEOUT, c.max_bytes).await {
        Ok(f) => f,
        Err(e) => {
            console_error!("recheck: article_id={} fetch failed: {e}", row.id);
            db::mark_checked(&c.db, row.id, c.now, false).await?;
            return Ok(Outcome::Done);
        }
    };
    note_rate_limit(&c, &row.url, &fetched).await?;
    let removed = verdict(fetched.status, &fetched.final_url, &row.url) == Verdict::Removed;
    db::mark_checked(&c.db, row.id, c.now, removed).await?;
    let status = FetchStatus::parse(&row.fetch_status).unwrap_or(FetchStatus::Ok);
    if removed {
        console_log!("recheck: article_id={} removed by publisher", row.id);
    }
    if wayback::allowed(removed, row.source_paywalled != 0, status) {
        let excerpt_chars = row.content_text.as_deref().map_or(0, |t| t.chars().count());
        try_wayback(&c, row.id, &row.url, excerpt_chars, row.source_language.as_deref()).await;
    }
    Ok(Outcome::Done)
}

async fn get_text(c: &Ctx, url: &str, accept: &str) -> Option<String> {
    net::get(url, &c.user_agent, accept, SMALL_TIMEOUT, SMALL_MAX_BYTES)
        .await
        .ok()
        .filter(|f| (200..300).contains(&f.status))
        .map(|f| f.text())
}

async fn try_wayback(c: &Ctx, id: i64, url: &str, excerpt_chars: usize, source_lang: Option<&str>) {
    let available = get_text(c, &wayback::availability_url(url), "application/json")
        .await
        .and_then(|j| wayback::parse_available(&j, url));
    let cdx = get_text(c, &wayback::cdx_url(url, c.wayback_max), "application/json")
        .await
        .map(|j| wayback::parse_cdx(&j))
        .unwrap_or_default();
    for snap in wayback::candidates(available, cdx, c.wayback_max) {
        let Ok(f) = net::get(&snap.raw_url(), &c.user_agent, HTML_ACCEPT, PAGE_TIMEOUT, c.max_bytes).await else {
            continue;
        };
        if !(200..300).contains(&f.status) || !is_html(f.content_type.as_deref()) {
            continue;
        }
        let page = extract_page(&f.text(), &snap.original);
        if !wayback::better_than_excerpt(page.text.chars().count(), excerpt_chars) {
            continue;
        }
        let language = detect(&page.text, page.language.as_deref().or(source_lang));
        let saved = db::save_wayback(
            &c.db,
            &db::FromWayback {
                id,
                content_text: &page.text,
                word_count: page.text.split_whitespace().count() as i64,
                language: language.as_deref(),
                wayback_url: &snap.view_url(),
            },
        )
        .await;
        match saved {
            Ok(()) => console_log!("wayback: article_id={id} restored from {}", snap.timestamp),
            Err(e) => console_error!("wayback: article_id={id} save failed: {e}"),
        }
        return;
    }
    console_log!("wayback: article_id={id} no usable snapshot");
}

pub async fn enqueue_for_new(env: &Env, db: &D1Database, source_id: i64, fetched_at: i64) -> Result<usize> {
    let rows = db::new_articles(db, source_id, fetched_at).await?;
    classify_and_enqueue(env, db, rows).await
}

pub async fn enqueue_backlog(env: &Env) -> Result<usize> {
    let db = db::db(env)?;
    let rows = db::unevaluated_articles(&db, BACKLOG_LIMIT).await?;
    classify_and_enqueue(env, &db, rows).await
}

async fn classify_and_enqueue(env: &Env, db: &D1Database, rows: Vec<db::NewText>) -> Result<usize> {
    if rows.is_empty() {
        return Ok(0);
    }
    let max_chars: usize = db::setting(db, "excerpt_max_chars").await?;
    let (excerpts, full): (Vec<db::NewText>, Vec<db::NewText>) = rows
        .into_iter()
        .partition(|r| needs_page(r.content_text.as_deref(), max_chars));
    let excerpt_ids: Vec<i64> = excerpts.iter().map(|r| r.id).collect();
    let full_ids: Vec<i64> = full.iter().map(|r| r.id).collect();
    db::mark_evaluated(db, &excerpt_ids, &full_ids).await?;
    let jobs: Vec<EnrichJob> = excerpt_ids.iter().map(|&enrich| EnrichJob { enrich }).collect();
    for chunk in jobs.chunks(100) {
        env.queue("ENRICH")?.send_batch(chunk.to_vec()).await?;
    }
    Ok(jobs.len())
}

pub async fn enqueue_rechecks(env: &Env) -> Result<usize> {
    let db = db::db(env)?;
    let days: i64 = db::setting(&db, "recheck_days").await?;
    let ids = db::recheck_candidates(&db, crate::ingest::now(), days, RECHECK_LIMIT).await?;
    let jobs: Vec<RecheckJob> = ids.into_iter().map(|recheck| RecheckJob { recheck }).collect();
    for chunk in jobs.chunks(100) {
        env.queue("ENRICH")?.send_batch(chunk.to_vec()).await?;
    }
    Ok(jobs.len())
}

const LANGUAGE_BACKFILL_LIMIT: i64 = 200;

pub async fn backfill_languages(env: &Env) -> Result<usize> {
    let db = db::db(env)?;
    let rows = db::undetected_languages(&db, LANGUAGE_BACKFILL_LIMIT).await?;
    let detected: Vec<(i64, Option<String>)> = rows
        .iter()
        .map(|r| {
            let lang = news_core::lang::detect_article(&r.title, r.text.as_deref().unwrap_or(""), r.source_language.as_deref());
            (r.id, lang)
        })
        .collect();
    db::save_languages(&db, &detected).await?;
    Ok(detected.len())
}

pub async fn polite_get(env: &Env, url: &str, accept: &str) -> Result<Option<net::Fetched>> {
    let c = ctx(env).await?;
    let Some((host, path)) = host_and_path(url) else {
        return Ok(None);
    };
    let host_row = db::host(&c.db, &host).await?;
    if host_row.as_ref().and_then(|h| retry_delay_secs(h.blocked_until, c.now)).is_some() {
        return Ok(None);
    }
    match robots_check(&c, &host, &path, host_row.as_ref()).await? {
        Robots::Allowed => net::get(url, &c.user_agent, accept, SMALL_TIMEOUT, c.max_bytes).await.map(Some),
        Robots::Disallowed | Robots::Unavailable => Ok(None),
    }
}
