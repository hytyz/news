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
        db.prepare("DELETE FROM translations WHERE article_id NOT IN (SELECT id FROM articles)"),
        db.prepare("DELETE FROM labels WHERE article_id NOT IN (SELECT id FROM articles)"),
        db.prepare(concat!("DELETE FROM syntheses WHERE cluster_id IN (", expired_clusters!(), ")"))
            .bind(&[int(stories_before)])?,
        db.prepare(concat!(
            "DELETE FROM alerts WHERE cluster_id IN (",
            expired_clusters!(),
            ") OR (cluster_id NOT IN (SELECT id FROM clusters) AND checked_at < ?1)"
        ))
        .bind(&[int(stories_before)])?,
        db.prepare(concat!("DELETE FROM slots WHERE cluster_id IN (", expired_clusters!(), ")"))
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
    db.batch(vec![update, forget_translations(db, e.id)?]).await.map(|_| ())
}

fn forget_translations(db: &D1Database, article_id: i64) -> Result<worker::D1PreparedStatement> {
    db.prepare("DELETE FROM translations WHERE article_id = ?1").bind(&[int(article_id)])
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
    db.batch(vec![update, forget_translations(db, w.id)?]).await.map(|_| ())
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

fn blob(v: &[u8]) -> JsValue {
    worker::js_sys::Uint8Array::from(v).into()
}

pub fn bytes_of(v: &JsValue) -> Option<Vec<u8>> {
    use worker::js_sys::{Array, ArrayBuffer, Uint8Array};
    use worker::wasm_bindgen::JsCast;
    if let Some(a) = v.dyn_ref::<Uint8Array>() {
        return Some(a.to_vec());
    }
    if let Some(b) = v.dyn_ref::<ArrayBuffer>() {
        return Some(Uint8Array::new(b).to_vec());
    }
    v.dyn_ref::<Array>().map(|a| Uint8Array::new(a).to_vec())
}

#[derive(Deserialize)]
pub struct EmbedRow {
    pub id: i64,
    pub source_id: i64,
    pub cluster_id: Option<i64>,
    pub title: String,
    pub lead: Option<String>,
    pub content_origin: String,
    pub fetch_note: Option<String>,
    pub fetched_at: i64,
    pub cluster_size: i64,
}

pub async fn embed_queue(db: &D1Database, limit: i64) -> Result<Vec<EmbedRow>> {
    db.prepare(
        "SELECT a.id, a.source_id, a.cluster_id, a.title, substr(a.content_text, 1, 4000) AS lead,
                a.content_origin, a.fetch_note, a.fetched_at,
                (SELECT COUNT(*) FROM articles m WHERE m.cluster_id = a.cluster_id) AS cluster_size
         FROM articles a WHERE a.embedded_at IS NULL
         ORDER BY a.published_at, a.id LIMIT ?1",
    )
    .bind(&[int(limit)])?
    .all()
    .await?
    .results()
}

pub async fn save_embeddings(db: &D1Database, rows: &[(i64, Vec<u8>)], now: i64) -> Result<()> {
    if rows.is_empty() {
        return Ok(());
    }
    let stmts = rows
        .iter()
        .map(|(id, bytes)| save_embedding(db, *id, bytes, now))
        .collect::<Result<Vec<_>>>()?;
    db.batch(stmts).await.map(|_| ())
}

pub struct ActiveCluster {
    pub id: i64,
    pub centroid: Vec<u8>,
    pub members: i64,
    pub sources: Vec<i64>,
}

pub async fn active_clusters(db: &D1Database, since: i64) -> Result<Vec<ActiveCluster>> {
    let rows = db
        .prepare(
            "SELECT c.id, c.member_count, c.centroid,
                    (SELECT group_concat(DISTINCT a.source_id) FROM articles a WHERE a.cluster_id = c.id)
             FROM clusters c
             WHERE c.centroid IS NOT NULL AND c.updated_at >= ?1",
        )
        .bind(&[int(since)])?
        .raw_js_value()
        .await?;
    Ok(rows
        .iter()
        .filter_map(|row| {
            let row: &worker::js_sys::Array = worker::wasm_bindgen::JsCast::dyn_ref(row)?;
            Some(ActiveCluster {
                id: row.get(0).as_f64()? as i64,
                members: row.get(1).as_f64()? as i64,
                centroid: bytes_of(&row.get(2))?,
                sources: row
                    .get(3)
                    .as_string()
                    .unwrap_or_default()
                    .split(',')
                    .filter_map(|s| s.trim().parse().ok())
                    .collect(),
            })
        })
        .collect())
}

fn save_embedding(db: &D1Database, article_id: i64, embedding: &[u8], now: i64) -> Result<worker::D1PreparedStatement> {
    db.prepare("UPDATE articles SET embedding = ?2, embedded_at = ?3 WHERE id = ?1")
        .bind(&[int(article_id), blob(embedding), int(now)])
}

pub async fn start_cluster(db: &D1Database, article_id: i64, cluster_id: i64, embedding: &[u8], centroid: &[u8], now: i64) -> Result<()> {
    let centroid = db
        .prepare("UPDATE clusters SET centroid = ?2 WHERE id = ?1")
        .bind(&[int(cluster_id), blob(centroid)])?;
    db.batch(vec![save_embedding(db, article_id, embedding, now)?, centroid]).await.map(|_| ())
}

#[derive(Deserialize)]
struct ReadingRow {
    read_at: Option<i64>,
    saved: i64,
}

pub async fn read_state(db: &D1Database, cluster_id: i64) -> Result<news_core::cluster::ReadState> {
    let row: Option<ReadingRow> = db
        .prepare("SELECT read_at, saved FROM reading WHERE cluster_id = ?1")
        .bind(&[int(cluster_id)])?
        .first(None)
        .await?;
    Ok(row.map_or_else(Default::default, |r| news_core::cluster::ReadState {
        read: r.read_at.is_some(),
        saved: r.saved != 0,
    }))
}

pub struct JoinCluster<'a> {
    pub article_id: i64,
    pub embedding: &'a [u8],
    pub from: i64,
    pub to: i64,
    pub centroid: &'a [u8],
    pub members: i64,
    pub mark_saved: bool,
    pub now: i64,
}

pub async fn join_cluster(db: &D1Database, j: &JoinCluster<'_>) -> Result<()> {
    let mut stmts = vec![
        save_embedding(db, j.article_id, j.embedding, j.now)?,
        db.prepare("UPDATE articles SET cluster_id = ?2 WHERE id = ?1")
            .bind(&[int(j.article_id), int(j.to)])?,
        db.prepare(
            "UPDATE clusters SET centroid = ?2, member_count = ?3, updated_at = ?4,
                    source_count = (SELECT COUNT(DISTINCT source_id) FROM articles WHERE cluster_id = ?1)
             WHERE id = ?1",
        )
        .bind(&[int(j.to), blob(j.centroid), int(j.members), int(j.now)])?,
    ];
    if j.mark_saved {
        stmts.push(
            db.prepare(
                "INSERT INTO reading (cluster_id, saved, saved_at) VALUES (?1, 1, ?2)
                 ON CONFLICT (cluster_id) DO UPDATE SET saved = 1, saved_at = excluded.saved_at",
            )
            .bind(&[int(j.to), int(j.now)])?,
        );
    }
    stmts.push(
        db.prepare(
            "DELETE FROM reading WHERE cluster_id = ?1
               AND NOT EXISTS (SELECT 1 FROM articles WHERE cluster_id = ?1)",
        )
        .bind(&[int(j.from)])?,
    );
    stmts.push(
        db.prepare(
            "DELETE FROM clusters WHERE id = ?1
               AND NOT EXISTS (SELECT 1 FROM articles WHERE cluster_id = ?1)",
        )
        .bind(&[int(j.from)])?,
    );
    db.batch(stmts).await.map(|_| ())
}

pub async fn cluster_sample(db: &D1Database, cluster_id: i64) -> Result<Option<(String, String)>> {
    #[derive(Deserialize)]
    struct Row {
        title: String,
        lead: Option<String>,
    }
    let row: Option<Row> = db
        .prepare(
            "SELECT title, substr(content_text, 1, 800) AS lead FROM articles
             WHERE cluster_id = ?1 ORDER BY published_at LIMIT 1",
        )
        .bind(&[int(cluster_id)])?
        .first(None)
        .await?;
    Ok(row.map(|r| (r.title, r.lead.unwrap_or_default())))
}

#[derive(Deserialize)]
pub struct CategoryRow {
    pub slug: String,
    pub name: String,
    pub description: String,
    pub gate: i64,
}

pub async fn categories(db: &D1Database) -> Result<Vec<CategoryRow>> {
    db.prepare("SELECT slug, name, description, gate FROM categories ORDER BY position")
        .all()
        .await?
        .results()
}

pub async fn missing_profiles(db: &D1Database) -> Result<Vec<CategoryRow>> {
    db.prepare(
        "SELECT slug, name, description, gate FROM categories c
         WHERE NOT EXISTS (SELECT 1 FROM profiles p WHERE p.category = c.slug AND p.kind = 'liked')
         ORDER BY position",
    )
    .all()
    .await?
    .results()
}

pub async fn save_profiles(db: &D1Database, rows: &[(String, Vec<u8>)], now: i64) -> Result<()> {
    if rows.is_empty() {
        return Ok(());
    }
    let stmts = rows
        .iter()
        .map(|(slug, v)| {
            db.prepare(
                "INSERT INTO profiles (category, kind, vector, ratings, updated_at) VALUES (?1, 'liked', ?2, 0, ?3)
                 ON CONFLICT (category, kind) DO UPDATE SET vector = excluded.vector, updated_at = excluded.updated_at",
            )
            .bind(&[text(slug), blob(v), int(now)])
        })
        .collect::<Result<Vec<_>>>()?;
    db.batch(stmts).await.map(|_| ())
}

pub struct Profile {
    pub category: String,
    pub kind: String,
    pub vector: Vec<u8>,
}

fn row_array(row: &JsValue) -> Option<&worker::js_sys::Array> {
    worker::wasm_bindgen::JsCast::dyn_ref(row)
}

pub async fn profiles(db: &D1Database) -> Result<Vec<Profile>> {
    let rows = db.prepare("SELECT category, kind, vector FROM profiles").raw_js_value().await?;
    Ok(rows
        .iter()
        .filter_map(|row| {
            let row = row_array(row)?;
            Some(Profile {
                category: row.get(0).as_string()?,
                kind: row.get(1).as_string()?,
                vector: bytes_of(&row.get(2))?,
            })
        })
        .collect())
}

pub struct PrefilterRow {
    pub id: i64,
    pub always_classify: bool,
    pub embedding: Vec<u8>,
}

pub async fn prefilter_queue(db: &D1Database, limit: i64) -> Result<Vec<PrefilterRow>> {
    let rows = db
        .prepare(
            "SELECT a.id, s.always_classify, a.embedding FROM articles a JOIN sources s ON s.id = a.source_id
             WHERE a.embedding IS NOT NULL AND a.prefilter_pass IS NULL
             ORDER BY a.id LIMIT ?1",
        )
        .bind(&[int(limit)])?
        .raw_js_value()
        .await?;
    Ok(rows
        .iter()
        .filter_map(|row| {
            let row = row_array(row)?;
            Some(PrefilterRow {
                id: row.get(0).as_f64()? as i64,
                always_classify: row.get(1).as_f64()? != 0.0,
                embedding: bytes_of(&row.get(2))?,
            })
        })
        .collect())
}

pub async fn save_prefilter(db: &D1Database, rows: &[(i64, bool, Option<f32>)]) -> Result<()> {
    if rows.is_empty() {
        return Ok(());
    }
    let stmts = rows
        .iter()
        .map(|(id, pass, sim)| {
            let sim = sim.map_or(JsValue::NULL, |s| JsValue::from_f64(f64::from(s)));
            if *pass {
                db.prepare("UPDATE articles SET prefilter_pass = 1, prefilter_sim = ?2 WHERE id = ?1")
                    .bind(&[int(*id), sim])
            } else {
                db.prepare("UPDATE articles SET prefilter_pass = 0, prefilter_sim = ?2, embedding = NULL WHERE id = ?1")
                    .bind(&[int(*id), sim])
            }
        })
        .collect::<Result<Vec<_>>>()?;
    db.batch(stmts).await.map(|_| ())
}

#[derive(Deserialize)]
pub struct ClassifyRow {
    pub id: i64,
    pub cluster_id: Option<i64>,
    pub title: String,
    pub lead: Option<String>,
}

pub async fn classify_queue(db: &D1Database, limit: i64) -> Result<Vec<ClassifyRow>> {
    db.prepare(
        "SELECT id, cluster_id, title, substr(content_text, 1, 1200) AS lead FROM articles
         WHERE prefilter_pass = 1 AND classified_at IS NULL
         ORDER BY published_at DESC, id DESC LIMIT ?1",
    )
    .bind(&[int(limit)])?
    .all()
    .await?
    .results()
}

pub struct Classified<'a> {
    pub id: i64,
    pub label: Option<&'a news_core::classify::Label>,
    pub now: i64,
}

pub async fn save_classified(db: &D1Database, rows: &[Classified<'_>]) -> Result<()> {
    if rows.is_empty() {
        return Ok(());
    }
    let stmts = rows
        .iter()
        .map(|r| match r.label {
            Some(l) => db
                .prepare(
                    "UPDATE articles SET category = ?2, subtopic = ?3, importance = ?4, content_type = ?5,
                            is_breaking = ?6, classified_at = ?7, classify_error = NULL
                     WHERE id = ?1",
                )
                .bind(&[
                    int(r.id),
                    opt_text(l.category.as_deref()),
                    text(&l.subtopic),
                    int(i64::from(l.importance)),
                    text(&l.content_type),
                    int(i64::from(l.is_breaking)),
                    int(r.now),
                ]),
            None => db
                .prepare("UPDATE articles SET classified_at = ?2, classify_error = 'invalid reply' WHERE id = ?1")
                .bind(&[int(r.id), int(r.now)]),
        })
        .collect::<Result<Vec<_>>>()?;
    db.batch(stmts).await.map(|_| ())
}

#[derive(Deserialize)]
pub struct LabelRow {
    pub id: i64,
    pub category: Option<String>,
    pub subtopic: Option<String>,
    pub importance: Option<i64>,
    pub content_type: Option<String>,
    pub primary_source: i64,
    pub content_origin: String,
    pub fetch_note: Option<String>,
    pub chars: i64,
}

pub async fn cluster_labels(db: &D1Database, cluster_id: i64) -> Result<Vec<LabelRow>> {
    db.prepare(
        "SELECT a.id, a.category, a.subtopic, a.importance, a.content_type, s.primary_source,
                a.content_origin, a.fetch_note, COALESCE(length(a.content_text), 0) AS chars
         FROM articles a JOIN sources s ON s.id = a.source_id
         WHERE a.cluster_id = ?1 AND a.classified_at IS NOT NULL AND a.classify_error IS NULL",
    )
    .bind(&[int(cluster_id)])?
    .all()
    .await?
    .results()
}

pub async fn save_cluster_label(db: &D1Database, cluster_id: i64, l: &news_core::classify::ClusterLabel) -> Result<()> {
    let types = serde_json::to_string(&l.content_types).unwrap_or_else(|_| "[]".into());
    db.prepare("UPDATE clusters SET category = ?2, subtopic = ?3, importance = ?4, content_types = ?5 WHERE id = ?1")
        .bind(&[
            int(cluster_id),
            opt_text(l.category.as_deref()),
            text(&l.subtopic),
            int(i64::from(l.importance)),
            text(&types),
        ])?
        .run()
        .await
        .map(|_| ())
}

pub struct ScoreRow {
    pub id: i64,
    pub latest_version: Option<i64>,
    pub seen_version: Option<i64>,
    pub category: String,
    pub importance: i64,
    pub content_types: Option<String>,
    pub source_count: i64,
    pub has_primary: bool,
    pub latest_at: i64,
    pub all_blocked: bool,
    pub all_authors_blocked: bool,
    pub centroid: Option<Vec<u8>>,
    pub subtopic: Option<String>,
    pub source_ids: Vec<i64>,
    pub author_ids: Vec<i64>,
    pub favourite_author: bool,
}

pub async fn score_candidates(db: &D1Database, since: i64) -> Result<Vec<ScoreRow>> {
    let rows = db
        .prepare(
            "SELECT c.id, c.category, c.importance, c.content_types, COUNT(DISTINCT a.source_id),
                    MAX(s.primary_source), MAX(a.published_at),
                    MIN(a.fetch_status IN ('blocked', 'paywalled')),
                    MIN(COALESCE(au.status = 'blocked', 0)),
                    c.centroid,
                    (SELECT MAX(y.version) FROM syntheses y WHERE y.cluster_id = c.id AND y.status = 'ok'),
                    MAX(r.last_seen_version),
                    c.subtopic,
                    json_group_array(DISTINCT a.source_id),
                    json_group_array(DISTINCT a.author_id) FILTER (WHERE a.author_id IS NOT NULL AND COALESCE(au.status, '') != 'blocked'),
                    MAX(COALESCE(au.status = 'favourite', 0))
             FROM clusters c
             JOIN articles a ON a.cluster_id = c.id
             JOIN sources s ON s.id = a.source_id
             LEFT JOIN authors au ON au.id = a.author_id
             LEFT JOIN reading r ON r.cluster_id = c.id
             WHERE c.category IS NOT NULL AND c.status NOT IN ('read', 'dismissed') AND c.updated_at >= ?1
             GROUP BY c.id",
        )
        .bind(&[int(since)])?
        .raw_js_value()
        .await?;
    Ok(rows
        .iter()
        .filter_map(|row| {
            let row = row_array(row)?;
            let num = |i: u32| row.get(i).as_f64();
            Some(ScoreRow {
                id: num(0)? as i64,
                category: row.get(1).as_string()?,
                importance: num(2)? as i64,
                content_types: row.get(3).as_string(),
                source_count: num(4)? as i64,
                has_primary: num(5)? != 0.0,
                latest_at: num(6)? as i64,
                all_blocked: num(7)? != 0.0,
                all_authors_blocked: num(8)? != 0.0,
                centroid: bytes_of(&row.get(9)),
                latest_version: num(10).map(|v| v as i64),
                seen_version: num(11).map(|v| v as i64),
                subtopic: row.get(12).as_string(),
                source_ids: id_list(row.get(13).as_string()),
                author_ids: id_list(row.get(14).as_string()),
                favourite_author: num(15).is_some_and(|v| v != 0.0),
            })
        })
        .collect())
}

fn id_list(json: Option<String>) -> Vec<i64> {
    json.and_then(|j| serde_json::from_str::<Vec<Option<i64>>>(&j).ok()).unwrap_or_default().into_iter().flatten().collect()
}

pub struct Scored {
    pub id: i64,
    pub score: f64,
    pub importance: i64,
    pub json: String,
}

pub async fn save_scores(db: &D1Database, rows: &[Scored], now: i64) -> Result<()> {
    if rows.is_empty() {
        return Ok(());
    }
    let stmts = rows
        .iter()
        .map(|r| {
            db.prepare("UPDATE clusters SET score = ?2, score_json = ?3, scored_at = ?4, importance_adj = ?5 WHERE id = ?1")
                .bind(&[int(r.id), JsValue::from_f64(r.score), text(&r.json), int(now), int(r.importance)])
        })
        .collect::<Result<Vec<_>>>()?;
    db.batch(stmts).await.map(|_| ())
}

#[derive(Deserialize)]
pub struct SlotCandidateRow {
    pub id: i64,
    pub category: Option<String>,
    pub importance: Option<i64>,
    pub gate: Option<i64>,
    pub score: Option<f64>,
    pub available: i64,
}

pub async fn slot_candidates(db: &D1Database, since: i64) -> Result<Vec<SlotCandidateRow>> {
    db.prepare(
        "SELECT c.id, c.category, COALESCE(c.importance_adj, c.importance) AS importance, g.gate, c.score,
                c.status NOT IN ('read', 'dismissed') AS available
         FROM clusters c LEFT JOIN categories g ON g.slug = c.category
         WHERE c.score IS NOT NULL AND (c.scored_at >= ?1 OR c.id IN (SELECT cluster_id FROM slots))",
    )
    .bind(&[int(since)])?
    .all()
    .await?
    .results()
}

#[derive(Deserialize)]
pub struct SlotRow {
    pub slot_no: i64,
    pub cluster_id: i64,
}

pub async fn current_slots(db: &D1Database) -> Result<Vec<SlotRow>> {
    db.prepare("SELECT slot_no, cluster_id FROM slots WHERE lane = 'main' ORDER BY slot_no")
        .all()
        .await?
        .results()
}

pub async fn save_slots(db: &D1Database, placed: &[(i64, i64)], now: i64) -> Result<()> {
    let ids: Vec<i64> = placed.iter().map(|(_, c)| *c).collect();
    let ids = serde_json::to_string(&ids).map_err(|e| Error::RustError(e.to_string()))?;
    let pairs = serde_json::to_string(placed).map_err(|e| Error::RustError(e.to_string()))?;
    let mut stmts = vec![
        db.prepare(
            "UPDATE clusters SET status = 'candidate'
             WHERE status = 'on_page' AND id NOT IN (SELECT value FROM json_each(?1))",
        )
        .bind(&[text(&ids)])?,
        db.prepare(
            "UPDATE clusters SET status = 'on_page'
             WHERE status = 'candidate' AND id IN (SELECT value FROM json_each(?1))",
        )
        .bind(&[text(&ids)])?,
        db.prepare(
            "DELETE FROM slots WHERE lane = 'main'
               AND NOT EXISTS (SELECT 1 FROM json_each(?1) j
                               WHERE json_extract(j.value, '$[0]') = slots.slot_no
                                 AND json_extract(j.value, '$[1]') = slots.cluster_id)",
        )
        .bind(&[text(&pairs)])?,
    ];
    for (slot_no, cluster_id) in placed {
        stmts.push(
            db.prepare(
                "INSERT INTO slots (lane, slot_no, cluster_id, placed_at, score_json)
                 SELECT 'main', ?1, ?2, ?3, COALESCE(score_json, '{}') FROM clusters WHERE id = ?2
                 ON CONFLICT (lane, slot_no) DO UPDATE SET score_json = excluded.score_json",
            )
            .bind(&[int(*slot_no), int(*cluster_id), int(now)])?,
        );
    }
    db.batch(stmts).await.map(|_| ())
}

pub async fn cards_by_id(db: &D1Database, ids: &[i64]) -> Result<Vec<CardRow>> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    let ids = serde_json::to_string(ids).map_err(|e| Error::RustError(e.to_string()))?;
    db.prepare(concat!(
        card_columns!(),
        "
         WHERE c.id IN (SELECT value FROM json_each(?1))
         GROUP BY c.id"
    ))
    .bind(&[text(&ids)])?
    .all()
    .await?
    .results()
}

#[derive(Deserialize)]
pub struct SlotView {
    pub cluster_id: i64,
    pub score_json: String,
}

pub async fn slot_views(db: &D1Database) -> Result<Vec<SlotView>> {
    db.prepare("SELECT cluster_id, score_json FROM slots WHERE lane = 'main' ORDER BY slot_no")
        .all()
        .await?
        .results()
}

#[derive(Deserialize)]
pub struct LabelSample {
    pub id: i64,
    pub title: String,
    pub lead: Option<String>,
    pub source_name: String,
    pub category: Option<String>,
    pub importance: Option<i64>,
    pub content_type: Option<String>,
    pub labelled: i64,
}

pub async fn label_sample(db: &D1Database, size: i64, per_source: i64) -> Result<Vec<LabelSample>> {
    db.prepare(
        "WITH ranked AS (
             SELECT a.id, a.title, substr(a.content_text, 1, 300) AS lead, s.name AS source_name,
                    l.category, l.importance, l.content_type, l.article_id IS NOT NULL AS labelled,
                    ROW_NUMBER() OVER (PARTITION BY a.source_id ORDER BY (a.id * 7919) % 1009, a.id) AS rn
             FROM articles a
             JOIN sources s ON s.id = a.source_id
             LEFT JOIN labels l ON l.article_id = a.id
             WHERE a.embedded_at IS NOT NULL)
         SELECT id, title, lead, source_name, category, importance, content_type, labelled
         FROM ranked WHERE labelled = 1 OR rn <= ?2
         ORDER BY labelled DESC, (id * 7919) % 1009, id
         LIMIT ?1",
    )
    .bind(&[int(size), int(per_source)])?
    .all()
    .await?
    .results()
}

pub struct NewLabel<'a> {
    pub article_id: i64,
    pub category: Option<&'a str>,
    pub importance: Option<i64>,
    pub content_type: Option<&'a str>,
    pub now: i64,
}

pub async fn save_label(db: &D1Database, l: &NewLabel<'_>) -> Result<()> {
    db.prepare(
        "INSERT INTO labels (article_id, category, importance, content_type, labelled_at) VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT (article_id) DO UPDATE SET category = excluded.category, importance = excluded.importance,
             content_type = excluded.content_type, labelled_at = excluded.labelled_at",
    )
    .bind(&[int(l.article_id), opt_text(l.category), opt_int(l.importance), opt_text(l.content_type), int(l.now)])?
    .run()
    .await
    .map(|_| ())
}

#[derive(Deserialize)]
pub struct Labelled {
    pub title: String,
    pub lead: Option<String>,
    pub category: String,
    pub importance: i64,
    pub content_type: String,
    pub prefilter_sim: Option<f64>,
}

pub async fn labelled(db: &D1Database) -> Result<Vec<Labelled>> {
    db.prepare(
        "SELECT a.title, substr(a.content_text, 1, 1200) AS lead, l.category, l.importance, l.content_type,
                a.prefilter_sim
         FROM labels l JOIN articles a ON a.id = l.article_id
         WHERE l.category IS NOT NULL AND l.importance IS NOT NULL AND l.content_type IS NOT NULL
         ORDER BY a.id",
    )
    .all()
    .await?
    .results()
}

#[derive(Deserialize)]
pub struct PipelineCounts {
    pub prefilter_passed: i64,
    pub prefilter_archived: i64,
    pub classified: i64,
    pub classify_invalid: i64,
}

pub async fn pipeline_counts(db: &D1Database, since: i64) -> Result<Option<PipelineCounts>> {
    db.prepare(
        "SELECT COALESCE(SUM(prefilter_pass = 1), 0) AS prefilter_passed,
                COALESCE(SUM(prefilter_pass = 0), 0) AS prefilter_archived,
                COALESCE(SUM(classified_at IS NOT NULL AND classify_error IS NULL), 0) AS classified,
                COALESCE(SUM(classify_error IS NOT NULL), 0) AS classify_invalid
         FROM articles WHERE fetched_at >= ?1",
    )
    .bind(&[int(since)])?
    .first(None)
    .await
}

pub async fn add_usage(db: &D1Database, stage: &str, model: &str, input_tokens: u64, output_tokens: u64, now: i64) -> Result<()> {
    db.prepare(
        "INSERT INTO usage (day, stage, model, calls, input_tokens, output_tokens)
         VALUES (date(?1, 'unixepoch'), ?2, ?3, 1, ?4, ?5)
         ON CONFLICT (day, stage, model) DO UPDATE SET
             calls = calls + 1,
             input_tokens = input_tokens + excluded.input_tokens,
             output_tokens = output_tokens + excluded.output_tokens",
    )
    .bind(&[int(now), text(stage), text(model), int(input_tokens as i64), int(output_tokens as i64)])?
    .run()
    .await
    .map(|_| ())
}

#[derive(Deserialize)]
pub struct UsageRow {
    pub day: String,
    pub stage: String,
    pub model: String,
    pub calls: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
}

pub async fn recent_usage(db: &D1Database, days: i64) -> Result<Vec<UsageRow>> {
    db.prepare(
        "SELECT day, stage, model, calls, input_tokens, output_tokens FROM usage
         WHERE day >= date('now', ?1) ORDER BY day DESC, stage, model",
    )
    .bind(&[text(&format!("-{} days", days.max(1)))])?
    .all()
    .await?
    .results()
}

#[derive(Deserialize)]
pub struct SynthTarget {
    pub cluster_id: i64,
    pub first_seen: i64,
}

pub async fn synth_targets(db: &D1Database) -> Result<Vec<SynthTarget>> {
    db.prepare(
        "SELECT c.id AS cluster_id, c.first_seen FROM slots s JOIN clusters c ON c.id = s.cluster_id
         ORDER BY s.lane = 'urgent' DESC, s.slot_no",
    )
    .all()
    .await?
    .results()
}

#[derive(Deserialize)]
pub struct SynthMember {
    pub id: i64,
    pub outlet: String,
    pub state_media: i64,
    pub state_aligned: i64,
    pub paywalled: i64,
    pub primary_source: i64,
    pub opinion_default: i64,
    pub language: Option<String>,
    pub content_origin: String,
    pub fetch_note: Option<String>,
    pub content_text: Option<String>,
}

pub async fn synth_members(db: &D1Database, cluster_id: i64) -> Result<Vec<SynthMember>> {
    db.prepare(
        "SELECT a.id, s.name AS outlet, s.state_media, s.state_aligned, s.paywalled, s.primary_source,
                s.opinion_default, a.language, a.content_origin, a.fetch_note, a.content_text
         FROM articles a JOIN sources s ON s.id = a.source_id
         WHERE a.cluster_id = ?1 ORDER BY a.published_at",
    )
    .bind(&[int(cluster_id)])?
    .all()
    .await?
    .results()
}

#[derive(Deserialize)]
pub struct SynthRow {
    pub version: i64,
    pub status: String,
    pub source_hash: String,
    pub body_json: Option<String>,
    pub new_segment_ids: Option<String>,
    pub translation_json: Option<String>,
}

pub async fn latest_synthesis(db: &D1Database, cluster_id: i64) -> Result<Option<SynthRow>> {
    db.prepare(
        "SELECT version, status, source_hash, body_json, new_segment_ids, translation_json FROM syntheses
         WHERE cluster_id = ?1 ORDER BY version DESC LIMIT 1",
    )
    .bind(&[int(cluster_id)])?
    .first(None)
    .await
}

pub async fn latest_ok_synthesis(db: &D1Database, cluster_id: i64) -> Result<Option<SynthRow>> {
    db.prepare(
        "SELECT version, status, source_hash, body_json, new_segment_ids, translation_json FROM syntheses
         WHERE cluster_id = ?1 AND status = 'ok' ORDER BY version DESC LIMIT 1",
    )
    .bind(&[int(cluster_id)])?
    .first(None)
    .await
}

pub struct NewSynthesis<'a> {
    pub cluster_id: i64,
    pub model: &'a str,
    pub source_hash: &'a str,
    pub status: &'a str,
    pub body_json: Option<&'a str>,
    pub error: Option<&'a str>,
    pub new_segment_ids: Option<&'a str>,
    pub now: i64,
}

pub async fn save_synthesis(db: &D1Database, s: &NewSynthesis<'_>) -> Result<()> {
    db.prepare(
        "INSERT INTO syntheses (cluster_id, version, model, created_at, source_hash, status, body_json, error, new_segment_ids)
         VALUES (?1, (SELECT COALESCE(MAX(version), 0) + 1 FROM syntheses WHERE cluster_id = ?1),
                 ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
    )
    .bind(&[
        int(s.cluster_id),
        text(s.model),
        int(s.now),
        text(s.source_hash),
        text(s.status),
        opt_text(s.body_json),
        opt_text(s.error),
        opt_text(s.new_segment_ids),
    ])?
    .run()
    .await
    .map(|_| ())
}

pub async fn mark_seen(db: &D1Database, cluster_id: i64, version: i64, now: i64) -> Result<()> {
    db.prepare(
        "INSERT INTO reading (cluster_id, opened_at, last_seen_version) VALUES (?1, ?2, ?3)
         ON CONFLICT (cluster_id) DO UPDATE SET opened_at = excluded.opened_at,
             last_seen_version = MAX(COALESCE(last_seen_version, 0), excluded.last_seen_version)",
    )
    .bind(&[int(cluster_id), int(now), int(version)])?
    .run()
    .await
    .map(|_| ())
}

pub async fn last_seen_version(db: &D1Database, cluster_id: i64) -> Result<Option<i64>> {
    let v: Option<Option<i64>> = db
        .prepare("SELECT last_seen_version FROM reading WHERE cluster_id = ?1")
        .bind(&[int(cluster_id)])?
        .first(Some("last_seen_version"))
        .await?;
    Ok(v.flatten())
}

pub async fn weights(db: &D1Database) -> Result<news_core::feedback::Weights> {
    #[derive(Deserialize)]
    struct Row {
        entity_type: String,
        entity_id: String,
        weight: f64,
        n_obs: i64,
    }
    let rows: Vec<Row> = db.prepare("SELECT entity_type, entity_id, weight, n_obs FROM weights").all().await?.results()?;
    Ok(rows
        .into_iter()
        .filter_map(|r| {
            let entity = news_core::feedback::Entity::from_parts(&r.entity_type, &r.entity_id)?;
            Some((entity, news_core::feedback::Weight { weight: r.weight, n_obs: r.n_obs }))
        })
        .collect())
}

pub struct SnapshotRow {
    pub subtopic: Option<String>,
    pub category: Option<String>,
    pub content_types: Option<String>,
    pub centroid: Option<Vec<u8>>,
    pub source_ids: Vec<i64>,
    pub author_ids: Vec<i64>,
}

pub async fn snapshot(db: &D1Database, cluster_id: i64, article_id: Option<i64>) -> Result<Option<SnapshotRow>> {
    let article = article_id.map_or(JsValue::NULL, int);
    let rows = db
        .prepare(
            "SELECT c.subtopic, c.category, c.content_types, c.centroid,
                    json_group_array(DISTINCT a.source_id),
                    json_group_array(DISTINCT a.author_id) FILTER (WHERE a.author_id IS NOT NULL)
             FROM clusters c JOIN articles a ON a.cluster_id = c.id
             WHERE c.id = ?1 AND (?2 IS NULL OR a.id = ?2)
             GROUP BY c.id",
        )
        .bind(&[int(cluster_id), article])?
        .raw_js_value()
        .await?;
    Ok(rows.first().and_then(|row| {
        let row = row_array(row)?;
        Some(SnapshotRow {
            subtopic: row.get(0).as_string(),
            category: row.get(1).as_string(),
            content_types: row.get(2).as_string(),
            centroid: bytes_of(&row.get(3)),
            source_ids: id_list(row.get(4).as_string()),
            author_ids: id_list(row.get(5).as_string()),
        })
    }))
}

pub struct NewFeedback<'a> {
    pub cluster_id: Option<i64>,
    pub article_id: Option<i64>,
    pub kind: &'a str,
    pub reason: &'a str,
    pub value: f64,
    pub undo: bool,
    pub snapshot: &'a SnapshotRow,
    pub now: i64,
}

fn feedback_insert(db: &D1Database, f: &NewFeedback<'_>) -> Result<worker::D1PreparedStatement> {
    let ids = |v: &[i64]| serde_json::to_string(v).unwrap_or_else(|_| "[]".into());
    db.prepare(
        "INSERT INTO feedback (cluster_id, article_id, kind, reason, value, undo, subtopic, category,
                               source_ids, author_ids, content_types, centroid, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
    )
    .bind(&[
        f.cluster_id.map_or(JsValue::NULL, int),
        f.article_id.map_or(JsValue::NULL, int),
        text(f.kind),
        text(f.reason),
        JsValue::from_f64(f.value),
        int(i64::from(f.undo)),
        opt_text(f.snapshot.subtopic.as_deref()),
        opt_text(f.snapshot.category.as_deref()),
        text(&ids(&f.snapshot.source_ids)),
        text(&ids(&f.snapshot.author_ids)),
        opt_text(f.snapshot.content_types.as_deref()),
        f.snapshot.centroid.as_deref().map_or(JsValue::NULL, blob),
        int(f.now),
    ])
}

pub async fn insert_feedback(db: &D1Database, rows: &[NewFeedback<'_>]) -> Result<()> {
    if rows.is_empty() {
        return Ok(());
    }
    let stmts = rows.iter().map(|f| feedback_insert(db, f)).collect::<Result<Vec<_>>>()?;
    db.batch(stmts).await.map(|_| ())
}

pub struct FeedbackRow {
    pub cluster_id: Option<i64>,
    pub article_id: Option<i64>,
    pub kind: String,
    pub reason: String,
    pub value: f64,
    pub undo: bool,
    pub subtopic: Option<String>,
    pub category: Option<String>,
    pub source_ids: Vec<i64>,
    pub author_ids: Vec<i64>,
    pub centroid: Option<Vec<u8>>,
    pub created_at: i64,
}

pub async fn feedback(db: &D1Database, cluster_id: Option<i64>, with_centroid: bool) -> Result<Vec<FeedbackRow>> {
    let rows = db
        .prepare(
            "SELECT cluster_id, article_id, kind, reason, value, undo, subtopic, category, source_ids, author_ids,
                    CASE WHEN ?2 THEN centroid END, created_at
             FROM feedback WHERE ?1 IS NULL OR cluster_id = ?1 ORDER BY id",
        )
        .bind(&[cluster_id.map_or(JsValue::NULL, int), int(i64::from(with_centroid))])?
        .raw_js_value()
        .await?;
    Ok(rows
        .iter()
        .filter_map(|row| {
            let row = row_array(row)?;
            let num = |i: u32| row.get(i).as_f64();
            Some(FeedbackRow {
                cluster_id: num(0).map(|v| v as i64),
                article_id: num(1).map(|v| v as i64),
                kind: row.get(2).as_string()?,
                reason: row.get(3).as_string()?,
                value: num(4)?,
                undo: num(5)? != 0.0,
                subtopic: row.get(6).as_string(),
                category: row.get(7).as_string(),
                source_ids: id_list(row.get(8).as_string()),
                author_ids: id_list(row.get(9).as_string()),
                centroid: bytes_of(&row.get(10)),
                created_at: num(11)? as i64,
            })
        })
        .collect())
}

fn weight_upsert(db: &D1Database, e: &news_core::feedback::Entity, w: &news_core::feedback::Weight, now: i64) -> Result<worker::D1PreparedStatement> {
    db.prepare(
        "INSERT INTO weights (entity_type, entity_id, weight, n_obs, updated_at) VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT (entity_type, entity_id) DO UPDATE SET weight = excluded.weight, n_obs = excluded.n_obs,
             updated_at = excluded.updated_at",
    )
    .bind(&[text(e.kind()), text(&e.id()), JsValue::from_f64(w.weight), int(w.n_obs), int(now)])
}

pub async fn upsert_weights(db: &D1Database, rows: &[(news_core::feedback::Entity, news_core::feedback::Weight)], now: i64) -> Result<()> {
    if rows.is_empty() {
        return Ok(());
    }
    let stmts = rows.iter().map(|(e, w)| weight_upsert(db, e, w, now)).collect::<Result<Vec<_>>>()?;
    db.batch(stmts).await.map(|_| ())
}

pub async fn replace_weights(db: &D1Database, all: &news_core::feedback::Weights, now: i64) -> Result<()> {
    let clear = db.prepare("DELETE FROM weights");
    let inserts = all.iter().map(|(e, w)| weight_upsert(db, e, w, now)).collect::<Result<Vec<_>>>()?;
    db.batch(std::iter::once(clear).chain(inserts).collect()).await.map(|_| ())
}

pub async fn set_dismissed(db: &D1Database, cluster_id: i64, dismissed: bool) -> Result<()> {
    db.prepare(
        "UPDATE clusters SET status = CASE
             WHEN ?2 AND status IN ('candidate', 'on_page') THEN 'dismissed'
             WHEN NOT ?2 AND status = 'dismissed' THEN 'candidate'
             ELSE status END
         WHERE id = ?1",
    )
    .bind(&[int(cluster_id), int(i64::from(dismissed))])?
    .run()
    .await
    .map(|_| ())
}

#[derive(Deserialize)]
pub struct DwellState {
    pub implicit_done: i64,
    pub words: i64,
}

pub async fn dwell_state(db: &D1Database, cluster_id: i64) -> Result<Option<DwellState>> {
    db.prepare(
        "SELECT COALESCE((SELECT implicit_done FROM reading WHERE cluster_id = ?1), 0) AS implicit_done,
                COALESCE(MAX(length(a.content_text)), 0) / 6 AS words
         FROM articles a WHERE a.cluster_id = ?1",
    )
    .bind(&[int(cluster_id)])?
    .first(None)
    .await
}

pub async fn record_dwell(db: &D1Database, cluster_id: i64, dwell_ms: i64, implicit_done: bool) -> Result<()> {
    db.prepare(
        "INSERT INTO reading (cluster_id, dwell_ms, implicit_done) VALUES (?1, ?2, ?3)
         ON CONFLICT (cluster_id) DO UPDATE SET dwell_ms = MAX(COALESCE(dwell_ms, 0), excluded.dwell_ms),
             implicit_done = MAX(implicit_done, excluded.implicit_done)",
    )
    .bind(&[int(cluster_id), int(dwell_ms), int(i64::from(implicit_done))])?
    .run()
    .await
    .map(|_| ())
}

pub async fn replace_learned_profiles(db: &D1Database, built: &[(String, &'static str, Vec<u8>, i64)], now: i64) -> Result<()> {
    let clear = db.prepare("DELETE FROM profiles WHERE ratings > 0 OR kind = 'disliked'");
    let inserts = built
        .iter()
        .map(|(category, kind, vector, ratings)| {
            db.prepare(
                "INSERT INTO profiles (category, kind, vector, ratings, updated_at) VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT (category, kind) DO UPDATE SET vector = excluded.vector, ratings = excluded.ratings,
                     updated_at = excluded.updated_at",
            )
            .bind(&[text(category), text(kind), blob(vector), int(*ratings), int(now)])
        })
        .collect::<Result<Vec<_>>>()?;
    db.batch(std::iter::once(clear).chain(inserts).collect()).await.map(|_| ())
}

#[derive(Deserialize)]
pub struct LabelImport {
    pub article_id: i64,
    pub cluster_id: i64,
    pub category: String,
    pub importance: i64,
}

pub async fn labels_to_import(db: &D1Database) -> Result<Vec<LabelImport>> {
    db.prepare(
        "SELECT l.article_id, a.cluster_id, l.category, l.importance
         FROM labels l JOIN articles a ON a.id = l.article_id
         WHERE l.category IS NOT NULL AND l.importance IS NOT NULL AND a.cluster_id IS NOT NULL
           AND NOT EXISTS (SELECT 1 FROM feedback f WHERE f.kind = 'onboarding' AND f.article_id = l.article_id)
         ORDER BY l.labelled_at",
    )
    .all()
    .await?
    .results()
}

#[derive(Deserialize)]
pub struct WeightView {
    pub entity_type: String,
    pub entity_id: String,
    pub name: Option<String>,
    pub weight: f64,
    pub n_obs: i64,
}

pub async fn weight_views(db: &D1Database, limit: i64) -> Result<Vec<WeightView>> {
    db.prepare(
        "SELECT w.entity_type, w.entity_id, COALESCE(s.name, au.display_name, g.name) AS name, w.weight, w.n_obs
         FROM weights w
         LEFT JOIN sources s ON w.entity_type = 'source' AND s.id = CAST(w.entity_id AS INTEGER)
         LEFT JOIN authors au ON w.entity_type = 'author' AND au.id = CAST(w.entity_id AS INTEGER)
         LEFT JOIN categories g ON w.entity_type IN ('category', 'importance_bias', 'content_type_bias') AND g.slug = w.entity_id
         ORDER BY w.entity_type, ABS(w.weight) DESC
         LIMIT ?1",
    )
    .bind(&[int(limit)])?
    .all()
    .await?
    .results()
}

#[derive(Deserialize)]
pub struct FeedbackCounts {
    pub explicit: i64,
    pub implicit: i64,
    pub onboarding: i64,
}

pub async fn feedback_counts(db: &D1Database) -> Result<Option<FeedbackCounts>> {
    db.prepare(
        "SELECT COALESCE(SUM(kind = 'explicit'), 0) AS explicit, COALESCE(SUM(kind = 'implicit'), 0) AS implicit,
                COALESCE(SUM(kind = 'onboarding'), 0) AS onboarding
         FROM feedback WHERE undo = 0",
    )
    .first(None)
    .await
}

#[derive(Deserialize)]
pub struct Writer {
    pub id: i64,
    pub display_name: String,
    pub status: String,
    pub weight: Option<f64>,
    pub articles: i64,
}

pub async fn writers(db: &D1Database, q: &str, limit: i64) -> Result<Vec<Writer>> {
    db.prepare(
        "SELECT au.id, au.display_name, au.status, w.weight,
                (SELECT COUNT(*) FROM articles a WHERE a.author_id = au.id) AS articles
         FROM authors au
         LEFT JOIN weights w ON w.entity_type = 'author' AND w.entity_id = CAST(au.id AS TEXT)
         WHERE CASE WHEN ?1 = '' THEN au.status != 'neutral' OR w.n_obs > 0
                    ELSE au.display_name LIKE '%' || ?1 || '%' END
         ORDER BY au.status = 'neutral', au.display_name
         LIMIT ?2",
    )
    .bind(&[text(q), int(limit)])?
    .all()
    .await?
    .results()
}

pub async fn set_author_status(db: &D1Database, author_id: i64, status: &str) -> Result<()> {
    db.prepare("UPDATE authors SET status = ?2 WHERE id = ?1")
        .bind(&[int(author_id), text(status)])?
        .run()
        .await
        .map(|_| ())
}

#[derive(Deserialize)]
pub struct OnboardingCandidate {
    pub id: i64,
    pub category: String,
    pub content_type: String,
}

pub async fn onboarding_candidates(db: &D1Database, since: i64) -> Result<Vec<OnboardingCandidate>> {
    db.prepare(
        "SELECT c.id, c.category, COALESCE(json_extract(c.content_types, '$[0]'), 'report') AS content_type
         FROM clusters c
         WHERE c.category IS NOT NULL AND c.first_seen >= ?1
           AND NOT EXISTS (SELECT 1 FROM feedback f WHERE f.cluster_id = c.id AND f.kind = 'onboarding')
         ORDER BY c.id DESC
         LIMIT 2000",
    )
    .bind(&[int(since)])?
    .all()
    .await?
    .results()
}

#[derive(Deserialize)]
pub struct Undetected {
    pub id: i64,
    pub title: String,
    pub text: Option<String>,
    pub source_language: Option<String>,
}

pub async fn undetected_languages(db: &D1Database, limit: i64) -> Result<Vec<Undetected>> {
    db.prepare(
        "SELECT a.id, a.title, substr(a.content_text, 1, 2000) AS text, s.language AS source_language
         FROM articles a JOIN sources s ON s.id = a.source_id
         WHERE a.language IS NULL
         LIMIT ?1",
    )
    .bind(&[int(limit)])?
    .all()
    .await?
    .results()
}

pub async fn save_languages(db: &D1Database, rows: &[(i64, Option<String>)]) -> Result<()> {
    if rows.is_empty() {
        return Ok(());
    }
    let stmts = rows
        .iter()
        .map(|(id, lang)| {
            db.prepare("UPDATE articles SET language = COALESCE(?2, 'und') WHERE id = ?1")
                .bind(&[int(*id), opt_text(lang.as_deref())])
        })
        .collect::<Result<Vec<_>>>()?;
    db.batch(stmts).await.map(|_| ())
}

pub struct Translation {
    pub texts: Vec<String>,
    pub truncated: bool,
}

pub async fn translation(db: &D1Database, article_id: i64, scope: &str) -> Result<Option<Translation>> {
    #[derive(Deserialize)]
    struct Row {
        texts_json: String,
        truncated: i64,
    }
    let row: Option<Row> = db
        .prepare("SELECT texts_json, truncated FROM translations WHERE article_id = ?1 AND scope = ?2")
        .bind(&[int(article_id), text(scope)])?
        .first(None)
        .await?;
    Ok(row.and_then(|r| {
        let texts = serde_json::from_str(&r.texts_json).ok()?;
        Some(Translation { texts, truncated: r.truncated != 0 })
    }))
}

pub async fn save_translation(db: &D1Database, article_id: i64, scope: &str, t: &Translation, model: &str, now: i64) -> Result<()> {
    let json = serde_json::to_string(&t.texts).map_err(|e| Error::RustError(e.to_string()))?;
    db.prepare(
        "INSERT INTO translations (article_id, scope, language, texts_json, truncated, model, created_at)
         VALUES (?1, ?2, 'en', ?3, ?4, ?5, ?6)
         ON CONFLICT (article_id, scope) DO UPDATE SET texts_json = excluded.texts_json, truncated = excluded.truncated,
             model = excluded.model, created_at = excluded.created_at",
    )
    .bind(&[int(article_id), text(scope), text(&json), int(i64::from(t.truncated)), text(model), int(now)])?
    .run()
    .await
    .map(|_| ())
}

pub async fn save_synthesis_translation(db: &D1Database, cluster_id: i64, version: i64, json: &str) -> Result<()> {
    db.prepare("UPDATE syntheses SET translation_json = ?3 WHERE cluster_id = ?1 AND version = ?2")
        .bind(&[int(cluster_id), int(version), text(json)])?
        .run()
        .await
        .map(|_| ())
}

#[derive(Deserialize)]
pub struct TitleToTranslate {
    pub id: i64,
    pub title: String,
    pub lead: Option<String>,
    pub language: Option<String>,
}

pub async fn slotted_lead_titles(db: &D1Database) -> Result<Vec<TitleToTranslate>> {
    db.prepare(
        "SELECT a.id, a.title, substr(a.content_text, 1, 400) AS lead, a.language
         FROM slots s JOIN articles a ON a.cluster_id = s.cluster_id
         WHERE a.language IS NOT NULL AND a.language NOT IN ('en', 'und')
           AND NOT EXISTS (SELECT 1 FROM translations t WHERE t.article_id = a.id AND t.scope = 'title')",
    )
    .all()
    .await?
    .results()
}

pub async fn article_cluster(db: &D1Database, article_id: i64) -> Result<Option<i64>> {
    let v: Option<Option<i64>> = db
        .prepare("SELECT cluster_id FROM articles WHERE id = ?1")
        .bind(&[int(article_id)])?
        .first(Some("cluster_id"))
        .await?;
    Ok(v.flatten())
}

pub struct LongForm {
    pub id: i64,
    pub centroid: Vec<u8>,
    pub content_types: Vec<String>,
    pub subtopic: Option<String>,
}

pub async fn long_form_centroids(db: &D1Database, since: i64) -> Result<Vec<LongForm>> {
    let rows = db
        .prepare(
            "SELECT c.id, c.centroid, c.content_types, c.subtopic FROM clusters c
             WHERE c.centroid IS NOT NULL AND c.updated_at >= ?1
               AND EXISTS (SELECT 1 FROM json_each(c.content_types) j WHERE j.value IN ('analysis', 'feature', 'opinion'))",
        )
        .bind(&[int(since)])?
        .raw_js_value()
        .await?;
    Ok(rows
        .iter()
        .filter_map(|row| {
            let row = row_array(row)?;
            Some(LongForm {
                id: row.get(0).as_f64()? as i64,
                centroid: bytes_of(&row.get(1))?,
                content_types: row.get(2).as_string().and_then(|j| serde_json::from_str(&j).ok()).unwrap_or_default(),
                subtopic: row.get(3).as_string(),
            })
        })
        .collect())
}

pub async fn cluster_centroid(db: &D1Database, cluster_id: i64) -> Result<Option<(Vec<u8>, Option<String>)>> {
    let rows = db
        .prepare("SELECT centroid, subtopic FROM clusters WHERE id = ?1")
        .bind(&[int(cluster_id)])?
        .raw_js_value()
        .await?;
    Ok(rows.first().and_then(|row| {
        let row = row_array(row)?;
        Some((bytes_of(&row.get(0))?, row.get(1).as_string()))
    }))
}

#[derive(Deserialize)]
pub struct KnownUrl {
    pub url_hash: String,
    pub cluster_id: Option<i64>,
}

pub async fn known_urls(db: &D1Database, hashes: &[String]) -> Result<Vec<KnownUrl>> {
    if hashes.is_empty() {
        return Ok(vec![]);
    }
    let json = serde_json::to_string(hashes).map_err(|e| Error::RustError(e.to_string()))?;
    db.prepare("SELECT url_hash, cluster_id FROM articles WHERE url_hash IN (SELECT value FROM json_each(?1))")
        .bind(&[text(&json)])?
        .all()
        .await?
        .results()
}

pub async fn source_urls(db: &D1Database) -> Result<Vec<(i64, String)>> {
    #[derive(Deserialize)]
    struct Row {
        id: i64,
        url: String,
    }
    let rows: Vec<Row> = db.prepare("SELECT id, url FROM sources").all().await?.results()?;
    Ok(rows.into_iter().map(|r| (r.id, r.url)).collect())
}

pub async fn found_source(db: &D1Database, name: &str, url: &str) -> Result<Option<i64>> {
    db.prepare("INSERT INTO sources (name, url, enabled) VALUES (?1, ?2, 0) ON CONFLICT (url) DO NOTHING")
        .bind(&[text(name), text(url)])?
        .run()
        .await?;
    db.prepare("SELECT id FROM sources WHERE url = ?1").bind(&[text(url)])?.first(Some("id")).await
}

pub async fn attach_article(db: &D1Database, url_hash: &str, cluster_id: i64, now: i64) -> Result<Option<i64>> {
    let id: Option<i64> = db
        .prepare("SELECT id FROM articles WHERE url_hash = ?1 AND cluster_id IS NULL")
        .bind(&[text(url_hash)])?
        .first(Some("id"))
        .await?;
    let Some(id) = id else {
        return Ok(None);
    };
    let attach = db.prepare("UPDATE articles SET cluster_id = ?2 WHERE id = ?1").bind(&[int(id), int(cluster_id)])?;
    let count = db
        .prepare(
            "UPDATE clusters SET updated_at = ?2,
                 source_count = (SELECT COUNT(DISTINCT source_id) FROM articles WHERE cluster_id = ?1)
             WHERE id = ?1",
        )
        .bind(&[int(cluster_id), int(now)])?;
    db.batch(vec![attach, count]).await?;
    Ok(Some(id))
}

pub struct LaneRow {
    pub cluster_id: i64,
    pub importance: i64,
    pub followed: bool,
    pub available: bool,
    pub outlet: news_core::urgent::Outlet,
}

pub async fn lane_rows(db: &D1Database, since: i64, min_importance: i64) -> Result<Vec<LaneRow>> {
    let rows = db
        .prepare(
            "SELECT c.id, c.importance, COALESCE(g.followed, 0), c.status NOT IN ('read', 'dismissed'),
                    a.source_id, s.major, s.state_media, s.state_aligned, MIN(a.published_at)
             FROM clusters c
             JOIN articles a ON a.cluster_id = c.id
             JOIN sources s ON s.id = a.source_id
             LEFT JOIN categories g ON g.slug = c.category
             WHERE c.importance >= ?2 AND c.updated_at >= ?1
             GROUP BY c.id, a.source_id",
        )
        .bind(&[int(since), int(min_importance)])?
        .raw_js_value()
        .await?;
    Ok(rows
        .iter()
        .filter_map(|row| {
            let row = row_array(row)?;
            let num = |i: u32| row.get(i).as_f64();
            Some(LaneRow {
                cluster_id: num(0)? as i64,
                importance: num(1)? as i64,
                followed: num(2)? != 0.0,
                available: num(3)? != 0.0,
                outlet: news_core::urgent::Outlet {
                    source_id: num(4)? as i64,
                    major: num(5)? != 0.0,
                    state_media: num(6)? != 0.0,
                    state_aligned: num(7)? != 0.0,
                    first_at: num(8)? as i64,
                },
            })
        })
        .collect())
}

pub async fn urgent_since(db: &D1Database, since: i64) -> Result<Vec<i64>> {
    #[derive(Deserialize)]
    struct Row {
        cluster_id: i64,
    }
    let rows: Vec<Row> = db
        .prepare("SELECT cluster_id FROM slots WHERE lane = 'urgent' AND placed_at >= ?1")
        .bind(&[int(since)])?
        .all()
        .await?
        .results()?;
    Ok(rows.into_iter().map(|r| r.cluster_id).collect())
}

pub async fn place_urgent(db: &D1Database, ids: &[i64], expire_before: i64, now: i64) -> Result<()> {
    let expire = db.prepare("DELETE FROM slots WHERE lane = 'urgent' AND placed_at < ?1").bind(&[int(expire_before)])?;
    let inserts = ids
        .iter()
        .map(|id| {
            db.prepare(
                "INSERT INTO slots (lane, slot_no, cluster_id, placed_at, score_json) VALUES ('urgent', ?1, ?1, ?2, '{}')
                 ON CONFLICT (lane, slot_no) DO NOTHING",
            )
            .bind(&[int(*id), int(now)])
        })
        .collect::<Result<Vec<_>>>()?;
    db.batch(std::iter::once(expire).chain(inserts).collect()).await.map(|_| ())
}

pub async fn urgent_visible(db: &D1Database) -> Result<Vec<i64>> {
    #[derive(Deserialize)]
    struct Row {
        cluster_id: i64,
    }
    let rows: Vec<Row> = db
        .prepare(
            "SELECT s.cluster_id FROM slots s JOIN clusters c ON c.id = s.cluster_id
             WHERE s.lane = 'urgent' AND c.status NOT IN ('read', 'dismissed')
             ORDER BY s.placed_at DESC",
        )
        .all()
        .await?
        .results()?;
    Ok(rows.into_iter().map(|r| r.cluster_id).collect())
}

pub async fn alert_checked(db: &D1Database, cluster_id: i64) -> Result<bool> {
    let n: Option<i64> = db
        .prepare("SELECT COUNT(*) AS n FROM alerts WHERE cluster_id = ?1")
        .bind(&[int(cluster_id)])?
        .first(Some("n"))
        .await?;
    Ok(n.unwrap_or(0) > 0)
}

pub async fn last_alert_sent(db: &D1Database) -> Result<Option<i64>> {
    let v: Option<Option<i64>> = db.prepare("SELECT MAX(sent_at) AS t FROM alerts").first(Some("t")).await?;
    Ok(v.flatten())
}

pub async fn record_alert(db: &D1Database, cluster_id: i64, confirmed: bool, reply: &str, sent_at: Option<i64>, delivered: i64, now: i64) -> Result<()> {
    db.prepare(
        "INSERT INTO alerts (cluster_id, checked_at, confirmed, reply, sent_at, delivered) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT (cluster_id) DO NOTHING",
    )
    .bind(&[int(cluster_id), int(now), int(i64::from(confirmed)), text(reply), sent_at.map_or(JsValue::NULL, int), int(delivered)])?
    .run()
    .await
    .map(|_| ())
}

#[derive(Deserialize)]
pub struct AlertView {
    pub cluster_id: i64,
    pub sent_at: i64,
}

pub async fn latest_alert(db: &D1Database) -> Result<Option<AlertView>> {
    db.prepare("SELECT cluster_id, sent_at FROM alerts WHERE sent_at IS NOT NULL ORDER BY sent_at DESC LIMIT 1")
        .first(None)
        .await
}

#[derive(Deserialize)]
pub struct AlertLog {
    pub cluster_id: i64,
    pub checked_at: i64,
    pub confirmed: i64,
    pub sent_at: Option<i64>,
    pub delivered: i64,
}

pub async fn recent_alerts(db: &D1Database, limit: i64) -> Result<Vec<AlertLog>> {
    db.prepare("SELECT cluster_id, checked_at, confirmed, sent_at, delivered FROM alerts ORDER BY checked_at DESC LIMIT ?1")
        .bind(&[int(limit)])?
        .all()
        .await?
        .results()
}

#[derive(Deserialize)]
pub struct Subscription {
    pub endpoint: String,
}

pub async fn subscriptions(db: &D1Database) -> Result<Vec<Subscription>> {
    db.prepare("SELECT endpoint FROM push_subscriptions").all().await?.results()
}

pub async fn save_subscription(db: &D1Database, endpoint: &str, p256dh: &str, auth: &str, now: i64) -> Result<()> {
    db.prepare(
        "INSERT INTO push_subscriptions (endpoint, p256dh, auth, created_at) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT (endpoint) DO UPDATE SET p256dh = excluded.p256dh, auth = excluded.auth",
    )
    .bind(&[text(endpoint), text(p256dh), text(auth), int(now)])?
    .run()
    .await
    .map(|_| ())
}

pub async fn delete_subscription(db: &D1Database, endpoint: &str) -> Result<()> {
    db.prepare("DELETE FROM push_subscriptions WHERE endpoint = ?1").bind(&[text(endpoint)])?.run().await.map(|_| ())
}

pub async fn cluster_leads(db: &D1Database, cluster_id: i64, limit: i64) -> Result<Vec<String>> {
    #[derive(Deserialize)]
    struct Row {
        line: String,
    }
    let rows: Vec<Row> = db
        .prepare(
            "SELECT s.name || ': ' || a.title || '. ' || COALESCE(substr(a.content_text, 1, 600), '') AS line
             FROM articles a JOIN sources s ON s.id = a.source_id
             WHERE a.cluster_id = ?1 AND s.paywalled = 0
             ORDER BY s.major DESC, a.published_at
             LIMIT ?2",
        )
        .bind(&[int(cluster_id), int(limit)])?
        .all()
        .await?
        .results()?;
    Ok(rows.into_iter().map(|r| r.line).collect())
}

pub async fn cluster_headline(db: &D1Database, cluster_id: i64) -> Result<Option<String>> {
    db.prepare(
        "SELECT COALESCE((SELECT json_extract(y.body_json, '$.synthesis.headline') FROM syntheses y
                          WHERE y.cluster_id = c.id AND y.status = 'ok' ORDER BY y.version DESC LIMIT 1), c.headline) AS h
         FROM clusters c WHERE c.id = ?1",
    )
    .bind(&[int(cluster_id)])?
    .first(Some("h"))
    .await
}

pub async fn usage_since(db: &D1Database, days_back: i64) -> Result<(String, Vec<news_core::cost::Usage>)> {
    #[derive(Deserialize)]
    struct Row {
        day: String,
        stage: String,
        model: String,
        input_tokens: i64,
        output_tokens: i64,
    }
    let today: Option<String> = db.prepare("SELECT date('now') AS d").first(Some("d")).await?;
    let rows: Vec<Row> = db
        .prepare(
            "SELECT day, stage, model, input_tokens, output_tokens FROM usage
             WHERE day >= MIN(date('now', 'start of month'), date('now', ?1))",
        )
        .bind(&[text(&format!("-{} days", days_back.max(1)))])?
        .all()
        .await?
        .results()?;
    let usage = rows
        .into_iter()
        .map(|r| news_core::cost::Usage {
            day: r.day,
            stage: r.stage,
            model: r.model,
            input_tokens: u64::try_from(r.input_tokens).unwrap_or(0),
            output_tokens: u64::try_from(r.output_tokens).unwrap_or(0),
        })
        .collect();
    Ok((today.unwrap_or_default(), usage))
}
