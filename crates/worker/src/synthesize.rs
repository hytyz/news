use news_core::extract::has_full_text;
use news_core::labels::source_labels;
use news_core::synth::{
    new_segment_ids, output_language, parse, plan, retry_prompt, select_sources, source_hash, system_prompt, usable_text,
    user_prompt, validate, Candidate, Plan, PlanInput, SourceDoc, Synthesis, Violation,
};
use serde::{Deserialize, Serialize};
use worker::{console_error, console_log, D1Database, Env, Result};

use crate::db;
use crate::gemini::{self, Failure};
use crate::ui::flags;

#[derive(Serialize, Deserialize)]
pub struct Stored {
    pub sources: Vec<(String, i64)>,
    pub synthesis: Synthesis,
}

pub fn stored(row: &db::SynthRow) -> Option<Stored> {
    row.body_json.as_deref().and_then(|j| serde_json::from_str(j).ok())
}

struct Settings {
    model: String,
    gateway: String,
    max_sources: usize,
    tokens_each: usize,
    max_words: usize,
    per_run: usize,
    paywall_wait_hours: f64,
}

async fn settings(db: &D1Database) -> Result<Settings> {
    Ok(Settings {
        model: db::setting(db, "synth_model").await?,
        gateway: db::setting(db, "gateway_id").await?,
        max_sources: db::setting(db, "synth_sources").await?,
        tokens_each: db::setting(db, "synth_tokens_per_source").await?,
        max_words: db::setting(db, "synth_max_segment_words").await?,
        per_run: db::setting(db, "synth_per_run").await?,
        paywall_wait_hours: db::setting(db, "paywall_wait_hours").await?,
    })
}

fn candidates(members: &[db::SynthMember]) -> Vec<Candidate> {
    members
        .iter()
        .map(|m| {
            let text = m.content_text.clone().unwrap_or_default();
            let labels = source_labels(flags(m.state_media, m.state_aligned, m.paywalled, m.primary_source, m.opinion_default))
                .into_iter()
                .map(|l| l.text().to_string())
                .collect();
            Candidate {
                article_id: m.id,
                outlet: m.outlet.clone(),
                labels,
                language: m.language.clone(),
                primary: m.primary_source != 0,
                full_text: has_full_text(&m.content_origin, m.fetch_note.as_deref()),
                usable: usable_text(m.paywalled != 0, &m.content_origin, !text.trim().is_empty()),
                text,
            }
        })
        .collect()
}

enum Attempt {
    Valid(Synthesis),
    Invalid(String, Vec<String>),
}

fn check(reply: &str, sources: &[SourceDoc], max_words: usize) -> Attempt {
    match parse(reply) {
        Err(e) => Attempt::Invalid(e.clone(), vec![e]),
        Ok(s) => {
            let violations: Vec<Violation> = validate(&s, sources, max_words);
            if violations.is_empty() {
                Attempt::Valid(s)
            } else {
                let list: Vec<String> = violations.iter().map(ToString::to_string).collect();
                Attempt::Invalid(list.join("; "), list)
            }
        }
    }
}

enum Outcome {
    Stored,
    Skipped,
    Stop,
}

async fn call(env: &Env, db: &D1Database, s: &Settings, system: &str, user: &str) -> Result<std::result::Result<String, Failure>> {
    let call = gemini::Call { stage: "synthesis", gateway: &s.gateway, model: &s.model, system, user };
    Ok(gemini::generate(env, db, &call).await?.map(|r| r.text))
}

async fn synthesize(env: &Env, db: &D1Database, s: &Settings, target: &db::SynthTarget, now: i64) -> Result<Outcome> {
    let members = db::synth_members(db, target.cluster_id).await?;
    let cands = candidates(&members);
    let latest = db::latest_synthesis(db, target.cluster_id).await?;
    let previous_ok = db::latest_ok_synthesis(db, target.cluster_id).await?.and_then(|r| stored(&r));
    let keep: Vec<(String, i64)> = previous_ok.as_ref().map(|p| p.sources.clone()).unwrap_or_default();
    let sources = select_sources(&cands, &keep, s.max_sources, s.tokens_each);
    let hash = source_hash(&sources);
    let decision = plan(&PlanInput {
        on_page: true,
        usable_sources: sources.len(),
        total_sources: members.len(),
        age_hours: (now - target.first_seen) as f64 / 3600.0,
        paywall_wait_hours: s.paywall_wait_hours,
        current_hash: &hash,
        latest_hash: latest.as_ref().map(|l| l.source_hash.as_str()),
    });
    if decision != Plan::Synthesize {
        return Ok(Outcome::Skipped);
    }

    let system = system_prompt(s.max_words);
    let previous = previous_ok.as_ref().map(|p| &p.synthesis);
    let user = user_prompt(&sources, output_language(&sources), previous);
    let mut attempt_user = user.clone();
    let mut last_error = String::new();
    for round in 0..2 {
        let reply = match call(env, db, s, &system, &attempt_user).await? {
            Ok(text) => text,
            Err(Failure::Limited(msg)) => {
                console_error!("synth: cluster_id={} rate or spend limited, stopping this run: {msg}", target.cluster_id);
                return Ok(Outcome::Stop);
            }
            Err(Failure::Other(msg)) => {
                console_error!("synth: cluster_id={} call failed, will retry next run: {msg}", target.cluster_id);
                return Ok(Outcome::Skipped);
            }
            Err(Failure::Unusable(msg)) => {
                console_log!("synth: cluster_id={} attempt {} unusable: {msg}", target.cluster_id, round + 1);
                last_error = msg;
                continue;
            }
        };
        match check(&reply, &sources, s.max_words) {
            Attempt::Valid(synthesis) => {
                let fresh: Vec<String> = sources
                    .iter()
                    .filter(|d| !keep.iter().any(|(_, a)| *a == d.article_id))
                    .map(|d| d.id.clone())
                    .collect();
                let new_ids = new_segment_ids(previous, &synthesis, &fresh);
                let body = Stored { sources: sources.iter().map(|d| (d.id.clone(), d.article_id)).collect(), synthesis };
                let body_json = serde_json::to_string(&body).unwrap_or_default();
                let new_json = serde_json::to_string(&new_ids).unwrap_or_else(|_| "[]".into());
                db::save_synthesis(
                    db,
                    &db::NewSynthesis {
                        cluster_id: target.cluster_id,
                        model: &s.model,
                        source_hash: &hash,
                        status: "ok",
                        body_json: Some(&body_json),
                        error: None,
                        new_segment_ids: Some(&new_json),
                        now,
                    },
                )
                .await?;
                console_log!("synth: cluster_id={} ok on attempt {} ({} sources)", target.cluster_id, round + 1, sources.len());
                return Ok(Outcome::Stored);
            }
            Attempt::Invalid(summary, list) => {
                console_log!("synth: cluster_id={} attempt {} rejected: {summary}", target.cluster_id, round + 1);
                last_error = summary;
                attempt_user = retry_prompt(&user, &list);
            }
        }
    }
    db::save_synthesis(
        db,
        &db::NewSynthesis {
            cluster_id: target.cluster_id,
            model: &s.model,
            source_hash: &hash,
            status: "fallback",
            body_json: None,
            error: Some(&last_error),
            new_segment_ids: None,
            now,
        },
    )
    .await?;
    Ok(Outcome::Stored)
}

pub async fn run(env: &Env) -> Result<()> {
    let db = db::db(env)?;
    if crate::budget::strong_paused(&db).await? {
        console_log!("synth: paused, the monthly strong-model budget is used up");
        return Ok(());
    }
    let s = settings(&db).await?;
    let now = crate::ingest::now();
    let mut done = 0;
    for target in db::synth_targets(&db).await? {
        if done >= s.per_run {
            break;
        }
        match synthesize(env, &db, &s, &target, now).await {
            Ok(Outcome::Stored) => done += 1,
            Ok(Outcome::Skipped) => {}
            Ok(Outcome::Stop) => break,
            Err(e) => console_error!("synth: cluster_id={} failed: {e}", target.cluster_id),
        }
    }
    console_log!("synth: {done} stories synthesized");
    Ok(())
}
