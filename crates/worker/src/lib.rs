mod ai;
mod clustering;
mod db;
mod enrich;
mod img;
mod ingest;
mod net;
mod ui;

use enrich::{EnrichJob, Outcome, RecheckJob};
use ingest::IngestJob;
use news_core::html::local_path;
use news_core::removed::recheck_on_open;
use news_core::retention::cutoffs;
use news_core::search::{day_end, day_start, fts_query};
use serde::Deserialize;
use worker::*;

#[derive(Deserialize)]
#[serde(untagged)]
enum Job {
    Ingest(IngestJob),
    Enrich(EnrichJob),
    Recheck(RecheckJob),
}

const DAILY_CRON: &str = "0 11 * * *";

fn parse_cursor(raw: &str) -> Option<(i64, i64)> {
    let (t, id) = raw.split_once('.')?;
    Some((t.parse().ok()?, id.parse().ok()?))
}

fn cursor_after(rows: &[db::CardRow], limit: i64) -> Option<String> {
    (rows.len() as i64 == limit)
        .then(|| rows.last().map(|r| format!("{}.{}", r.latest_at, r.id)))
        .flatten()
}

fn param(url: &Url, key: &str) -> String {
    url.query_pairs()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.into_owned())
        .unwrap_or_default()
}

fn server_error(screen_title: &str, context: &str, e: &Error) -> Result<Response> {
    console_error!("{context}: {e}");
    Response::from_html(ui::message_page(
        screen_title,
        &[format!("something went wrong: {context}"), e.to_string()],
    ))
    .map(|r| r.with_status(500))
}

fn not_found() -> Result<Response> {
    Response::from_html(ui::message_page("not found", &["there is nothing here".to_string()]))
        .map(|r| r.with_status(404))
}

async fn cards(db: &D1Database, rows: &[db::CardRow]) -> Result<Vec<ui::Card>> {
    let ids: Vec<i64> = rows.iter().map(|r| r.id).collect();
    let members = db::members(db, &ids).await?;
    Ok(rows
        .iter()
        .filter_map(|r| {
            let lead = members.iter().find(|m| m.cluster_id == r.id)?;
            let flags = ui::flags(r.state_media, r.state_aligned, r.paywalled, r.primary_source, r.opinion_default);
            Some(ui::Card {
                id: r.id,
                title: lead.title.clone(),
                lead: lead.lead.clone(),
                sources: lead.source_name.clone(),
                latest_at: r.latest_at,
                category: None,
                labels: news_core::labels::source_labels(flags),
                is_read: r.is_read != 0,
                saved: r.saved != 0,
                removed: r.removed != 0,
                updated: false,
                why: None,
            })
        })
        .collect())
}

async fn latest(req: Request, env: &Env) -> Result<Response> {
    let before = parse_cursor(&param(&req.url()?, "before"));
    let db = db::db(env)?;
    let limit: i64 = db::setting(&db, "page_size").await?;
    let rows = db::latest_unread(&db, before, limit).await?;
    let older = cursor_after(&rows, limit);
    let items = cards(&db, &rows).await?;
    Response::from_html(ui::latest_page(&items, ingest::now(), older.as_deref(), before.is_none()))
}

async fn archive(req: Request, env: &Env) -> Result<Response> {
    let url = req.url()?;
    let (q, from, to) = (param(&url, "q"), param(&url, "from"), param(&url, "to"));
    let status = match param(&url, "status").as_str() {
        "read" => "read",
        "saved" => "saved",
        "rejected" => "rejected",
        _ => "all",
    };
    let fts = fts_query(&q);
    let db = db::db(env)?;
    let limit: i64 = db::setting(&db, "page_size").await?;
    let rows = db::archive(
        &db,
        &db::ArchiveQuery {
            fts: fts.as_deref(),
            status,
            category: None,
            from: day_start(&from),
            to: day_end(&to),
            before: parse_cursor(&param(&url, "before")),
            limit,
        },
    )
    .await?;
    let older = cursor_after(&rows, limit);
    let items = cards(&db, &rows).await?;
    let form = ui::ArchiveForm { q: &q, status, category: "", from: &from, to: &to };
    Response::from_html(ui::archive_page(&form, &[], &items, ingest::now(), older.as_deref()))
}

async fn story(_req: Request, id: &str, env: &Env) -> Result<Response> {
    let Ok(id) = id.parse::<i64>() else {
        return not_found();
    };
    let db = db::db(env)?;
    let articles = db::cluster_articles(&db, id).await?;
    let Some((lead, rest)) = articles.split_first() else {
        return not_found();
    };
    let others: Vec<&db::Story> = rest.iter().collect();
    let now = ingest::now();
    let due: Vec<RecheckJob> = articles
        .iter()
        .filter(|s| recheck_on_open(s.checked_at, s.removed_at.is_some(), now))
        .map(|s| RecheckJob { recheck: s.id })
        .collect();
    if !due.is_empty() {
        if let Err(e) = env.queue("ENRICH")?.send_batch(due).await {
            console_error!("story: cluster_id={id} recheck enqueue failed: {e}");
        }
    }
    let page = ui::story_page(id, lead, &others, now);
    Response::from_html(page)
}

async fn story_action(mut req: Request, env: &Env, id: &str, action: &str) -> Result<Response> {
    let Ok(id) = id.parse::<i64>() else {
        return not_found();
    };
    let db = db::db(env)?;
    if !db::cluster_exists(&db, id).await? {
        return not_found();
    }
    let cluster_id = id;
    let now = ingest::now();
    let form = req.form_data().await?;
    match action {
        "read" => db::set_read(&db, cluster_id, true, now).await?,
        "unread" => db::set_read(&db, cluster_id, false, now).await?,
        "save" => db::set_saved(&db, cluster_id, true, now).await?,
        "unsave" => db::set_saved(&db, cluster_id, false, now).await?,
        _ => return not_found(),
    }
    let next = form.get_field("next").unwrap_or_else(|| "/".to_string());
    let target = req.url()?.join(local_path(&next))?;
    Response::redirect_with_status(target, 303)
}

async fn settings(env: &Env) -> Result<Response> {
    let db = db::db(env)?;
    let rows = db::all_settings(&db).await?;
    let sources = db::source_health(&db, ingest::now()).await?;
    Response::from_html(ui::settings_page(&rows, &sources, "", ingest::now()))
}

async fn retention(env: &Env) -> Result<()> {
    let db = db::db(env)?;
    let days: i64 = db::setting(&db, "retention_days").await?;
    let log_days: i64 = db::setting(&db, "fetch_log_days").await?;
    let c = cutoffs(ingest::now(), days, log_days);
    db::apply_retention(&db, c.stories_before, c.fetch_log_before).await
}

fn or_500(r: Result<Response>, title: &str, context: &str) -> Result<Response> {
    r.or_else(|e| server_error(title, context, &e))
}

#[event(fetch)]
async fn fetch(req: Request, env: Env, _ctx: Context) -> Result<Response> {
    Router::new()
        .get_async("/", |req, ctx| async move { or_500(latest(req, &ctx.env).await, "latest", "loading articles") })
        .get_async("/latest", |req, ctx| async move {
            or_500(latest(req, &ctx.env).await, "latest", "loading articles")
        })
        .get_async("/archive", |req, ctx| async move {
            or_500(archive(req, &ctx.env).await, "archive", "searching")
        })
        .get_async("/story/:id", |req, ctx| async move {
            let id = ctx.param("id").cloned().unwrap_or_default();
            or_500(story(req, &id, &ctx.env).await, "story", "loading story")
        })
        .post_async("/story/:id/:action", |req, ctx| async move {
            let id = ctx.param("id").cloned().unwrap_or_default();
            let action = ctx.param("action").cloned().unwrap_or_default();
            or_500(story_action(req, &ctx.env, &id, &action).await, "story", "saving")
        })
        .get_async("/img/:id/:n", |_, ctx| async move {
            let id = ctx.param("id").and_then(|v| v.parse::<i64>().ok());
            let n = ctx.param("n").and_then(|v| v.parse::<usize>().ok());
            match (id, n) {
                (Some(id), Some(n)) => img::serve(&ctx.env, id, n)
                    .await
                    .or_else(|e| {
                        console_error!("img: article_id={id}: {e}");
                        Response::error("image unavailable", 502)
                    }),
                _ => Response::error("not found", 404),
            }
        })
        .get_async("/settings", |_, ctx| async move {
            or_500(settings(&ctx.env).await, "settings", "loading settings")
        })
        .or_else_any_method("/*path", |_, _| not_found())
        .run(req, env)
        .await
}

#[event(scheduled)]
async fn scheduled(event: ScheduledEvent, env: Env, _ctx: ScheduleContext) {
    if event.cron() == DAILY_CRON {
        match retention(&env).await {
            Ok(()) => console_log!("cron: retention done"),
            Err(e) => console_error!("cron: retention failed: {e}"),
        }
        match enrich::enqueue_rechecks(&env).await {
            Ok(n) => console_log!("cron: enqueued {n} rechecks"),
            Err(e) => console_error!("cron: recheck enqueue failed: {e}"),
        }
        return;
    }
    match ingest::enqueue_due(&env).await {
        Ok(n) => console_log!("cron: enqueued {n} sources"),
        Err(e) => console_error!("cron: enqueue failed: {e}"),
    }
    match enrich::enqueue_backlog(&env).await {
        Ok(n) => console_log!("cron: enqueued {n} backlog pages"),
        Err(e) => console_error!("cron: backlog enqueue failed: {e}"),
    }
    if let Err(e) = clustering::run(&env).await {
        console_error!("cron: clustering failed: {e}");
    }
}

async fn run_job(env: &Env, job: &Job) -> Result<Outcome> {
    match job {
        Job::Ingest(j) => ingest::process(env, j).await.map(|_| Outcome::Done),
        Job::Enrich(j) => enrich::enrich(env, j).await,
        Job::Recheck(j) => enrich::recheck(env, j).await,
    }
}

#[event(queue)]
async fn queue(batch: MessageBatch<Job>, env: Env, _ctx: Context) -> Result<()> {
    for message in batch.messages()? {
        match run_job(&env, message.body()).await {
            Ok(Outcome::Done) => message.ack(),
            Ok(Outcome::RetryIn(secs)) => {
                let opts = QueueRetryOptionsBuilder::new().with_delay_seconds(secs).build();
                message.retry_with_options(&opts);
            }
            Err(e) => {
                console_error!("queue {}: job failed, will retry: {e}", batch.queue());
                message.retry();
            }
        }
    }
    Ok(())
}
