mod db;
mod ingest;
mod net;
mod ui;

use ingest::IngestJob;
use worker::*;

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

async fn settings(env: &Env) -> Result<Response> {
    let db = db::db(env)?;
    let rows = db::all_settings(&db).await?;
    let sources = db::source_health(&db, ingest::now()).await?;
    Response::from_html(ui::settings_page(&rows, &sources, "", ingest::now()))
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
        .get_async("/settings", |_, ctx| async move {
            or_500(settings(&ctx.env).await, "settings", "loading settings")
        })
        .or_else_any_method("/*path", |_, _| not_found())
        .run(req, env)
        .await
}

#[event(scheduled)]
async fn scheduled(_event: ScheduledEvent, env: Env, _ctx: ScheduleContext) {
    match ingest::enqueue_due(&env).await {
        Ok(n) => console_log!("cron: enqueued {n} sources"),
        Err(e) => console_error!("cron: enqueue failed: {e}"),
    }
}

#[event(queue)]
async fn queue(batch: MessageBatch<IngestJob>, env: Env, _ctx: Context) -> Result<()> {
    for message in batch.messages()? {
        match ingest::process(&env, message.body()).await {
            Ok(_) => message.ack(),
            Err(e) => {
                console_error!("queue {}: job failed, will retry: {e}", batch.queue());
                message.retry();
            }
        }
    }
    Ok(())
}
