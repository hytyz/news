use news_core::urgent::{alert_due, allocate, confirm_prompt, confirmed, AlertParams, Candidate, LaneParams, CONFIRM_SYSTEM};
use news_core::vapid;
use worker::{console_error, console_log, D1Database, Env, Fetch, Headers, Method, Request, RequestInit, Result};

use crate::db;
use crate::gemini::{self, Failure};

const DAY: i64 = 86_400;
const LEADS_FOR_CHECK: i64 = 5;

fn candidates(rows: Vec<db::LaneRow>) -> Vec<Candidate> {
    let mut out: Vec<Candidate> = Vec::new();
    for r in rows {
        match out.iter_mut().find(|c| c.cluster_id == r.cluster_id) {
            Some(c) => c.outlets.push(r.outlet),
            None => out.push(Candidate {
                cluster_id: r.cluster_id,
                importance: u8::try_from(r.importance.clamp(0, 10)).unwrap_or(0),
                followed: r.followed,
                available: r.available,
                outlets: vec![r.outlet],
            }),
        }
    }
    out
}

pub async fn run_lane(db: &D1Database, now: i64) -> Result<usize> {
    let p = LaneParams {
        min_importance: db::setting(db, "urgent_min_importance").await?,
        min_majors: db::setting(db, "urgent_min_major_outlets").await?,
        per_day: db::setting(db, "urgent_max_per_day").await?,
    };
    let rows = db::lane_rows(db, now - 2 * DAY, i64::from(p.min_importance)).await?;
    let entered = db::urgent_since(db, now - DAY).await?;
    let placed = allocate(&candidates(rows), &entered, &p);
    db::place_urgent(db, &placed, now - DAY, now).await?;
    Ok(placed.len())
}

async fn second_opinion(env: &Env, db: &D1Database, cluster_id: i64, headline: &str) -> Result<Option<(bool, String)>> {
    let model: String = db::setting(db, "alert_model").await?;
    let gateway: String = db::setting(db, "gateway_id").await?;
    let leads = db::cluster_leads(db, cluster_id, LEADS_FOR_CHECK).await?;
    let user = confirm_prompt(headline, &leads);
    let call = gemini::Call { stage: "alert", gateway: &gateway, model: &model, system: CONFIRM_SYSTEM, user: &user };
    match gemini::generate(env, db, &call).await? {
        Ok(reply) => Ok(Some((confirmed(&reply.text), reply.text))),
        Err(Failure::Unusable(msg)) => {
            console_error!("alerts: cluster_id={cluster_id} second opinion unusable, not alerting: {msg}");
            Ok(Some((false, msg)))
        }
        Err(Failure::Limited(msg)) | Err(Failure::Other(msg)) => {
            console_error!("alerts: cluster_id={cluster_id} second opinion failed: {msg}");
            Ok(None)
        }
    }
}

pub async fn check(env: &Env, db: &D1Database, now: i64) -> Result<Option<i64>> {
    let window_hours: i64 = db::setting(db, "alert_window_hours").await?;
    let p = AlertParams {
        importance: db::setting(db, "alert_min_importance").await?,
        min_majors: db::setting(db, "alert_min_major_outlets").await?,
        window_secs: window_hours * 3600,
        cooldown_secs: DAY,
    };
    let rows = db::lane_rows(db, now - DAY, i64::from(p.importance)).await?;
    let last = db::last_alert_sent(db).await?;
    for c in candidates(rows) {
        let checked = db::alert_checked(db, c.cluster_id).await?;
        if !alert_due(&c, checked, last, now, &p) {
            continue;
        }
        if crate::budget::strong_paused(db).await? {
            console_log!("alerts: cluster_id={} due but the strong-model budget is used up", c.cluster_id);
            return Ok(None);
        }
        let headline = db::cluster_headline(db, c.cluster_id).await?.unwrap_or_default();
        let Some((yes, reply)) = second_opinion(env, db, c.cluster_id, &headline).await? else {
            continue;
        };
        if !yes {
            db::record_alert(db, c.cluster_id, false, &reply, None, 0, now).await?;
            console_log!("alerts: cluster_id={} not confirmed", c.cluster_id);
            continue;
        }
        let delivered = send_all(env, db, now).await?;
        db::record_alert(db, c.cluster_id, true, &reply, Some(now), i64::try_from(delivered).unwrap_or(0), now).await?;
        console_log!("alerts: cluster_id={} sent to {delivered} devices", c.cluster_id);
        return Ok(Some(c.cluster_id));
    }
    Ok(None)
}

pub async fn send_all(env: &Env, db: &D1Database, now: i64) -> Result<usize> {
    let private = env.secret("VAPID_PRIVATE_KEY")?.to_string();
    let Ok(public) = vapid::public_key(&private) else {
        console_error!("alerts: VAPID_PRIVATE_KEY is not a valid P-256 key");
        return Ok(0);
    };
    let subject: String = db::setting(db, "vapid_subject").await?;
    let mut delivered = 0;
    for sub in db::subscriptions(db).await? {
        let Ok(aud) = vapid::audience(&sub.endpoint) else {
            db::delete_subscription(db, &sub.endpoint).await?;
            continue;
        };
        let Ok(token) = vapid::jwt(&aud, &subject, now + vapid::TTL_SECS, &private) else {
            continue;
        };
        let headers = Headers::new();
        headers.set("Authorization", &vapid::authorization(&token, &public))?;
        headers.set("TTL", &vapid::PUSH_TTL_SECS.to_string())?;
        headers.set("Urgency", "high")?;
        headers.set("Content-Length", "0")?;
        let mut init = RequestInit::new();
        init.with_method(Method::Post).with_headers(headers);
        match Fetch::Request(Request::new_with_init(&sub.endpoint, &init)?).send().await {
            Ok(resp) if vapid::gone(resp.status_code()) => db::delete_subscription(db, &sub.endpoint).await?,
            Ok(resp) if (200..300).contains(&resp.status_code()) => delivered += 1,
            Ok(resp) => console_error!("alerts: push answered http {}", resp.status_code()),
            Err(e) => console_error!("alerts: push failed: {e}"),
        }
    }
    Ok(delivered)
}

pub fn public_key(env: &Env) -> Option<String> {
    let private = env.secret("VAPID_PRIVATE_KEY").ok()?.to_string();
    vapid::public_key(&private).ok()
}
