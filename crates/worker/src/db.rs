use news_core::feed::{Author, NewArticle};
use news_core::schedule::NextFetch;
use serde::de::DeserializeOwned;
use serde::Deserialize;
use worker::{D1Database, Env, Error, Result};
use worker::wasm_bindgen::JsValue;

pub fn db(env: &Env) -> Result<D1Database> {
    env.d1("DB")
}

fn int(v: i64) -> JsValue {
    JsValue::from_f64(v as f64)
}
fn text(v: &str) -> JsValue {
    JsValue::from_str(v)
}
fn opt_text(v: Option<&str>) -> JsValue {
    v.map_or(JsValue::NULL, JsValue::from_str)
}
fn opt_int(v: Option<i64>) -> JsValue {
    v.map_or(JsValue::NULL, int)
}

#[derive(Deserialize)]
struct SettingRow {
    key: String,
    value_json: String,
}

pub async fn all_settings(db: &D1Database) -> Result<Vec<(String, String)>> {
    let rows: Vec<SettingRow> = db
        .prepare("SELECT key, value_json FROM settings ORDER BY key")
        .all()
        .await?
        .results()?;
    Ok(rows.into_iter().map(|r| (r.key, r.value_json)).collect())
}

pub async fn setting<T: DeserializeOwned>(db: &D1Database, key: &str) -> Result<T> {
    let raw: Option<String> = db
        .prepare("SELECT value_json FROM settings WHERE key = ?1")
        .bind(&[text(key)])?
        .first(Some("value_json"))
        .await?;
    let raw = raw.ok_or_else(|| Error::RustError(format!("missing setting: {key}")))?;
    serde_json::from_str(&raw).map_err(|e| Error::RustError(format!("setting {key}: {e}")))
}

pub async fn claim_due_sources(db: &D1Database, now: i64) -> Result<Vec<i64>> {
    #[derive(Deserialize)]
    struct Row {
        id: i64,
    }
    let rows: Vec<Row> = db
        .prepare(
            "UPDATE sources SET next_fetch_at = ?1 + fetch_interval_min * 60
             WHERE enabled = 1 AND next_fetch_at <= ?1
             RETURNING id",
        )
        .bind(&[int(now)])?
        .all()
        .await?
        .results()?;
    Ok(rows.into_iter().map(|r| r.id).collect())
}

#[derive(Deserialize)]
pub struct SourceForFetch {
    pub id: i64,
    pub name: String,
    pub url: String,
    pub language: Option<String>,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub fetch_interval_min: i64,
    pub consecutive_failures: i64,
    pub enabled: i64,
}

pub async fn source_for_fetch(db: &D1Database, id: i64) -> Result<Option<SourceForFetch>> {
    db.prepare(
        "SELECT id, name, url, language, etag, last_modified, fetch_interval_min,
                consecutive_failures, enabled
         FROM sources WHERE id = ?1",
    )
    .bind(&[int(id)])?
    .first(None)
    .await
}

pub struct FetchRecord<'a> {
    pub source_id: i64,
    pub at: i64,
    pub http_status: Option<i64>,
    pub items_new: i64,
    pub error: Option<&'a str>,
    pub next: NextFetch,
    pub etag: Option<&'a str>,
    pub last_modified: Option<&'a str>,
}

pub async fn record_fetch(db: &D1Database, r: &FetchRecord<'_>) -> Result<()> {
    let update = db
        .prepare(
            "UPDATE sources SET
                last_status = ?2, last_fetched_at = ?3, next_fetch_at = ?4,
                consecutive_failures = ?5,
                etag = COALESCE(?6, etag),
                last_modified = COALESCE(?7, last_modified)
             WHERE id = ?1",
        )
        .bind(&[
            int(r.source_id),
            opt_int(r.http_status),
            int(r.at),
            int(r.next.next_fetch_at),
            int(r.next.consecutive_failures),
            opt_text(r.etag),
            opt_text(r.last_modified),
        ])?;
    let log = db
        .prepare(
            "INSERT INTO fetch_log (source_id, at, http_status, items_new, error)
             VALUES (?1, ?2, ?3, ?4, ?5)",
        )
        .bind(&[
            int(r.source_id),
            int(r.at),
            opt_int(r.http_status),
            int(r.items_new),
            opt_text(r.error),
        ])?;
    db.batch(vec![update, log]).await.map(|_| ())
}

async fn author_ids(db: &D1Database, authors: &[&Author]) -> Result<Vec<(String, i64)>> {
    if authors.is_empty() {
        return Ok(vec![]);
    }
    #[derive(Deserialize)]
    struct Row {
        id: i64,
        name_normalized: String,
    }
    let stmts = authors
        .iter()
        .map(|a| {
            db.prepare(
                "INSERT INTO authors (name_normalized, display_name) VALUES (?1, ?2)
                 ON CONFLICT (name_normalized) DO UPDATE SET name_normalized = excluded.name_normalized
                 RETURNING id, name_normalized",
            )
            .bind(&[text(&a.name_normalized), text(&a.display_name)])
        })
        .collect::<Result<Vec<_>>>()?;
    let results = db.batch(stmts).await?;
    results
        .iter()
        .map(|r| r.results::<Row>())
        .collect::<Result<Vec<_>>>()
        .map(|rows| {
            rows.into_iter()
                .flatten()
                .map(|r| (r.name_normalized, r.id))
                .collect()
        })
}

pub async fn insert_articles(
    db: &D1Database,
    source_id: i64,
    fetched_at: i64,
    articles: &[NewArticle],
) -> Result<i64> {
    if articles.is_empty() {
        return Ok(0);
    }
    let mut authors: Vec<&Author> = articles.iter().filter_map(|a| a.author.as_ref()).collect();
    authors.sort_by(|a, b| a.name_normalized.cmp(&b.name_normalized));
    authors.dedup_by(|a, b| a.name_normalized == b.name_normalized);
    let ids = author_ids(db, &authors).await?;
    let author_id = |a: &NewArticle| {
        a.author.as_ref().and_then(|au| {
            ids.iter()
                .find(|(name, _)| *name == au.name_normalized)
                .map(|(_, id)| *id)
        })
    };

    let stmts = articles
        .iter()
        .map(|a| {
            let images = serde_json::to_string(&a.images).unwrap_or_else(|_| "[]".into());
            db.prepare(
                "INSERT OR IGNORE INTO articles
                   (source_id, author_id, url, url_hash, guid, title, published_at,
                    fetched_at, content_text, content_origin, fetch_status, word_count, images_json)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'feed', 'ok', ?10, ?11)",
            )
            .bind(&[
                int(source_id),
                opt_int(author_id(a)),
                text(&a.url),
                text(&a.url_hash),
                opt_text(a.guid.as_deref()),
                text(&a.title),
                int(a.published_at),
                int(fetched_at),
                opt_text(a.content_text.as_deref()),
                int(a.word_count),
                text(&images),
            ])
        })
        .collect::<Result<Vec<_>>>()?;

    let results = db.batch(stmts).await?;
    Ok(results
        .iter()
        .filter_map(|r| r.meta().ok().flatten().and_then(|m| m.changes))
        .map(|c| c as i64)
        .sum())
}

#[derive(Deserialize)]
pub struct CardRow {
    pub id: i64,
    pub synth_headline: Option<String>,
    pub latest_version: Option<i64>,
    pub seen_version: Option<i64>,
    pub category: Option<String>,
    pub content_types: Option<String>,
    pub latest_at: i64,
    pub source_count: i64,
    pub state_media: i64,
    pub state_aligned: i64,
    pub paywalled: i64,
    pub opinion_default: i64,
    pub primary_source: i64,
    pub is_read: i64,
    pub saved: i64,
    pub removed: i64,
}

const FAR: i64 = 1 << 52;

macro_rules! card_columns {
    () => {
        "SELECT c.id, c.category, c.content_types, MAX(a.published_at) AS latest_at,
                (SELECT json_extract(y.body_json, '$.synthesis.headline') FROM syntheses y
                  WHERE y.cluster_id = c.id AND y.status = 'ok' ORDER BY y.version DESC LIMIT 1) AS synth_headline,
                (SELECT MAX(y.version) FROM syntheses y WHERE y.cluster_id = c.id AND y.status = 'ok') AS latest_version,
                r.last_seen_version AS seen_version,
                COUNT(DISTINCT a.source_id) AS source_count,
                MAX(s.state_media) AS state_media, MAX(s.state_aligned) AS state_aligned,
                MIN(s.paywalled) AS paywalled, MAX(s.opinion_default) AS opinion_default,
                MAX(s.primary_source) AS primary_source,
                CASE WHEN c.status = 'read' THEN 1 ELSE 0 END AS is_read,
                COALESCE(r.saved, 0) AS saved,
                MAX(a.removed_at IS NOT NULL) AS removed
         FROM clusters c
         JOIN articles a ON a.cluster_id = c.id
         JOIN sources s ON s.id = a.source_id
         LEFT JOIN reading r ON r.cluster_id = c.id"
    };
}

pub async fn latest_unread(db: &D1Database, before: Option<(i64, i64)>, limit: i64) -> Result<Vec<CardRow>> {
    let (bt, bid) = before.unwrap_or((FAR, FAR));
    db.prepare(concat!(
        card_columns!(),
        "
         WHERE c.status NOT IN ('read', 'dismissed')
         GROUP BY c.id
         HAVING (MAX(a.published_at), c.id) < (?1, ?2)
         ORDER BY latest_at DESC, c.id DESC
         LIMIT ?3"
    ))
    .bind(&[int(bt), int(bid), int(limit)])?
    .all()
    .await?
    .results()
}

#[derive(Deserialize)]
pub struct MemberRow {
    pub cluster_id: i64,
    pub id: i64,
    pub title: String,
    pub lead: Option<String>,
    pub chars: i64,
    pub content_origin: String,
    pub fetch_note: Option<String>,
    pub primary_source: i64,
    pub source_name: String,
    pub author_name: Option<String>,
}

pub async fn members(db: &D1Database, cluster_ids: &[i64]) -> Result<Vec<MemberRow>> {
    if cluster_ids.is_empty() {
        return Ok(vec![]);
    }
    let ids = serde_json::to_string(cluster_ids).map_err(|e| Error::RustError(e.to_string()))?;
    db.prepare(
        "SELECT a.cluster_id, a.id,
                COALESCE(json_extract(t.texts_json, '$[0]'), a.title) AS title,
                COALESCE(json_extract(t.texts_json, '$[1]'), substr(a.content_text, 1, 400)) AS lead,
                COALESCE(length(a.content_text), 0) AS chars, a.content_origin, a.fetch_note,
                s.primary_source, s.name AS source_name, au.display_name AS author_name
         FROM articles a
         JOIN sources s ON s.id = a.source_id
         LEFT JOIN authors au ON au.id = a.author_id
         LEFT JOIN translations t ON t.article_id = a.id AND t.scope = 'title'
         WHERE a.cluster_id IN (SELECT value FROM json_each(?1))
         ORDER BY a.published_at",
    )
    .bind(&[text(&ids)])?
    .all()
    .await?
    .results()
}

#[derive(Deserialize)]
pub struct SourceHealth {
    pub name: String,
    pub enabled: i64,
    pub last_status: Option<i64>,
    pub consecutive_failures: i64,
    pub last_fetched_at: Option<i64>,
    pub items_24h: i64,
    pub extracted_24h: i64,
    pub blocked_24h: i64,
}

pub async fn source_health(db: &D1Database, now: i64) -> Result<Vec<SourceHealth>> {
    db.prepare(
        "SELECT s.name, s.enabled, s.last_status, s.consecutive_failures, s.last_fetched_at,
                (SELECT COALESCE(SUM(f.items_new), 0) FROM fetch_log f
                  WHERE f.source_id = s.id AND f.at >= ?1) AS items_24h,
                (SELECT COUNT(*) FROM articles a
                  WHERE a.source_id = s.id AND a.fetched_at >= ?1
                    AND a.content_origin = 'extracted') AS extracted_24h,
                (SELECT COUNT(*) FROM articles a
                  WHERE a.source_id = s.id AND a.fetched_at >= ?1
                    AND a.fetch_status IN ('blocked', 'paywalled')) AS blocked_24h
         FROM sources s
         ORDER BY s.consecutive_failures DESC, s.name",
    )
    .bind(&[int(now - 86_400)])?
    .all()
    .await?
    .results()
}
