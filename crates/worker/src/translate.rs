use news_core::synth::Synthesis;
use news_core::translate::{article_texts, parse, synthesis_texts, user_prompt, with_texts, SYSTEM};
use worker::{console_error, console_log, D1Database, Env, Result};

use crate::db::{self, Translation};
use crate::gemini::{self, Failure};

const ATTEMPTS: usize = 2;

pub async fn texts(env: &Env, db: &D1Database, input: &[String]) -> Result<std::result::Result<Vec<String>, String>> {
    if crate::budget::strong_paused(db).await? {
        return Ok(Err("translation is paused: the monthly model budget is used up".into()));
    }
    let model: String = db::setting(db, "translate_model").await?;
    let gateway: String = db::setting(db, "gateway_id").await?;
    let user = user_prompt(input);
    let mut last = String::new();
    for _ in 0..ATTEMPTS {
        let call = gemini::Call { stage: "translate", gateway: &gateway, model: &model, system: SYSTEM, user: &user };
        match gemini::generate(env, db, &call).await? {
            Ok(reply) => {
                match parse(&reply.text, input.len()) {
                    Ok(out) => return Ok(Ok(out)),
                    Err(e) => last = e,
                }
            }
            Err(Failure::Limited(msg)) => return Ok(Err(format!("translation limit reached: {msg}"))),
            Err(Failure::Unusable(msg)) | Err(Failure::Other(msg)) => last = msg,
        }
    }
    Ok(Err(last))
}

pub async fn article(env: &Env, db: &D1Database, article_id: i64, title: &str, body: &str) -> Result<std::result::Result<Translation, String>> {
    if let Some(cached) = db::translation(db, article_id, "article").await? {
        return Ok(Ok(cached));
    }
    let max_chars: usize = db::setting(db, "translate_max_chars").await?;
    let chunked = article_texts(title, body, max_chars);
    let translated = match texts(env, db, &chunked.texts).await? {
        Ok(t) => Translation { texts: t, truncated: chunked.truncated },
        Err(e) => {
            console_error!("translate: article_id={article_id}: {e}");
            return Ok(Err(e));
        }
    };
    let model: String = db::setting(db, "translate_model").await?;
    db::save_translation(db, article_id, "article", &translated, &model, crate::ingest::now()).await?;
    Ok(Ok(translated))
}

pub async fn synthesis(
    env: &Env,
    db: &D1Database,
    cluster_id: i64,
    row: &db::SynthRow,
    original: &Synthesis,
) -> Result<std::result::Result<Synthesis, String>> {
    if let Some(cached) = row.translation_json.as_deref().and_then(|j| serde_json::from_str::<Synthesis>(j).ok()) {
        return Ok(Ok(cached));
    }
    let input = synthesis_texts(original);
    let out = match texts(env, db, &input).await? {
        Ok(t) => t,
        Err(e) => {
            console_error!("translate: cluster_id={cluster_id} synthesis: {e}");
            return Ok(Err(e));
        }
    };
    let Some(translated) = with_texts(original, &out) else {
        return Ok(Err("translation did not match the summary".into()));
    };
    let json = serde_json::to_string(&translated).map_err(|e| worker::Error::RustError(e.to_string()))?;
    db::save_synthesis_translation(db, cluster_id, row.version, &json).await?;
    Ok(Ok(translated))
}

pub async fn slotted_titles(env: &Env) -> Result<usize> {
    let db = db::db(env)?;
    let limit: usize = db::setting(&db, "translate_titles_per_run").await?;
    let pending: Vec<db::TitleToTranslate> = db::slotted_lead_titles(&db)
        .await?
        .into_iter()
        .filter(|t| news_core::translate::display(t.language.as_deref()) == news_core::translate::Display::TranslatedFirst)
        .take(limit)
        .collect();
    if pending.is_empty() {
        return Ok(0);
    }
    let input: Vec<String> = pending
        .iter()
        .flat_map(|t| [t.title.clone(), news_core::extract::snippet(t.lead.as_deref().unwrap_or(""), 300)])
        .map(|s| if s.trim().is_empty() { "-".to_string() } else { s })
        .collect();
    let out = match texts(env, &db, &input).await? {
        Ok(t) => t,
        Err(e) => {
            console_error!("translate: titles: {e}");
            return Ok(0);
        }
    };
    let model: String = db::setting(&db, "translate_model").await?;
    let now = crate::ingest::now();
    for (t, pair) in pending.iter().zip(out.chunks(2)) {
        let texts: Vec<String> = pair.iter().filter(|s| s.as_str() != "-").cloned().collect();
        db::save_translation(&db, t.id, "title", &Translation { texts, truncated: false }, &model, now).await?;
    }
    console_log!("translate: {} titles", pending.len());
    Ok(pending.len())
}
