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
        match out.get("response") {
            Some(Value::String(s)) => Ok(s.clone()),
            Some(other) => Ok(other.to_string()),
            None => Err(Error::RustError("chat output had no response".into())),
        }
    }
}
