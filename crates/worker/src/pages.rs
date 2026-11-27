use news_core::classify::{evaluate, parse, system_prompt, user_prompt, Label, Truth, CONTENT_TYPES, NO_CATEGORY};
use news_core::prefilter::floor_table;
use worker::{D1Database, Env, FormEntry, Request, Response, Result};

use crate::{db, ingest, ui, views};

const LABEL_SAMPLE: i64 = 100;
const LABEL_PER_SOURCE: i64 = 8;
const MAX_MISSES: usize = 40;

pub async fn category_names(db: &D1Database) -> Result<Vec<(String, String)>> {
    Ok(db::categories(db).await?.into_iter().map(|c| (c.slug, c.name)).collect())
}

pub async fn cards(db: &D1Database, rows: &[db::CardRow], why: &[(i64, String)]) -> Result<Vec<ui::Card>> {
    let ids: Vec<i64> = rows.iter().map(|r| r.id).collect();
    let members = db::members(db, &ids).await?;
    let names = category_names(db).await?;
    Ok(views::cards(rows, &members, &views::Context { category_names: &names, why }))
}

pub async fn slot_cards(db: &D1Database, only: Option<&[i64]>) -> Result<Vec<ui::Card>> {
    let slots: Vec<db::SlotView> = db::slot_views(db)
        .await?
        .into_iter()
        .filter(|s| only.is_none_or(|ids| ids.contains(&s.cluster_id)))
        .collect();
    let ids: Vec<i64> = slots.iter().map(|s| s.cluster_id).collect();
    let rows = db::cards_by_id(db, &ids).await?;
    let why: Vec<(i64, String)> = slots.iter().map(|s| (s.cluster_id, s.score_json.clone())).collect();
    let mut built = cards(db, &rows, &why).await?;
    built.sort_by_key(|c| slots.iter().position(|s| s.cluster_id == c.id));
    Ok(built)
}

pub async fn ten(env: &Env) -> Result<Response> {
    let db = db::db(env)?;
    let items = slot_cards(&db, None).await?;
    let urgent = urgent_cards(&db).await?;
    let warning = crate::budget::report(&db).await?.warning();
    Response::from_html(ui::ten_page(&items, &urgent, warning.as_deref(), ingest::now()))
}

pub async fn replacements(db: &D1Database, before: &[i64]) -> Result<String> {
    let now = ingest::now();
    let placed = crate::ranking::reallocate(db, now).await?;
    let new_ids: Vec<i64> = placed.iter().map(|(_, c)| *c).filter(|c| !before.contains(c)).collect();
    if new_ids.is_empty() {
        return Ok(String::new());
    }
    let cards = slot_cards(db, Some(&new_ids)).await?;
    Ok(cards.iter().map(|c| ui::card_html(c, now)).collect())
}

pub async fn ranking_section(db: &D1Database) -> Result<String> {
    let categories: Vec<ui::CategoryView> = db::categories(db)
        .await?
        .into_iter()
        .map(|c| ui::CategoryView { name: c.name, description: c.description, gate: c.gate })
        .collect();
    let counts = db::pipeline_counts(db, ingest::now() - 86_400).await?;
    let view = counts.map_or(
        ui::PipelineView { prefilter_passed: 0, prefilter_archived: 0, classified: 0, classify_invalid: 0 },
        |c| ui::PipelineView {
            prefilter_passed: c.prefilter_passed,
            prefilter_archived: c.prefilter_archived,
            classified: c.classified,
            classify_invalid: c.classify_invalid,
        },
    );
    Ok(ui::ranking_section(&categories, &view))
}

pub async fn labels(env: &Env) -> Result<Response> {
    let db = db::db(env)?;
    let items: Vec<ui::LabelItem> = db::label_sample(&db, LABEL_SAMPLE, LABEL_PER_SOURCE)
        .await?
        .into_iter()
        .map(|r| ui::LabelItem {
            id: r.id,
            title: r.title,
            lead: r.lead,
            source_name: r.source_name,
            category: r.category,
            importance: r.importance,
            content_type: r.content_type,
            labelled: r.labelled != 0,
        })
        .collect();
    let names = category_names(&db).await?;
    Response::from_html(ui::labels_page(&items, &names, &CONTENT_TYPES))
}

fn field(form: &worker::FormData, key: &str) -> Option<String> {
    match form.get(key) {
        Some(FormEntry::Field(v)) if !v.trim().is_empty() => Some(v.trim().to_string()),
        _ => None,
    }
}

pub async fn save_label(mut req: Request, env: &Env, id: i64) -> Result<Response> {
    let db = db::db(env)?;
    let form = req.form_data().await?;
    let names = category_names(&db).await?;
    let category = field(&form, "category").filter(|c| c == NO_CATEGORY || names.iter().any(|(s, _)| s == c));
    let importance = field(&form, "importance").and_then(|v| v.parse::<i64>().ok()).filter(|n| (1..=10).contains(n));
    let content_type = field(&form, "content_type").filter(|t| CONTENT_TYPES.contains(&t.as_str()));
    db::save_label(
        &db,
        &db::NewLabel {
            article_id: id,
            category: category.as_deref(),
            importance,
            content_type: content_type.as_deref(),
            now: ingest::now(),
        },
    )
    .await?;
    if req.headers().get("X-Requested-With")?.as_deref() == Some("fetch") {
        return Response::empty().map(|r| r.with_status(204));
    }
    Response::redirect_with_status(req.url()?.join("/settings/labels")?, 303)
}

fn describe(category: Option<&str>, importance: u8, content_type: &str) -> String {
    format!("{} · {importance} · {}", category.unwrap_or(NO_CATEGORY), content_type.replace('_', " "))
}

pub async fn eval(req: Request, env: &Env) -> Result<Response> {
    let db = db::db(env)?;
    let models: Vec<String> = db::setting(&db, "eval_models").await?;
    let wanted = req.url()?.query_pairs().find(|(k, _)| k == "model").map(|(_, v)| v.into_owned());
    let model = wanted.filter(|m| models.contains(m));
    let rows = db::labelled(&db).await?;
    let truths: Vec<Truth> = rows
        .iter()
        .map(|r| Truth {
            category: (r.category != NO_CATEGORY).then(|| r.category.clone()),
            importance: u8::try_from(r.importance.clamp(1, 10)).unwrap_or(1),
            content_type: r.content_type.clone(),
        })
        .collect();

    let mut report = None;
    let mut misses: Vec<(String, String, String)> = Vec::new();
    let mut call_errors: Vec<String> = Vec::new();
    if let Some(model) = model.as_deref() {
        let cats = db::categories(&db).await?;
        let pairs: Vec<(&str, &str)> = cats.iter().map(|c| (c.slug.as_str(), c.description.as_str())).collect();
        let slugs: Vec<&str> = cats.iter().map(|c| c.slug.as_str()).collect();
        let system = system_prompt(&pairs);
        let batch: usize = db::setting(&db, "classify_batch").await?;
        let mut predicted: Vec<Option<Label>> = Vec::with_capacity(rows.len());
        let ai = crate::ai::Ai::new(env, &db).await?;
        for chunk in rows.chunks(batch.max(1)) {
            let articles: Vec<(&str, &str)> = chunk.iter().map(|r| (r.title.as_str(), r.lead.as_deref().unwrap_or(""))).collect();
            let max_tokens = 90 * chunk.len() as u32 + 40;
            let labels = match ai.chat("eval", model, &system, &user_prompt(&articles), max_tokens).await {
                Ok(reply) => parse(&reply, chunk.len(), &slugs),
                Err(e) => {
                    worker::console_error!("eval: {model} call failed: {e}");
                    call_errors.push(e.to_string());
                    vec![None; chunk.len()]
                }
            };
            predicted.extend(labels);
        }
        let pairs: Vec<(Truth, Option<Label>)> = truths.iter().cloned().zip(predicted).collect();
        misses = rows
            .iter()
            .zip(&pairs)
            .filter(|(_, (t, l))| {
                l.as_ref().is_none_or(|l| l.category != t.category || l.importance.abs_diff(t.importance) > 2)
            })
            .take(MAX_MISSES)
            .map(|(r, (t, l))| {
                (
                    r.title.clone(),
                    describe(t.category.as_deref(), t.importance, &t.content_type),
                    l.as_ref()
                        .map_or_else(|| "invalid reply".to_string(), |l| describe(l.category.as_deref(), l.importance, &l.content_type)),
                )
            })
            .collect();
        report = Some(evaluate(&pairs));
    }

    let points: Vec<(f32, bool)> = rows
        .iter()
        .zip(&truths)
        .filter_map(|(r, t)| r.prefilter_sim.map(|s| (s as f32, t.category.is_some())))
        .collect();
    let floors: Vec<f32> = (0..=12).map(|i| 0.30 + 0.025 * i as f32).collect();
    let table = floor_table(&points, &floors);
    let model_refs: Vec<&str> = models.iter().map(String::as_str).collect();
    Response::from_html(ui::eval_page(&ui::EvalView {
        model: model.as_deref().unwrap_or(""),
        models: &model_refs,
        report: report.as_ref(),
        call_errors: &call_errors,
        floors: &table,
        misses: &misses,
    }))
}

const WEIGHTS_SHOWN: i64 = 300;
const WRITERS_SHOWN: i64 = 100;
const ONBOARDING_WINDOW_SECS: i64 = 7 * 86_400;

pub async fn learning(req: Request, env: &Env) -> Result<Response> {
    let db = db::db(env)?;
    let url = req.url()?;
    let param = |k: &str| url.query_pairs().find(|(key, _)| key == k).map(|(_, v)| v.trim().to_string()).unwrap_or_default();
    let q = param("q");
    let notice = param("done");
    let notice = match notice.as_str() {
        "import" => Some("labels imported as calibration ratings"),
        "reset" => Some("weights recomputed from the full feedback log"),
        _ => None,
    };
    let weights = db::weight_views(&db, WEIGHTS_SHOWN).await?;
    let writers = db::writers(&db, &q, WRITERS_SHOWN).await?;
    let counts = db::feedback_counts(&db).await?;
    let pending = db::labels_to_import(&db)
        .await?
        .iter()
        .filter(|l| news_core::feedback::from_label(l.importance, l.category == NO_CATEGORY).is_some())
        .count();
    let (explicit, implicit, onboarding) = counts.map_or((0, 0, 0), |c| (c.explicit, c.implicit, c.onboarding));
    Response::from_html(ui::learning_page(&ui::LearningView {
        weights: &weights,
        writers: &writers,
        q: &q,
        explicit,
        implicit,
        onboarding,
        labels_pending: pending,
        notice,
    }))
}

pub async fn set_writer(mut req: Request, env: &Env, author_id: i64) -> Result<Response> {
    let db = db::db(env)?;
    let form = req.form_data().await?;
    let status = field(&form, "status").filter(|s| ["favourite", "neutral", "blocked"].contains(&s.as_str()));
    let Some(status) = status else {
        return Response::error("unknown status", 400);
    };
    db::set_author_status(&db, author_id, &status).await?;
    let q = field(&form, "q").unwrap_or_default();
    let target = format!("/settings/learning?{}", news_core::html::query_string(&[("q", q.as_str())]));
    Response::redirect_with_status(req.url()?.join(&target)?, 303)
}

pub async fn learning_action(req: Request, env: &Env, action: &str) -> Result<Response> {
    let db = db::db(env)?;
    let now = ingest::now();
    match action {
        "import" => {
            crate::learn::import_labels(&db, now).await?;
        }
        "reset" => {
            crate::learn::replay_all(&db, now).await?;
        }
        _ => return Response::error("not found", 404),
    }
    Response::redirect_with_status(req.url()?.join(&format!("/settings/learning?done={action}"))?, 303)
}

pub async fn onboarding(env: &Env) -> Result<Response> {
    let db = db::db(env)?;
    let now = ingest::now();
    let size: usize = db::setting(&db, "onboarding_size").await?;
    let candidates: Vec<(i64, String, String)> = db::onboarding_candidates(&db, now - ONBOARDING_WINDOW_SECS)
        .await?
        .into_iter()
        .map(|c| (c.id, c.category, c.content_type))
        .collect();
    let ids = news_core::feedback::onboarding_sample(&candidates, size);
    let rows = db::cards_by_id(&db, &ids).await?;
    let mut built = cards(&db, &rows, &[]).await?;
    built.sort_by_key(|c| ids.iter().position(|id| *id == c.id));
    Response::from_html(ui::onboarding_page(&built, now))
}

pub async fn urgent_cards(db: &D1Database) -> Result<Vec<ui::Card>> {
    let ids = db::urgent_visible(db).await?;
    let rows = db::cards_by_id(db, &ids).await?;
    let mut built = cards(db, &rows, &[]).await?;
    built.sort_by_key(|c| ids.iter().position(|id| *id == c.id));
    Ok(built)
}

pub async fn alerts_section(env: &Env, db: &D1Database) -> Result<String> {
    let subscribed = db::subscriptions(db).await?.len();
    let recent = db::recent_alerts(db, 10).await?;
    let mut rows: Vec<(String, db::AlertLog)> = Vec::with_capacity(recent.len());
    for a in recent {
        let headline = db::cluster_headline(db, a.cluster_id).await?.unwrap_or_default();
        rows.push((headline, a));
    }
    Ok(ui::alerts_section(crate::alerts::public_key(env).as_deref(), subscribed, &rows, ingest::now()))
}

#[derive(serde::Deserialize)]
struct Keys {
    p256dh: String,
    auth: String,
}

#[derive(serde::Deserialize)]
struct PushSubscription {
    endpoint: String,
    keys: Option<Keys>,
}

pub async fn push_subscribe(mut req: Request, env: &Env) -> Result<Response> {
    let db = db::db(env)?;
    let Ok(sub) = req.json::<PushSubscription>().await else {
        return Response::error("bad subscription", 400);
    };
    let (Some(keys), Ok(_)) = (sub.keys, news_core::vapid::audience(&sub.endpoint)) else {
        return Response::error("bad subscription", 400);
    };
    db::save_subscription(&db, &sub.endpoint, &keys.p256dh, &keys.auth, ingest::now()).await?;
    Response::empty().map(|r| r.with_status(204))
}

pub async fn push_unsubscribe(mut req: Request, env: &Env) -> Result<Response> {
    let db = db::db(env)?;
    let Ok(sub) = req.json::<PushSubscription>().await else {
        return Response::error("bad subscription", 400);
    };
    db::delete_subscription(&db, &sub.endpoint).await?;
    Response::empty().map(|r| r.with_status(204))
}

pub async fn latest_alert(env: &Env) -> Result<Response> {
    let db = db::db(env)?;
    let now = ingest::now();
    let fresh = db::latest_alert(&db).await?.filter(|a| news_core::vapid::alert_still_deliverable(a.sent_at, now));
    let body = match fresh {
        Some(a) => serde_json::json!({
            "title": "news alert",
            "body": db::cluster_headline(&db, a.cluster_id).await?.unwrap_or_default(),
            "url": format!("/story/{}", a.cluster_id),
        }),
        None => serde_json::json!({ "title": "news reader", "body": "test alert: alerts reach this phone", "url": "/settings" }),
    };
    let mut resp = Response::from_json(&body)?;
    resp.headers_mut().set("Cache-Control", "no-store")?;
    Ok(resp)
}

pub async fn test_alert(req: Request, env: &Env) -> Result<Response> {
    let db = db::db(env)?;
    let sent = crate::alerts::send_all(env, &db, ingest::now()).await?;
    Response::redirect_with_status(req.url()?.join(&format!("/settings?test_alert={sent}#alerts"))?, 303)
}
