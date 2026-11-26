use serde::Serialize;
use serde_json::Value;
use worker::{console_error, D1Database, Env, Error, Fetch, Headers, Method, Request, RequestInit, Result};

use crate::db;

#[derive(Serialize)]
struct Part<'a> {
    text: &'a str,
}

#[derive(Serialize)]
struct Content<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    role: Option<&'a str>,
    parts: [Part<'a>; 1],
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct GenerationConfig {
    response_mime_type: &'static str,
    temperature: f32,
    max_output_tokens: u32,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Body<'a> {
    system_instruction: Content<'a>,
    contents: [Content<'a>; 1],
    generation_config: GenerationConfig,
}

pub enum Failure {
    Limited(String),
    Unusable(String),
    Other(String),
}

pub struct Reply {
    pub text: String,
}

fn secret(env: &Env, name: &str) -> Result<String> {
    Ok(env.secret(name)?.to_string())
}

pub struct Call<'a> {
    pub stage: &'a str,
    pub gateway: &'a str,
    pub model: &'a str,
    pub system: &'a str,
    pub user: &'a str,
}

pub async fn generate(env: &Env, db: &D1Database, call: &Call<'_>) -> Result<std::result::Result<Reply, Failure>> {
    let Call { stage, gateway, model, system, user } = *call;
    let account = secret(env, "CF_ACCOUNT_ID")?;
    let url = format!(
        "https://gateway.ai.cloudflare.com/v1/{account}/{gateway}/google-ai-studio/v1beta/models/{model}:generateContent"
    );
    let body = Body {
        system_instruction: Content { role: None, parts: [Part { text: system }] },
        contents: [Content { role: Some("user"), parts: [Part { text: user }] }],
        generation_config: GenerationConfig { response_mime_type: "application/json", temperature: 0.2, max_output_tokens: 16_384 },
    };
    let headers = Headers::new();
    headers.set("Content-Type", "application/json")?;
    headers.set("x-goog-api-key", &secret(env, "GEMINI_API_KEY")?)?;
    headers.set("cf-aig-authorization", &format!("Bearer {}", secret(env, "CF_AIG_TOKEN")?))?;
    let json = serde_json::to_string(&body).map_err(|e| Error::RustError(e.to_string()))?;
    let mut init = RequestInit::new();
    init.with_method(Method::Post).with_headers(headers).with_body(Some(json.into()));
    let mut resp = Fetch::Request(Request::new_with_init(&url, &init)?).send().await?;
    let status = resp.status_code();
    let text = resp.text().await?;
    if status == 429 {
        return Ok(Err(Failure::Limited(text.chars().take(300).collect())));
    }
    if !(200..300).contains(&status) {
        return Ok(Err(Failure::Other(format!("http {status}: {}", text.chars().take(300).collect::<String>()))));
    }
    let v: Value = serde_json::from_str(&text).map_err(|e| Error::RustError(format!("gemini reply: {e}")))?;
    let count = |k: &str| v.pointer(&format!("/usageMetadata/{k}")).and_then(Value::as_u64).unwrap_or(0);
    let (input_tokens, output_tokens) = (count("promptTokenCount"), count("candidatesTokenCount") + count("thoughtsTokenCount"));
    if let Err(e) = db::add_usage(db, stage, model, input_tokens, output_tokens, crate::ingest::now()).await {
        console_error!("usage: {stage} record failed: {e}");
    }
    let reply: String = v
        .pointer("/candidates/0/content/parts")
        .and_then(Value::as_array)
        .map(|parts| parts.iter().filter_map(|p| p.get("text").and_then(Value::as_str)).collect())
        .unwrap_or_default();
    let finish = v.pointer("/candidates/0/finishReason").and_then(Value::as_str).unwrap_or("none");
    if reply.is_empty() {
        return Ok(Err(Failure::Unusable(format!("empty reply ({finish})"))));
    }
    if finish == "MAX_TOKENS" {
        return Ok(Err(Failure::Unusable("reply truncated at the output token limit".into())));
    }
    Ok(Ok(Reply { text: reply }))
}
