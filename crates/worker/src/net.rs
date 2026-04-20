use std::time::Duration;

use futures_util::future::{select, Either};
use worker::wasm_bindgen_futures::JsFuture;
use worker::{js_sys, web_sys, Delay, Error, Fetch, Headers, Method, Request, RequestInit, Result};

pub struct Fetched {
    pub status: u16,
    pub final_url: String,
    pub content_type: Option<String>,
    pub retry_after: Option<String>,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub body: Vec<u8>,
    pub too_large: bool,
}

impl Fetched {
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

pub async fn get(
    url: &str,
    user_agent: &str,
    accept: &str,
    timeout: Duration,
    max_bytes: usize,
) -> Result<Fetched> {
    get_with(url, &[("User-Agent", user_agent), ("Accept", accept)], timeout, max_bytes).await
}

pub async fn get_with(
    url: &str,
    request_headers: &[(&str, &str)],
    timeout: Duration,
    max_bytes: usize,
) -> Result<Fetched> {
    let headers = Headers::new();
    for (name, value) in request_headers {
        headers.set(name, value)?;
    }
    let mut init = RequestInit::new();
    init.with_method(Method::Get).with_headers(headers);
    let fetch = Fetch::Request(Request::new_with_init(url, &init)?);
    let send = Box::pin(fetch.send());
    let timer = Box::pin(Delay::from(timeout));
    let resp = match select(send, timer).await {
        Either::Left((r, _)) => r?,
        Either::Right(_) => return Err(Error::RustError(format!("timeout after {timeout:?}"))),
    };

    let raw: web_sys::Response = resp.into();
    let status = raw.status();
    let h = raw.headers();
    let header = |k: &str| h.get(k).ok().flatten();
    let declared = header("content-length").and_then(|v| v.parse::<usize>().ok());
    let mut fetched = Fetched {
        status,
        final_url: raw.url(),
        content_type: header("content-type"),
        retry_after: header("retry-after"),
        etag: header("etag"),
        last_modified: header("last-modified"),
        body: Vec::new(),
        too_large: declared.is_some_and(|n| n > max_bytes),
    };
    if fetched.too_large || !(200..300).contains(&status) {
        return Ok(fetched);
    }
    let read = JsFuture::from(raw.array_buffer().map_err(Error::from)?);
    let timer = Box::pin(Delay::from(timeout));
    let buffer = match select(read, timer).await {
        Either::Left((b, _)) => b.map_err(Error::from)?,
        Either::Right(_) => return Err(Error::RustError(format!("body timeout after {timeout:?}"))),
    };
    let bytes = js_sys::Uint8Array::new(&buffer).to_vec();
    if bytes.len() > max_bytes {
        fetched.too_large = true;
    } else {
        fetched.body = bytes;
    }
    Ok(fetched)
}
