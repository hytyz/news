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
                    fetched_at, content_text, content_origin, fetch_status, word_count, images_json,
                    language)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'feed', 'ok', ?10, ?11, ?12)",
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
                opt_text(a.language.as_deref()),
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

pub struct ArchiveQuery<'a> {
    pub fts: Option<&'a str>,
    pub status: &'a str,
    pub category: Option<&'a str>,
    pub from: Option<i64>,
    pub to: Option<i64>,
    pub before: Option<(i64, i64)>,
    pub limit: i64,
}

pub async fn archive(db: &D1Database, q: &ArchiveQuery<'_>) -> Result<Vec<CardRow>> {
    let (bt, bid) = q.before.unwrap_or((FAR, FAR));
    db.prepare(concat!(
        card_columns!(),
        "
         WHERE c.id IN (
                 SELECT m.cluster_id FROM articles m
                 WHERE (?1 IS NULL OR m.id IN (SELECT rowid FROM articles_fts WHERE articles_fts MATCH ?1))
                   AND (?3 IS NULL OR m.published_at >= ?3)
                   AND (?4 IS NULL OR m.published_at <= ?4))
           AND (?2 = 'all'
                OR (?2 = 'read' AND c.status = 'read')
                OR (?2 = 'rejected' AND c.status = 'dismissed')
                OR (?2 = 'saved' AND r.saved = 1))
           AND (?8 IS NULL OR c.category = ?8)
         GROUP BY c.id
         HAVING (MAX(a.published_at), c.id) < (?5, ?6)
         ORDER BY latest_at DESC, c.id DESC
         LIMIT ?7"
    ))
    .bind(&[
        opt_text(q.fts),
        text(q.status),
        opt_int(q.from),
        opt_int(q.to),
        int(bt),
        int(bid),
        int(q.limit),
        opt_text(q.category),
    ])?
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
pub struct Story {
    pub id: i64,
    pub url: String,
    pub title: String,
    pub published_at: i64,
    pub content_text: Option<String>,
    pub images_json: Option<String>,
    pub source_name: String,
    pub author_name: Option<String>,
    pub state_media: i64,
    pub state_aligned: i64,
    pub paywalled: i64,
    pub opinion_default: i64,
    pub primary_source: i64,
    pub is_read: i64,
    pub saved: i64,
    pub fetch_status: String,
    pub fetch_note: Option<String>,
    pub content_origin: String,
    pub removed_at: Option<i64>,
    pub wayback_url: Option<String>,
    pub checked_at: Option<i64>,
    pub cluster_category: Option<String>,
    pub cluster_content_types: Option<String>,
    pub language: Option<String>,
}

pub fn parse_images(json: Option<&str>) -> Vec<String> {
    json.and_then(|j| serde_json::from_str(j).ok()).unwrap_or_default()
}

pub async fn cluster_articles(db: &D1Database, cluster_id: i64) -> Result<Vec<Story>> {
    db.prepare(
        "SELECT a.id, a.url, a.title, a.published_at, a.content_text, a.images_json,
                s.name AS source_name, au.display_name AS author_name,
                s.state_media, s.state_aligned, s.paywalled, s.opinion_default, s.primary_source,
                CASE WHEN c.status = 'read' THEN 1 ELSE 0 END AS is_read,
                COALESCE(r.saved, 0) AS saved,
                a.fetch_status, a.fetch_note, a.content_origin, a.removed_at, a.wayback_url,
                a.checked_at, g.name AS cluster_category, c.content_types AS cluster_content_types, a.language
         FROM articles a
         JOIN clusters c ON c.id = a.cluster_id
         LEFT JOIN categories g ON g.slug = c.category
         JOIN sources s ON s.id = a.source_id
         LEFT JOIN authors au ON au.id = a.author_id
         LEFT JOIN reading r ON r.cluster_id = a.cluster_id
         WHERE a.cluster_id = ?1
         ORDER BY a.published_at",
    )
    .bind(&[int(cluster_id)])?
    .all()
    .await?
    .results()
}

pub async fn cluster_exists(db: &D1Database, cluster_id: i64) -> Result<bool> {
    let n: Option<i64> = db
        .prepare("SELECT COUNT(*) AS n FROM clusters WHERE id = ?1")
        .bind(&[int(cluster_id)])?
        .first(Some("n"))
        .await?;
    Ok(n.unwrap_or(0) > 0)
}

pub async fn set_read(db: &D1Database, cluster_id: i64, read: bool, now: i64) -> Result<()> {
    let read_at = if read { int(now) } else { JsValue::NULL };
    let reading = db
        .prepare(
            "INSERT INTO reading (cluster_id, read_at) VALUES (?1, ?2)
             ON CONFLICT (cluster_id) DO UPDATE SET read_at = excluded.read_at",
        )
        .bind(&[int(cluster_id), read_at])?;
    let status = db
        .prepare("UPDATE clusters SET status = ?2 WHERE id = ?1")
        .bind(&[int(cluster_id), text(if read { "read" } else { "candidate" })])?;
    db.batch(vec![reading, status]).await.map(|_| ())
}

pub async fn set_saved(db: &D1Database, cluster_id: i64, saved: bool, now: i64) -> Result<()> {
    let saved_at = if saved { int(now) } else { JsValue::NULL };
    db.prepare(
        "INSERT INTO reading (cluster_id, saved, saved_at) VALUES (?1, ?2, ?3)
         ON CONFLICT (cluster_id) DO UPDATE SET saved = excluded.saved, saved_at = excluded.saved_at",
    )
    .bind(&[int(cluster_id), int(i64::from(saved)), saved_at])?
    .run()
    .await
    .map(|_| ())
}

pub async fn article_images(db: &D1Database, id: i64) -> Result<Option<Vec<String>>> {
    #[derive(Deserialize)]
    struct Row {
        images_json: Option<String>,
    }
    let row: Option<Row> = db
        .prepare("SELECT images_json FROM articles WHERE id = ?1")
        .bind(&[int(id)])?
        .first(None)
        .await?;
    Ok(row.map(|r| parse_images(r.images_json.as_deref())))
}

pub async fn link_new_clusters(db: &D1Database) -> Result<usize> {
    #[derive(Deserialize)]
    struct Row {
        id: i64,
    }
    let rows: Vec<Row> = db
        .prepare("SELECT id FROM articles WHERE cluster_id IS NULL ORDER BY id LIMIT 500")
        .all()
        .await?
        .results()?;
    if rows.is_empty() {
        return Ok(0);
    }
    let stmts = rows
        .iter()
        .flat_map(|r| {
            [
                db.prepare(
                    "INSERT INTO clusters (first_seen, updated_at, headline, source_count)
                     SELECT published_at, fetched_at, title, 1 FROM articles
                     WHERE id = ?1 AND cluster_id IS NULL",
                )
                .bind(&[int(r.id)]),
                db.prepare("UPDATE articles SET cluster_id = last_insert_rowid() WHERE id = ?1 AND cluster_id IS NULL")
                    .bind(&[int(r.id)]),
            ]
        })
        .collect::<Result<Vec<_>>>()?;
    let results = db.batch(stmts).await?;
    Ok(results
        .iter()
        .skip(1)
        .step_by(2)
        .filter_map(|r| r.meta().ok().flatten().and_then(|m| m.changes))
        .sum())
}

macro_rules! expired_clusters {
    () => {
        "SELECT c.id FROM clusters c
         LEFT JOIN reading r ON r.cluster_id = c.id
         WHERE c.first_seen < ?1 AND COALESCE(r.saved, 0) = 0"
    };
}

pub async fn apply_retention(db: &D1Database, stories_before: i64, fetch_log_before: i64) -> Result<()> {
    let stmts = vec![
        db.prepare(concat!(
            "DELETE FROM articles WHERE cluster_id IN (",
            expired_clusters!(),
            ") OR (cluster_id IS NULL AND published_at < ?1)"
        ))
        .bind(&[int(stories_before)])?,
        db.prepare(concat!("DELETE FROM reading WHERE cluster_id IN (", expired_clusters!(), ")"))
            .bind(&[int(stories_before)])?,
        db.prepare(concat!("DELETE FROM clusters WHERE id IN (", expired_clusters!(), ")"))
            .bind(&[int(stories_before)])?,
        db.prepare("DELETE FROM fetch_log WHERE at < ?1")
            .bind(&[int(fetch_log_before)])?,
    ];
    db.batch(stmts).await.map(|_| ())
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

#[derive(Deserialize)]
pub struct NewText {
    pub id: i64,
    pub content_text: Option<String>,
}

pub async fn new_articles(db: &D1Database, source_id: i64, fetched_at: i64) -> Result<Vec<NewText>> {
    db.prepare("SELECT id, content_text FROM articles WHERE source_id = ?1 AND fetched_at = ?2")
        .bind(&[int(source_id), int(fetched_at)])?
        .all()
        .await?
        .results()
}

#[derive(Deserialize)]
pub struct EnrichRow {
    pub id: i64,
    pub url: String,
    pub content_text: Option<String>,
    pub content_origin: String,
    pub fetch_status: String,
    pub published_at: i64,
    pub fetched_at: i64,
    pub author_id: Option<i64>,
    pub images_json: Option<String>,
    pub removed_at: Option<i64>,
    pub source_paywalled: i64,
    pub source_language: Option<String>,
}

pub async fn enrich_row(db: &D1Database, id: i64) -> Result<Option<EnrichRow>> {
    db.prepare(
        "SELECT a.id, a.url, a.content_text, a.content_origin, a.fetch_status, a.published_at,
                a.fetched_at, a.author_id, a.images_json, a.removed_at,
                s.paywalled AS source_paywalled, s.language AS source_language
         FROM articles a JOIN sources s ON s.id = a.source_id
         WHERE a.id = ?1",
    )
    .bind(&[int(id)])?
    .first(None)
    .await
}

#[derive(Deserialize)]
pub struct HostRow {
    pub robots_txt: Option<String>,
    pub robots_fetched_at: Option<i64>,
    pub blocked_until: i64,
}

pub async fn host(db: &D1Database, host: &str) -> Result<Option<HostRow>> {
    db.prepare("SELECT robots_txt, robots_fetched_at, blocked_until FROM hosts WHERE host = ?1")
        .bind(&[text(host)])?
        .first(None)
        .await
}

pub async fn save_robots(db: &D1Database, host: &str, robots_txt: &str, now: i64) -> Result<()> {
    db.prepare(
        "INSERT INTO hosts (host, robots_txt, robots_fetched_at) VALUES (?1, ?2, ?3)
         ON CONFLICT (host) DO UPDATE SET robots_txt = excluded.robots_txt,
                                          robots_fetched_at = excluded.robots_fetched_at",
    )
    .bind(&[text(host), text(robots_txt), int(now)])?
    .run()
    .await
    .map(|_| ())
}

pub async fn block_host(db: &D1Database, host: &str, until: i64) -> Result<()> {
    db.prepare(
        "INSERT INTO hosts (host, blocked_until) VALUES (?1, ?2)
         ON CONFLICT (host) DO UPDATE SET blocked_until = MAX(blocked_until, excluded.blocked_until)",
    )
    .bind(&[text(host), int(until)])?
    .run()
    .await
    .map(|_| ())
}

pub async fn author_id_for(db: &D1Database, author: &Author) -> Result<Option<i64>> {
    Ok(author_ids(db, &[author]).await?.first().map(|(_, id)| *id))
}

pub struct Extracted<'a> {
    pub id: i64,
    pub content_text: &'a str,
    pub word_count: i64,
    pub language: Option<&'a str>,
    pub images_json: &'a str,
    pub author_id: Option<i64>,
    pub published_at: i64,
    pub now: i64,
}

pub async fn save_extracted(db: &D1Database, e: &Extracted<'_>) -> Result<()> {
    let update = db.prepare(
        "UPDATE articles SET content_text = ?2, word_count = ?3, language = COALESCE(?4, language),
                images_json = ?5, author_id = COALESCE(author_id, ?6), published_at = ?7,
                content_origin = 'extracted', fetch_status = 'ok', fetch_note = NULL, checked_at = ?8
         WHERE id = ?1",
    )
    .bind(&[
        int(e.id),
        text(e.content_text),
        int(e.word_count),
        opt_text(e.language),
        text(e.images_json),
        opt_int(e.author_id),
        int(e.published_at),
        int(e.now),
    ])?;
    update.run().await.map(|_| ())
}

pub async fn save_fetch_status(db: &D1Database, id: i64, status: &str, note: Option<&str>) -> Result<()> {
    db.prepare("UPDATE articles SET fetch_status = ?2, fetch_note = ?3 WHERE id = ?1")
        .bind(&[int(id), text(status), opt_text(note)])?
        .run()
        .await
        .map(|_| ())
}

pub async fn mark_checked(db: &D1Database, id: i64, now: i64, removed: bool) -> Result<()> {
    db.prepare(
        "UPDATE articles SET checked_at = ?2,
                removed_at = CASE WHEN ?3 = 1 THEN COALESCE(removed_at, ?2) ELSE removed_at END
         WHERE id = ?1",
    )
    .bind(&[int(id), int(now), int(i64::from(removed))])?
    .run()
    .await
    .map(|_| ())
}

pub struct FromWayback<'a> {
    pub id: i64,
    pub content_text: &'a str,
    pub word_count: i64,
    pub language: Option<&'a str>,
    pub wayback_url: &'a str,
}

pub async fn save_wayback(db: &D1Database, w: &FromWayback<'_>) -> Result<()> {
    let update = db.prepare(
        "UPDATE articles SET content_text = ?2, word_count = ?3, language = COALESCE(?4, language),
                wayback_url = ?5, content_origin = 'wayback', fetch_status = 'ok'
         WHERE id = ?1",
    )
    .bind(&[
        int(w.id),
        text(w.content_text),
        int(w.word_count),
        opt_text(w.language),
        text(w.wayback_url),
    ])?;
    update.run().await.map(|_| ())
}

pub async fn recheck_candidates(db: &D1Database, now: i64, recheck_days: i64, limit: i64) -> Result<Vec<i64>> {
    #[derive(Deserialize)]
    struct Row {
        id: i64,
    }
    let rows: Vec<Row> = db
        .prepare(
            "SELECT a.id FROM articles a
             JOIN reading r ON r.cluster_id = a.cluster_id
             WHERE a.removed_at IS NULL
               AND (r.saved = 1 OR r.read_at >= ?1)
               AND (a.checked_at IS NULL OR a.checked_at < ?2)
             ORDER BY a.id
             LIMIT ?3",
        )
        .bind(&[int(now - recheck_days * 86_400), int(now - 86_400), int(limit)])?
        .all()
        .await?
        .results()?;
    Ok(rows.into_iter().map(|r| r.id).collect())
}

pub async fn unevaluated_articles(db: &D1Database, limit: i64) -> Result<Vec<NewText>> {
    db.prepare(
        "SELECT id, content_text FROM articles
         WHERE content_origin = 'feed' AND fetch_status = 'ok' AND fetch_note IS NULL
         ORDER BY id DESC LIMIT ?1",
    )
    .bind(&[int(limit)])?
    .all()
    .await?
    .results()
}

pub async fn mark_evaluated(db: &D1Database, excerpt_ids: &[i64], full_ids: &[i64]) -> Result<()> {
    let excerpts = excerpt_ids.iter().map(|&id| {
        db.prepare("UPDATE articles SET fetch_status = 'excerpt' WHERE id = ?1")
            .bind(&[int(id)])
    });
    let full = full_ids.iter().map(|&id| {
        db.prepare("UPDATE articles SET fetch_note = ?2 WHERE id = ?1")
            .bind(&[int(id), text(news_core::extract::FULL_TEXT_IN_FEED)])
    });
    let stmts = excerpts.chain(full).collect::<Result<Vec<_>>>()?;
    if stmts.is_empty() {
        return Ok(());
    }
    db.batch(stmts).await.map(|_| ())
}
