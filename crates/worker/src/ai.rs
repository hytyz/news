use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::Value;
use worker::js_sys::{Function, Promise, Reflect};
use worker::wasm_bindgen::{JsCast, JsValue};
use worker::wasm_bindgen_futures::JsFuture;
use worker::{console_error, D1Database, Env, Error, Result};

use crate::db;

pub struct Ai<'a> {
    pub env: &'a Env,
    pub db: &'a D1Database,
    pub gateway: Option<String>,
}

#[derive(Serialize)]
struct GatewayRef<'a> {
    id: &'a str,
}

#[derive(Serialize)]
struct Options<'a> {
    gateway: GatewayRef<'a>,
}

fn js_err(e: JsValue) -> Error {
    Error::from(e)
}

impl<'a> Ai<'a> {
    pub async fn new(env: &'a Env, db: &'a D1Database) -> Result<Ai<'a>> {
        let gateway: Option<String> = db::setting(db, "gateway_id").await.ok();
        Ok(Ai { env, db, gateway })
    }

    async fn run<T: Serialize, U: DeserializeOwned>(&self, model: &str, input: &T) -> Result<U> {
        let binding = self.env.ai("AI")?;
        let target: &JsValue = binding.as_ref();
        let run: Function = Reflect::get(target, &JsValue::from_str("run")).map_err(js_err)?.dyn_into().map_err(js_err)?;
        let serializer = serde_wasm_bindgen::Serializer::json_compatible();
        let input = input.serialize(&serializer).map_err(|e| Error::RustError(e.to_string()))?;
        let promise = match self.gateway.as_deref() {
            Some(id) => {
                let opts = Options { gateway: GatewayRef { id } }
                    .serialize(&serializer)
                    .map_err(|e| Error::RustError(e.to_string()))?;
                run.call3(target, &JsValue::from_str(model), &input, &opts)
            }
            None => run.call2(target, &JsValue::from_str(model), &input),
        }
        .map_err(js_err)?;
        let out = JsFuture::from(Promise::from(promise)).await.map_err(js_err)?;
        serde_wasm_bindgen::from_value(out).map_err(|e| Error::RustError(e.to_string()))
    }

    pub async fn record(&self, stage: &str, model: &str, input_tokens: u64, output_tokens: u64) {
        if let Err(e) = db::add_usage(self.db, stage, model, input_tokens, output_tokens, crate::ingest::now()).await {
            console_error!("usage: failed to record {stage}/{model}: {e}");
        }
    }

    pub async fn embed(&self, stage: &str, model: &str, texts: &[String]) -> Result<Vec<Vec<f32>>> {
        #[derive(Serialize)]
        struct EmbedIn<'t> {
            text: &'t [String],
        }
        let out: Value = self.run(model, &EmbedIn { text: texts }).await?;
        let data = out
            .get("data")
            .or_else(|| out.get("response"))
            .ok_or_else(|| Error::RustError("embedding output had no vectors".into()))?;
        let vectors: Vec<Vec<f32>> =
            serde_json::from_value(data.clone()).map_err(|e| Error::RustError(format!("embedding output: {e}")))?;
        if vectors.len() != texts.len() {
            return Err(Error::RustError(format!("asked for {} embeddings, got {}", texts.len(), vectors.len())));
        }
        let approx_tokens = texts.iter().map(|t| t.chars().count() as u64 / 4 + 1).sum();
        self.record(stage, model, approx_tokens, 0).await;
        Ok(vectors)
    }

    pub async fn chat(&self, stage: &str, model: &str, system: &str, user: &str, max_tokens: u32) -> Result<String> {
        #[derive(Serialize)]
        struct Message<'m> {
            role: &'m str,
            content: &'m str,
        }
        #[derive(Serialize)]
        struct ChatIn<'m> {
            messages: [Message<'m>; 2],
            max_tokens: u32,
            temperature: f32,
        }
        let input = ChatIn {
            messages: [Message { role: "system", content: system }, Message { role: "user", content: user }],
            max_tokens,
            temperature: 0.0,
        };
        let out: Value = self.run(model, &input).await?;
        let usage = out.get("usage");
        let tokens = |k: &str| usage.and_then(|u| u.get(k)).and_then(Value::as_u64);
        let input_tokens = tokens("prompt_tokens").unwrap_or(((system.len() + user.len()) / 4) as u64);
        let output_tokens = tokens("completion_tokens").unwrap_or(0);
        self.record(stage, model, input_tokens, output_tokens).await;
        match out.get("response") {
            Some(Value::String(s)) => Ok(s.clone()),
            Some(other) => Ok(other.to_string()),
            None => Err(Error::RustError("chat output had no response".into())),
        }
    }
}
