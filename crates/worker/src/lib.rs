mod ai;
mod alerts;
mod analysis;
mod budget;
mod clustering;
mod db;
mod enrich;
mod gemini;
mod img;
mod ingest;
mod learn;
mod ranking;
mod synthesize;
mod translate;
mod net;
mod pages;
mod ui;
mod views;

use enrich::{EnrichJob, Outcome, RecheckJob};
use ingest::IngestJob;
use news_core::html::{local_path, same_site_post};
use news_core::removed::recheck_on_open;
use news_core::retention::cutoffs;
use news_core::search::{day_end, day_start, fts_query};
use news_core::translate::{show_translation, toggle};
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

async fn latest(req: Request, env: &Env) -> Result<Response> {
    let before = parse_cursor(&param(&req.url()?, "before"));
    let db = db::db(env)?;
    let limit: i64 = db::setting(&db, "page_size").await?;
    let rows = db::latest_unread(&db, before, limit).await?;
    let older = cursor_after(&rows, limit);
    let items = pages::cards(&db, &rows, &[]).await?;
    Response::from_html(ui::latest_page(&items, ingest::now(), older.as_deref(), before.is_none()))
}

async fn archive(req: Request, env: &Env) -> Result<Response> {
    let url = req.url()?;
    let (q, from, to) = (param(&url, "q"), param(&url, "from"), param(&url, "to"));
    let category = param(&url, "category");
    let status = match param(&url, "status").as_str() {
        "read" => "read",
        "saved" => "saved",
        "rejected" => "rejected",
        _ => "all",
    };
    let fts = fts_query(&q);
    let db = db::db(env)?;
    let names = pages::category_names(&db).await?;
    let category = names.iter().find(|(s, _)| *s == category).map(|(s, _)| s.clone()).unwrap_or_default();
    let limit: i64 = db::setting(&db, "page_size").await?;
    let rows = db::archive(
        &db,
        &db::ArchiveQuery {
            fts: fts.as_deref(),
            status,
            category: (!category.is_empty()).then_some(category.as_str()),
            from: day_start(&from),
            to: day_end(&to),
            before: parse_cursor(&param(&url, "before")),
            limit,
        },
    )
    .await?;
    let older = cursor_after(&rows, limit);
    let items = pages::cards(&db, &rows, &[]).await?;
    let form = ui::ArchiveForm { q: &q, status, category: &category, from: &from, to: &to };
    Response::from_html(ui::archive_page(&form, &names, &items, ingest::now(), older.as_deref()))
}

async fn story(req: Request, id: &str, env: &Env) -> Result<Response> {
    let Ok(id) = id.parse::<i64>() else {
        return not_found();
    };
    let view = param(&req.url()?, "view");
    let db = db::db(env)?;
    let articles = db::cluster_articles(&db, id).await?;
    let Some((lead, others)) = views::split_lead(&articles) else {
        return not_found();
    };
    let latest = db::latest_synthesis(&db, id).await?;
    let ok = db::latest_ok_synthesis(&db, id).await?;
    let seen = db::last_seen_version(&db, id).await?;
    let stored = ok.as_ref().and_then(synthesize::stored);
    let highlight: Vec<String> = match &ok {
        Some(row) if news_core::synth::is_updated(seen, Some(row.version)) => {
            row.new_segment_ids.as_deref().and_then(|j| serde_json::from_str(j).ok()).unwrap_or_default()
        }
        _ => Vec::new(),
    };
    let main_language = stored.as_ref().map_or(lead.language.as_deref(), |st| st.synthesis.language.as_deref());
    let wants_translation = show_translation(main_language, Some(view.as_str()).filter(|v| !v.is_empty()));
    let mut lang_notice = None;
    let mut translated_synthesis = None;
    let mut translated_lead = None;
    if wants_translation {
        match (&stored, &ok) {
            (Some(st), Some(row)) => match translate::synthesis(env, &db, id, row, &st.synthesis).await? {
                Ok(t) => translated_synthesis = Some(t),
                Err(_) => lang_notice = Some("the translation could not be made right now, so this is the original"),
            },
            _ => {
                let body = lead.content_text.as_deref().unwrap_or("");
                match translate::article(env, &db, lead.id, &lead.title, body).await? {
                    Ok(t) => translated_lead = Some(t),
                    Err(_) => lang_notice = Some("the translation could not be made right now, so this is the original"),
                }
            }
        }
    }
    let shown_translated = translated_synthesis.is_some() || translated_lead.is_some();
    let lang = ui::LangView {
        toggle: toggle(main_language, shown_translated),
        lead: translated_lead.as_ref(),
        notice: lang_notice,
    };
    let shown = translated_synthesis.as_ref().or(stored.as_ref().map(|st| &st.synthesis));
    let combined = match (&stored, shown, latest.as_ref().map(|l| l.status.as_str())) {
        (Some(st), Some(synthesis), _) => ui::Combined::Text {
            headline: &synthesis.headline,
            segments: &synthesis.segments,
            sources: &st.sources,
            highlight: &highlight,
        },
        (None, _, Some("fallback")) => ui::Combined::Fallback,
        _ => ui::Combined::None,
    };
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
    let active = learn::active(&db, id).await?;
    let page = ui::story_page(id, lead, &others, &combined, &lang, &active, now);
    if let Some(row) = &ok {
        if let Err(e) = db::mark_seen(&db, id, row.version, now).await {
            console_error!("story: cluster_id={id} mark seen failed: {e}");
        }
    }
    Response::from_html(page)
}

async fn source(req: Request, id: &str, env: &Env) -> Result<Response> {
    let Ok(id) = id.parse::<i64>() else {
        return not_found();
    };
    let view = param(&req.url()?, "view");
    let db = db::db(env)?;
    let Some(cluster_id) = db::article_cluster(&db, id).await? else {
        return not_found();
    };
    let articles = db::cluster_articles(&db, cluster_id).await?;
    let Some(article) = articles.iter().find(|a| a.id == id) else {
        return not_found();
    };
    let language = article.language.as_deref();
    let mut notice = None;
    let mut translated = None;
    if show_translation(language, Some(view.as_str()).filter(|v| !v.is_empty())) {
        let body = article.content_text.as_deref().unwrap_or("");
        match translate::article(env, &db, id, &article.title, body).await? {
            Ok(t) => translated = Some(t),
            Err(_) => notice = Some("the translation could not be made right now, so this is the original"),
        }
    }
    let lang = ui::LangView { toggle: toggle(language, translated.is_some()), lead: None, notice };
    Response::from_html(ui::source_page(cluster_id, article, translated.as_ref(), &lang, ingest::now()))
}

async fn find_analysis(id: &str, env: &Env) -> Result<Response> {
    let Ok(id) = id.parse::<i64>() else {
        return not_found();
    };
    let db = db::db(env)?;
    let rows = db::cards_by_id(&db, &[id]).await?;
    let Some(card) = pages::cards(&db, &rows, &[]).await?.into_iter().next() else {
        return not_found();
    };
    let view = analysis::find(env, id, &card.title).await?;
    Response::from_html(ui::analysis_page(id, &card.title, &view, ingest::now()))
}

fn feedback_tap(form: &FormData, cluster_id: i64) -> Option<learn::Tap> {
    let reason = news_core::feedback::Reason::parse(&form.get_field("reason")?)?;
    let kind = match form.get_field("kind").as_deref() {
        Some("onboarding") => news_core::feedback::Kind::Onboarding,
        _ => news_core::feedback::Kind::Explicit,
    };
    if reason.is_implicit() {
        return None;
    }
    let article_id = form.get_field("article").and_then(|v| v.parse::<i64>().ok());
    Some(learn::Tap { kind, cluster_id, article_id, reason, value: 1.0 })
}

async fn dismiss(db: &D1Database, form: &FormData, cluster_id: i64, now: i64) -> Result<()> {
    let wanted: Vec<news_core::feedback::Reason> = form
        .get_all("reason")
        .unwrap_or_default()
        .into_iter()
        .filter_map(|e| match e {
            FormEntry::Field(v) => news_core::feedback::Reason::parse(&v),
            FormEntry::File(_) => None,
        })
        .filter(|r| r.dismisses())
        .collect();
    let active = learn::active(db, cluster_id).await?;
    for reason in wanted.into_iter().filter(|r| !active.contains(&(*r, None))) {
        let tap = learn::Tap { kind: news_core::feedback::Kind::Explicit, cluster_id, article_id: None, reason, value: 1.0 };
        learn::record(db, &tap, now).await?;
    }
    db::set_dismissed(db, cluster_id, true).await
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
    let before: Vec<i64> = db::current_slots(&db).await?.into_iter().map(|s| s.cluster_id).collect();
    let form = req.form_data().await.unwrap_or_else(|_| FormData::new());
    let mut pressed = None;
    match action {
        "read" => db::set_read(&db, cluster_id, true, now).await?,
        "unread" => db::set_read(&db, cluster_id, false, now).await?,
        "save" => db::set_saved(&db, cluster_id, true, now).await?,
        "unsave" => db::set_saved(&db, cluster_id, false, now).await?,
        "feedback" => match feedback_tap(&form, cluster_id) {
            Some(tap) => pressed = Some(learn::record(&db, &tap, now).await?),
            None => return Response::error("unknown reason", 400),
        },
        "dismiss" => dismiss(&db, &form, cluster_id, now).await?,
        "add" => {
            let link = form.get_field("url").unwrap_or_default();
            let title = form.get_field("title").unwrap_or_default();
            let summary = form.get_field("summary");
            let published = form.get_field("published").and_then(|v| v.parse::<i64>().ok());
            let target = match analysis::add(env, cluster_id, &link, &title, summary.as_deref(), published).await? {
                analysis::Added::Attached | analysis::Added::Invalid => format!("/story/{cluster_id}/analysis"),
                analysis::Added::AlreadyKnown(other) => format!("/story/{other}"),
            };
            return Response::redirect_with_status(req.url()?.join(&target)?, 303);
        }
        "dwell" => {
            let ms = form.get_field("ms").and_then(|v| v.parse::<i64>().ok()).unwrap_or(0);
            let flag = |k: &str| form.get_field(k).as_deref() == Some("1");
            let d = learn::Dwell { ms: ms.clamp(0, 6 * 3_600_000), page_closed: flag("closed"), followed_link: flag("followed") };
            learn::dwell(&db, cluster_id, &d, now).await?;
            return Response::empty().map(|r| r.with_status(204));
        }
        _ => return not_found(),
    }
    let replace = req.headers().get("X-Card")?.as_deref() == Some("replace");
    if req.headers().get("X-Requested-With")?.as_deref() == Some("fetch") {
        if replace {
            let html = pages::replacements(&db, &before).await?;
            return Response::from_html(html);
        }
        if let Some(on) = pressed {
            if before.contains(&cluster_id) {
                ranking::reallocate(&db, now).await?;
            }
            return Response::ok(if on { "on" } else { "off" });
        }
        return Response::empty().map(|r| r.with_status(204));
    }
    if before.contains(&cluster_id) {
        ranking::reallocate(&db, now).await?;
    }
    let next = form.get_field("next").unwrap_or_else(|| "/".to_string());
    let target = req.url()?.join(local_path(&next))?;
    Response::redirect_with_status(target, 303)
}

async fn settings(env: &Env) -> Result<Response> {
    let db = db::db(env)?;
    let rows = db::all_settings(&db).await?;
    let sources = db::source_health(&db, ingest::now()).await?;
    let ranking = format!(
        "{}{}{}{}",
        pages::ranking_section(&db).await?,
        ui::cost_section(&budget::report(&db).await?),
        ui::usage_section(&db::recent_usage(&db, 7).await?),
        pages::alerts_section(env, &db).await?
    );
    Response::from_html(ui::settings_page(&rows, &sources, &ranking, ingest::now()))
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

fn cross_site(req: &Request) -> Result<bool> {
    if matches!(req.method(), Method::Get | Method::Head) {
        return Ok(false);
    }
    let origin = req.headers().get("Origin")?;
    let site = req.headers().get("Sec-Fetch-Site")?;
    let own = req.url()?.origin().ascii_serialization();
    Ok(!same_site_post(origin.as_deref(), site.as_deref(), &own))
}

#[event(fetch)]
async fn fetch(req: Request, env: Env, _ctx: Context) -> Result<Response> {
    if cross_site(&req)? {
        console_error!("refused cross-site {} {}", req.method(), req.path());
        return Response::error("cross-site request refused", 403);
    }
    Router::new()
        .get_async("/", |_, ctx| async move { or_500(pages::ten(&ctx.env).await, "the ten", "loading the ten") })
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
        .get_async("/story/:id/analysis", |_, ctx| async move {
            let id = ctx.param("id").cloned().unwrap_or_default();
            or_500(find_analysis(&id, &ctx.env).await, "find analysis", "searching for analysis")
        })
        .get_async("/source/:id", |req, ctx| async move {
            let id = ctx.param("id").cloned().unwrap_or_default();
            or_500(source(req, &id, &ctx.env).await, "source", "loading the article")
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
        .get_async("/settings/labels", |_, ctx| async move {
            or_500(pages::labels(&ctx.env).await, "labelling", "loading the sample")
        })
        .get_async("/settings/labels/eval", |req, ctx| async move {
            or_500(pages::eval(req, &ctx.env).await, "evaluate", "running the evaluation")
        })
        .post_async("/settings/labels/:id", |req, ctx| async move {
            match ctx.param("id").and_then(|v| v.parse::<i64>().ok()) {
                Some(id) => or_500(pages::save_label(req, &ctx.env, id).await, "labelling", "saving the label"),
                None => not_found(),
            }
        })
        .get_async("/settings/learning", |req, ctx| async move {
            or_500(pages::learning(req, &ctx.env).await, "learning", "loading what was learned")
        })
        .post_async("/settings/learning/:action", |req, ctx| async move {
            let action = ctx.param("action").cloned().unwrap_or_default();
            or_500(pages::learning_action(req, &ctx.env, &action).await, "learning", "updating weights")
        })
        .post_async("/settings/writers/:id", |req, ctx| async move {
            match ctx.param("id").and_then(|v| v.parse::<i64>().ok()) {
                Some(id) => or_500(pages::set_writer(req, &ctx.env, id).await, "writers", "saving the writer"),
                None => not_found(),
            }
        })
        .post_async("/push/subscribe", |req, ctx| async move {
            or_500(pages::push_subscribe(req, &ctx.env).await, "alerts", "saving the subscription")
        })
        .post_async("/push/unsubscribe", |req, ctx| async move {
            or_500(pages::push_unsubscribe(req, &ctx.env).await, "alerts", "removing the subscription")
        })
        .get_async("/alerts/latest", |_, ctx| async move {
            or_500(pages::latest_alert(&ctx.env).await, "alerts", "loading the alert")
        })
        .post_async("/settings/alerts/test", |req, ctx| async move {
            or_500(pages::test_alert(req, &ctx.env).await, "alerts", "sending a test alert")
        })
        .get_async("/onboarding", |_, ctx| async move {
            or_500(pages::onboarding(&ctx.env).await, "calibrate", "picking stories")
        })
        .or_else_any_method("/*path", |_, _| not_found())
        .run(req, env)
        .await
}

async fn rebuild_profiles(env: &Env) -> Result<usize> {
    let db = db::db(env)?;
    let now = ingest::now();
    let built = learn::rebuild_profiles(&db, now).await?;
    ranking::ensure_profiles(env, &db, now).await?;
    Ok(built)
}

async fn check_alerts(env: &Env) -> Result<()> {
    let db = db::db(env)?;
    alerts::check(env, &db, ingest::now()).await.map(|_| ())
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
        match rebuild_profiles(&env).await {
            Ok(n) => console_log!("cron: rebuilt {n} learned profiles"),
            Err(e) => console_error!("cron: profile rebuild failed: {e}"),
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
    match enrich::backfill_languages(&env).await {
        Ok(0) => {}
        Ok(n) => console_log!("cron: detected language for {n} older articles"),
        Err(e) => console_error!("cron: language backfill failed: {e}"),
    }
    if let Err(e) = clustering::run(&env).await {
        console_error!("cron: clustering failed: {e}");
    }
    if let Err(e) = ranking::run(&env).await {
        console_error!("cron: ranking failed: {e}");
    }
    if let Err(e) = check_alerts(&env).await {
        console_error!("cron: alert check failed: {e}");
    }
    if let Err(e) = synthesize::run(&env).await {
        console_error!("cron: synthesis failed: {e}");
    }
    if let Err(e) = translate::slotted_titles(&env).await {
        console_error!("cron: title translation failed: {e}");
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
