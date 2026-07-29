use news_core::cluster::{
    best_match, centroid_add, decide, may_recluster, merge_reading, parse_yes_no, same_event_prompt, within_ask_budget,
    Decision, Thresholds, SAME_EVENT_SYSTEM,
};
use news_core::embed::{decode_i8, encode, encode_i8, input, normalize, ready};
use worker::{console_error, console_log, D1Database, Env, Result};

use crate::db;

const RUN_LIMIT: i64 = 100;
const MAX_ASKS_PER_RUN: usize = 30;

struct Active {
    id: i64,
    centroid: Vec<f32>,
    members: i64,
    sources: Vec<i64>,
}

struct Settings {
    embed_model: String,
    same_event_model: String,
    batch: usize,
    max_chars: usize,
    wait_secs: i64,
    thresholds: Thresholds,
    window_secs: i64,
}

async fn settings(db: &D1Database) -> Result<Settings> {
    let wait_hours: i64 = db::setting(db, "embed_wait_hours").await?;
    let window_hours: i64 = db::setting(db, "cluster_window_hours").await?;
    Ok(Settings {
        embed_model: db::setting(db, "embed_model").await?,
        same_event_model: db::setting(db, "same_event_model").await?,
        batch: db::setting(db, "embed_batch").await?,
        max_chars: db::setting(db, "embed_max_chars").await?,
        wait_secs: wait_hours * 3600,
        thresholds: Thresholds {
            join_at: db::setting(db, "cluster_join_similarity").await?,
            new_at: db::setting(db, "cluster_new_similarity").await?,
            same_source_ask_at: db::setting(db, "cluster_same_source_similarity").await?,
        },
        window_secs: window_hours * 3600,
    })
}

async fn same_event(env: &Env, db: &D1Database, model: &str, article: (&str, &str), cluster_id: i64) -> Result<bool> {
    let Some((title, lead)) = db::cluster_sample(db, cluster_id).await? else {
        return Ok(false);
    };
    let prompt = same_event_prompt(article, (&title, &lead));
    let ai = crate::ai::Ai::new(env, db).await?;
    let reply = ai.chat("same_event", model, SAME_EVENT_SYSTEM, &prompt, 3).await?;
    Ok(parse_yes_no(&reply))
}

async fn load_active(db: &D1Database, since: i64) -> Result<Vec<Active>> {
    Ok(db::active_clusters(db, since)
        .await?
        .into_iter()
        .filter_map(|c| {
            Some(Active { id: c.id, centroid: decode_i8(&c.centroid)?, members: c.members, sources: c.sources })
        })
        .collect())
}

#[derive(Default)]
pub struct Stats {
    pub loaded: usize,
    pub load_ms: u64,
    pub match_ms: u64,
    pub embedded: usize,
    pub joined: usize,
    pub created: usize,
    pub asked: usize,
}

pub async fn run(env: &Env) -> Result<Stats> {
    let db = db::db(env)?;
    let s = settings(&db).await?;
    let now = crate::ingest::now();
    let rows: Vec<db::EmbedRow> = db::embed_queue(&db, RUN_LIMIT)
        .await?
        .into_iter()
        .filter(|r| ready(&r.content_origin, r.fetch_note.as_deref(), r.fetched_at, now, s.wait_secs))
        .collect();
    if rows.is_empty() {
        return Ok(Stats::default());
    }

    let load_start = worker::Date::now().as_millis();
    let active = load_active(&db, now - s.window_secs).await?;
    let stats = Stats { loaded: active.len(), load_ms: worker::Date::now().as_millis() - load_start, ..Stats::default() };
    let mut run = Run { active, stats };
    let match_start = worker::Date::now().as_millis();
    for chunk in rows.chunks(s.batch.max(1)) {
        let texts: Vec<String> = chunk.iter().map(|r| input(&r.title, r.lead.as_deref(), s.max_chars)).collect();
        let vectors = crate::ai::Ai::new(env, &db).await?.embed("embed", &s.embed_model, &texts).await?;
        let embedded: Vec<(&db::EmbedRow, Vec<f32>)> =
            chunk.iter().zip(vectors).filter_map(|(r, v)| normalize(&v).map(|n| (r, n))).collect();
        run.stats.embedded += embedded.len();
        for (row, vector) in &embedded {
            place(env, &db, &s, &mut run, row, vector, now).await?;
        }
    }
    let mut stats = run.stats;
    stats.match_ms = worker::Date::now().as_millis() - match_start;
    console_log!(
        "cluster: loaded {} centroids in {} ms, clustered in {} ms; embedded {}, joined {}, new {}, asked {}",
        stats.loaded,
        stats.load_ms,
        stats.match_ms,
        stats.embedded,
        stats.joined,
        stats.created,
        stats.asked
    );
    Ok(stats)
}

struct Run {
    active: Vec<Active>,
    stats: Stats,
}

async fn place(env: &Env, db: &D1Database, s: &Settings, run: &mut Run, row: &db::EmbedRow, vector: &[f32], now: i64) -> Result<()> {
    let embedding = encode(vector);
    let own = match row.cluster_id {
        Some(own) if may_recluster(row.cluster_size) => own,
        _ => return db::save_embeddings(db, &[(row.id, embedding)], now).await,
    };
    let candidates = run.active.iter().filter(|c| c.id != own).map(|c| (c.id, c.centroid.as_slice()));
    let best = best_match(vector, candidates);
    let same_source = best
        .and_then(|(id, _)| run.active.iter().find(|c| c.id == id))
        .is_some_and(|c| c.sources.contains(&row.source_id));
    let first = decide(best, s.thresholds, same_source);
    let decision = match within_ask_budget(first, run.stats.asked, MAX_ASKS_PER_RUN) {
        Decision::Ask(target) => {
            run.stats.asked += 1;
            let lead = row.lead.as_deref().unwrap_or("");
            match same_event(env, db, &s.same_event_model, (&row.title, lead), target).await {
                Ok(true) => Decision::Join(target),
                Ok(false) => Decision::New,
                Err(e) => {
                    console_error!("cluster: article_id={} same-event check failed: {e}", row.id);
                    Decision::New
                }
            }
        }
        d => d,
    };
    if let Decision::Join(target) = decision {
        if let Some(t) = run.active.iter_mut().find(|c| c.id == target) {
            let centroid = centroid_add(&t.centroid, t.members, vector);
            let members = t.members + 1;
            let target_state = db::read_state(db, target).await?;
            let moved_state = db::read_state(db, own).await?;
            let merged = merge_reading(target_state, moved_state);
            db::join_cluster(
                db,
                &db::JoinCluster {
                    article_id: row.id,
                    embedding: &embedding,
                    from: own,
                    to: target,
                    centroid: &encode_i8(&centroid),
                    members,
                    mark_saved: merged.saved && !target_state.saved,
                    now,
                },
            )
            .await?;
            t.centroid = centroid;
            t.members = members;
            if !t.sources.contains(&row.source_id) {
                t.sources.push(row.source_id);
            }
            run.stats.joined += 1;
            return Ok(());
        }
    }
    db::start_cluster(db, row.id, own, &embedding, &encode_i8(vector), now).await?;
    run.active.push(Active { id: own, centroid: vector.to_vec(), members: 1, sources: vec![row.source_id] });
    run.stats.created += 1;
    Ok(())
}
