use news_core::images::{accept, pick, r2_key};
use worker::{
    console_error, Env, Fetch, Headers, HttpMetadata, Method, Request, RequestInit, Response,
    Result,
};

use crate::db;

const CACHE: &str = "private, max-age=31536000, immutable";

fn image_response(bytes: Vec<u8>, content_type: &str) -> Result<Response> {
    let headers = Headers::new();
    headers.set("Content-Type", content_type)?;
    headers.set("Cache-Control", CACHE)?;
    headers.set("X-Content-Type-Options", "nosniff")?;
    headers.set("Content-Security-Policy", "default-src 'none'")?;
    Ok(Response::from_bytes(bytes)?.with_headers(headers))
}

fn not_found() -> Result<Response> {
    Response::error("not found", 404)
}

async fn fetch_original(url: &str, user_agent: &str) -> Result<(u16, Option<String>, Vec<u8>)> {
    let headers = Headers::new();
    headers.set("User-Agent", user_agent)?;
    headers.set("Accept", "image/avif,image/webp,image/*;q=0.8")?;
    let mut init = RequestInit::new();
    init.with_method(Method::Get).with_headers(headers);
    let mut resp = Fetch::Request(Request::new_with_init(url, &init)?).send().await?;
    let status = resp.status_code();
    let content_type = resp.headers().get("Content-Type")?;
    let body = if status == 200 { resp.bytes().await? } else { Vec::new() };
    Ok((status, content_type, body))
}

pub async fn serve(env: &Env, article_id: i64, index: usize) -> Result<Response> {
    let db = db::db(env)?;
    let Some(images) = db::article_images(&db, article_id).await? else {
        return not_found();
    };
    let Some(url) = pick(&images, index) else {
        return not_found();
    };
    let key = r2_key(url);
    let bucket = env.bucket("IMAGES")?;

    if let Some(obj) = bucket.get(&key).execute().await? {
        let content_type = obj
            .http_metadata()
            .content_type
            .unwrap_or_else(|| "application/octet-stream".into());
        if let Some(body) = obj.body() {
            return image_response(body.bytes().await?, &content_type);
        }
    }

    let user_agent: String = db::setting(&db, "user_agent").await?;
    let max: usize = db::setting(&db, "image_max_bytes").await?;
    let (status, content_type, bytes) = match fetch_original(url, &user_agent).await {
        Ok(r) => r,
        Err(e) => {
            console_error!("img: article_id={article_id} fetch failed: {e}");
            return Response::error("image unavailable", 502);
        }
    };
    if status != 200 {
        return Response::error("image unavailable", 502);
    }
    let mime = match accept(content_type.as_deref(), bytes.len(), max) {
        Ok(m) => m,
        Err(e) => {
            console_error!("img: article_id={article_id} rejected: {e}");
            return Response::error("image rejected", 415);
        }
    };
    bucket
        .put(&key, bytes.clone())
        .http_metadata(HttpMetadata {
            content_type: Some(mime.clone()),
            ..HttpMetadata::default()
        })
        .execute()
        .await?;
    image_response(bytes, &mime)
}
