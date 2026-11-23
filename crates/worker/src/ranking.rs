use std::collections::HashSet;

use news_core::classify::{parse, summarize, system_prompt, user_prompt, ArticleLabel, Label};
use news_core::cluster::{lead_article, LeadCandidate};
use news_core::embed::{decode, decode_i8, dot, encode_i8, normalize};
use news_core::extract::has_full_text;
use news_core::feedback::{self, Entity};
use news_core::prefilter::{best_profile, passes};
use news_core::scoring::{is_long_form, score, HalfLives, Inputs, Params, Weights};
use news_core::slots::{allocate, Candidate, Params as SlotParams, Placed};
use worker::{console_error, console_log, D1Database, Env, Result};

use crate::db;

const PREFILTER_LIMIT: i64 = 300;
const CLASSIFY_LIMIT: i64 = 40;
const WINDOW_SECS: i64 = 10 * 86_400;
const TOKENS_PER_ARTICLE: u32 = 90;

pub struct Profiles {
    liked: Vec<(String, Vec<f32>)>,
    disliked: Vec<(String, Vec<f32>)>,
}

impl Profiles {
    fn liked_for(&self, category: &str) -> Option<&[f32]> {
        self.liked.iter().find(|(c, _)| c == category).map(|(_, v)| v.as_slice())
    }

    fn disliked_for(&self, category: &str) -> Option<&[f32]> {
        self.disliked.iter().find(|(c, _)| c == category).map(|(_, v)| v.as_slice())
    }
}

pub async fn ensure_profiles(env: &Env, db: &D1Database, now: i64) -> Result<usize> {
    let missing = db::missing_profiles(db).await?;
    if missing.is_empty() {
        return Ok(0);
    }
    let model: String = db::setting(db, "embed_model").await?;
    let texts: Vec<String> = missing.iter().map(|c| format!("{}: {}", c.name, c.description)).collect();
    let vectors = crate::ai::Ai::new(env, db).await?.embed("profiles", &model, &texts).await?;
    let rows: Vec<(String, Vec<u8>)> = missing
        .iter()
        .zip(vectors)
        .filter_map(|(c, v)| normalize(&v).map(|n| (c.slug.clone(), encode_i8(&n))))
        .collect();
    db::save_profiles(db, &rows, now).await?;
    Ok(rows.len())
}

pub async fn load_profiles(db: &D1Database) -> Result<Profiles> {
    let all = db::profiles(db).await?;
    let pick = |kind: &str| {
        all.iter()
            .filter(|p| p.kind == kind)
            .filter_map(|p| Some((p.category.clone(), decode_i8(&p.vector)?)))
            .collect()
    };
    Ok(Profiles { liked: pick("liked"), disliked: pick("disliked") })
}

pub async fn prefilter(db: &D1Database, profiles: &Profiles) -> Result<(usize, usize)> {
    let floor: f32 = db::setting(db, "prefilter_floor").await?;
    let rows = db::prefilter_queue(db, PREFILTER_LIMIT).await?;
    let results: Vec<(i64, bool, Option<f32>)> = rows
        .iter()
        .map(|r| {
            let best = decode(&r.embedding).and_then(|v| {
                best_profile(&v, profiles.liked.iter().map(|(c, p)| (c.as_str(), p.as_slice()))).map(|(_, s)| s)
            });
            (r.id, passes(best, floor, r.always_classify), best)
        })
        .collect();
    db::save_prefilter(db, &results).await?;
    let passed = results.iter().filter(|r| r.1).count();
    Ok((passed, results.len() - passed))
}

pub async fn classify(env: &Env, db: &D1Database, now: i64) -> Result<(usize, usize, Vec<i64>)> {
    let model: String = db::setting(db, "classify_model").await?;
    let batch: usize = db::setting(db, "classify_batch").await?;
    let cats = db::categories(db).await?;
    let pairs: Vec<(&str, &str)> = cats.iter().map(|c| (c.slug.as_str(), c.description.as_str())).collect();
    let slugs: Vec<&str> = cats.iter().map(|c| c.slug.as_str()).collect();
    let system = system_prompt(&pairs);
    let rows = db::classify_queue(db, CLASSIFY_LIMIT).await?;
    let ai = crate::ai::Ai::new(env, db).await?;
    let (mut ok, mut invalid, mut touched) = (0, 0, HashSet::new());
    for chunk in rows.chunks(batch.max(1)) {
        let articles: Vec<(&str, &str)> = chunk.iter().map(|r| (r.title.as_str(), r.lead.as_deref().unwrap_or(""))).collect();
        let max_tokens = TOKENS_PER_ARTICLE * chunk.len() as u32 + 40;
        let reply = match ai.chat("classify", &model, &system, &user_prompt(&articles), max_tokens).await {
            Ok(r) => r,
            Err(e) => {
                console_error!("classify: batch of {} failed, will retry: {e}", chunk.len());
                break;
            }
        };
        let labels: Vec<Option<Label>> = parse(&reply, chunk.len(), &slugs);
        let saved: Vec<db::Classified> = chunk
            .iter()
            .zip(&labels)
            .map(|(r, l)| db::Classified { id: r.id, label: l.as_ref(), now })
            .collect();
        db::save_classified(db, &saved).await?;
        ok += labels.iter().filter(|l| l.is_some()).count();
        invalid += labels.iter().filter(|l| l.is_none()).count();
        touched.extend(chunk.iter().filter_map(|r| r.cluster_id));
    }
    Ok((ok, invalid, touched.into_iter().collect()))
}

pub async fn summarize_clusters(db: &D1Database, cluster_ids: &[i64]) -> Result<()> {
    for &cluster_id in cluster_ids {
        let rows = db::cluster_labels(db, cluster_id).await?;
        let lead = lead_article(
            &rows
                .iter()
                .map(|r| LeadCandidate {
                    id: r.id,
                    primary: r.primary_source != 0,
                    full_text: has_full_text(&r.content_origin, r.fetch_note.as_deref()),
                    chars: usize::try_from(r.chars).unwrap_or(0),
                })
                .collect::<Vec<_>>(),
        );
        let labels: Vec<ArticleLabel> = rows
            .iter()
            .filter_map(|r| {
                Some(ArticleLabel {
                    category: r.category.clone(),
                    subtopic: r.subtopic.clone().unwrap_or_default(),
                    importance: u8::try_from(r.importance?).ok()?,
                    content_type: r.content_type.clone()?,
                    is_lead: Some(r.id) == lead,
                })
            })
            .collect();
        if let Some(summary) = summarize(&labels) {
            db::save_cluster_label(db, cluster_id, &summary).await?;
        }
    }
    Ok(())
}

async fn score_params(db: &D1Database) -> Result<(Weights, Params)> {
    let weights: Weights = db::setting(db, "score_weights").await?;
    let params = Params {
        interest_floor: db::setting(db, "interest_floor").await?,
        interest_ceiling: db::setting(db, "interest_ceiling").await?,
        half_lives: db::setting::<HalfLives>(db, "recency_half_life_hours").await?,
        all_blocked_penalty: db::setting(db, "all_blocked_penalty").await?,
        updated_boost: db::setting(db, "updated_boost").await?,
        favourite_bonus: db::setting(db, "favourite_author_bonus").await?,
        importance_bias_points: db::setting(db, "importance_bias_points").await?,
        long_form_penalty_max: db::setting(db, "long_form_penalty_max").await?,
    };
    Ok((weights, params))
}

pub async fn score_all(db: &D1Database, profiles: &Profiles, now: i64) -> Result<usize> {
    let (weights, params) = score_params(db).await?;
    let learned = db::weights(db).await?;
    let rows = db::score_candidates(db, now - WINDOW_SECS).await?;
    let scored: Vec<db::Scored> = rows
        .iter()
        .map(|r| {
            let centroid = r.centroid.as_deref().and_then(decode_i8);
            let sim = |p: Option<&[f32]>| centroid.as_deref().zip(p).map(|(c, p)| f64::from(dot(c, p)));
            let types: Vec<String> = r.content_types.as_deref().and_then(|t| serde_json::from_str(t).ok()).unwrap_or_default();
            let inputs = Inputs {
                liked_similarity: sim(profiles.liked_for(&r.category)),
                disliked_similarity: sim(profiles.disliked_for(&r.category)),
                importance: u8::try_from(r.importance.clamp(0, 10)).unwrap_or(0),
                topic_weight: feedback::topic_weight(&learned, r.subtopic.as_deref(), &r.category),
                source_weight: feedback::mean_weight(&learned, &r.source_ids.iter().map(|id| Entity::Source(*id)).collect::<Vec<_>>()),
                author_weight: feedback::mean_weight(&learned, &r.author_ids.iter().map(|id| Entity::Author(*id)).collect::<Vec<_>>()),
                favourite_author: r.favourite_author,
                importance_bias: feedback::importance_bias(&learned, r.subtopic.as_deref(), &r.category),
                long_form_bias: feedback::content_type_bias(&learned, &r.category),
                independent_sources: usize::try_from(r.source_count).unwrap_or(0),
                has_primary: r.has_primary,
                age_hours: (now - r.latest_at) as f64 / 3600.0,
                long_form: is_long_form(&types),
                all_blocked: r.all_blocked,
                author_blocked: r.all_authors_blocked,
                updated: news_core::synth::is_updated(r.seen_version, r.latest_version),
            };
            let breakdown = score(&inputs, &weights, &params);
            let json = serde_json::to_string(&breakdown).unwrap_or_else(|_| "{}".into());
            db::Scored { id: r.id, score: breakdown.total, importance: i64::from(breakdown.importance), json }
        })
        .collect();
    db::save_scores(db, &scored, now).await?;
    Ok(scored.len())
}

pub async fn reallocate(db: &D1Database, now: i64) -> Result<Vec<(i64, i64)>> {
    let params = SlotParams {
        slots: news_core::MAIN_SLOTS,
        per_category: news_core::slots::PER_CATEGORY,
        third_slot_importance: db::setting(db, "third_slot_importance").await?,
        global_floor: db::setting(db, "global_floor").await?,
        replace_margin: db::setting(db, "slot_replace_margin").await?,
    };
    let candidates: Vec<Candidate> = db::slot_candidates(db, now - WINDOW_SECS)
        .await?
        .into_iter()
        .map(|r| Candidate {
            cluster_id: r.id,
            category: r.category,
            importance: u8::try_from(r.importance.unwrap_or(0).clamp(0, 10)).unwrap_or(0),
            gate: u8::try_from(r.gate.unwrap_or(10).clamp(0, 10)).unwrap_or(10),
            score: r.score.unwrap_or(0.0),
            available: r.available != 0,
        })
        .collect();
    let current: Vec<Placed> = db::current_slots(db)
        .await?
        .into_iter()
        .map(|s| Placed { slot_no: usize::try_from(s.slot_no).unwrap_or(usize::MAX), cluster_id: s.cluster_id })
        .collect();
    let placed: Vec<(i64, i64)> = allocate(&candidates, &current, &params)
        .into_iter()
        .map(|p| (p.slot_no as i64, p.cluster_id))
        .collect();
    db::save_slots(db, &placed, now).await?;
    Ok(placed)
}

pub async fn run(env: &Env) -> Result<()> {
    let db = db::db(env)?;
    let now = crate::ingest::now();
    let seeded = ensure_profiles(env, &db, now).await?;
    let profiles = load_profiles(&db).await?;
    let (passed, failed) = prefilter(&db, &profiles).await?;
    let (classified, invalid, touched) = classify(env, &db, now).await?;
    summarize_clusters(&db, &touched).await?;
    let scored = score_all(&db, &profiles, now).await?;
    let placed = reallocate(&db, now).await?;
    let urgent = crate::alerts::run_lane(&db, now).await?;
    console_log!(
        "rank: profiles seeded {seeded}; prefilter {passed} passed, {failed} archived; classified {classified}, invalid {invalid}; scored {scored}; slots {}; urgent +{urgent}",
        placed.len()
    );
    Ok(())
}
