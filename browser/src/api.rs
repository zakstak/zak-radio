use crate::dom::window;
use gloo_timers::callback::Timeout;
use serde_json::Value;
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;
use web_sys::{AbortController, RequestInit, Response, XmlHttpRequest};

#[derive(Debug, Clone, Default)]
pub struct Error {
    pub status: u16,
    pub message: String,
    pub code: String,
    pub retry_after: u32,
    pub limit: u32,
    pub limit_scope: String,
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
impl From<JsValue> for Error {
    fn from(_: JsValue) -> Self {
        Self {
            message: if window().navigator().on_line() {
                "Can’t reach Zak Radio."
            } else {
                "You’re offline."
            }
            .to_owned(),
            ..Default::default()
        }
    }
}
pub async fn get(path: &str) -> Result<Value, Error> {
    send("GET", path, Value::Null).await
}
fn options(method: &str, body: Value) -> Result<RequestInit, Error> {
    let init = RequestInit::new();
    init.set_method(method);
    let headers = web_sys::Headers::new()?;
    headers.set("Accept", "application/json")?;
    if !body.is_null() {
        init.set_body(&body.to_string().into());
        headers.set("Content-Type", "application/json")?;
    }
    init.set_headers_headers(&headers);
    Ok(init)
}
pub fn keepalive(path: &str, body: Value) {
    if let Ok(init) = options("POST", body) {
        let _ = js_sys::Reflect::set(&init, &"keepalive".into(), &JsValue::TRUE);
        let promise = window().fetch_with_str_and_init(path, &init);
        wasm_bindgen_futures::spawn_local(async move {
            let _ = JsFuture::from(promise).await;
        });
    }
}
pub async fn send(method: &str, path: &str, body: Value) -> Result<Value, Error> {
    let init = options(method, body)?;
    if method == "DELETE" {
        let _ = js_sys::Reflect::set(&init, &"keepalive".into(), &JsValue::TRUE);
    }
    let controller = AbortController::new()?;
    init.set_signal(Some(&controller.signal()));
    let delay = if path.starts_with("https:") {
        5000
    } else {
        15000
    };
    let _timer = Timeout::new(delay, move || controller.abort());
    let response = JsFuture::from(window().fetch_with_str_and_init(path, &init))
        .await?
        .unchecked_into::<Response>();
    let raw = JsFuture::from(response.text()?)
        .await?
        .as_string()
        .unwrap_or_default();
    let parsed = serde_json::from_str::<Value>(&raw);
    if response.ok() {
        return parsed.map_err(|_| Error {
            status: response.status(),
            message: "Invalid server response.".into(),
            ..Default::default()
        });
    }
    let header = |key: &str| {
        response
            .headers()
            .get(key)
            .ok()
            .flatten()
            .unwrap_or_default()
    };
    let details = &parsed.unwrap_or_default()["error"];
    Err(Error {
        status: response.status(),
        message: details["message"]
            .as_str()
            .unwrap_or(raw.trim())
            .chars()
            .take(256)
            .collect(),
        code: details["code"].as_str().unwrap_or_default().into(),
        limit: header("X-Station-Limit").parse().unwrap_or_default(),
        retry_after: header("Retry-After").parse().unwrap_or_default(),
        limit_scope: header("X-Station-Limit-Scope"),
    })
}

// XMLHttpRequest provides progress events while sending the multipart body.
// The future owns all callbacks until loadend, including error and timeout.
pub async fn upload(
    path: &str,
    body: &web_sys::FormData,
    progress_id: &'static str,
    checking: impl FnMut() + 'static,
) -> Result<XmlHttpRequest, JsValue> {
    use crate::dom::{attr, id};
    use futures::channel::oneshot;
    use wasm_bindgen::closure::Closure;
    use web_sys::ProgressEvent;
    let xhr = XmlHttpRequest::new()?;
    xhr.open("POST", path)?;
    xhr.set_timeout(150_000);
    let upload = xhr.upload()?;
    let progress = Closure::<dyn FnMut(ProgressEvent)>::new(move |e: ProgressEvent| {
        if e.length_computable() && e.total() > 0. {
            attr(
                progress_id,
                "value",
                &(100. * e.loaded() / e.total()).round().to_string(),
            );
        }
    });
    let mut checking = checking;
    let sent = Closure::<dyn FnMut()>::new(move || {
        let _ = id(progress_id).remove_attribute("value");
        checking();
    });
    let (tx, rx) = oneshot::channel::<()>();
    let done = Closure::once(move || {
        let _ = tx.send(());
    });
    upload.set_onprogress(Some(progress.as_ref().unchecked_ref()));
    upload.set_onload(Some(sent.as_ref().unchecked_ref()));
    xhr.set_onloadend(Some(done.as_ref().unchecked_ref()));
    xhr.send_with_opt_form_data(Some(body))?;
    let _ = rx.await;
    xhr.set_onloadend(None);
    upload.set_onload(None);
    upload.set_onprogress(None);
    Ok(xhr)
}
