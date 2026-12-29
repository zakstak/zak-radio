use super::*;
use crate::router;
use wasm_bindgen::JsValue;
use web_sys::{RequestCredentials, RequestInit, RequestRedirect, Response, UrlSearchParams};

const LOGIN: &str = "dad-yoto-login";
const FOLIO: &str = "dad-yoto-folio";
const SHEET: &str = "yotoSheet";
const EXPIRED: &str = "Sign in to Yoto again to sync Dad.";
#[derive(Deserialize)]
pub(super) struct Approved {
    pub id: String,
    revision: u64,
    ticket: String,
}
thread_local! {
    static CALLBACK:RefCell<Option<serde_json::Value>>=const {RefCell::new(None)};
    static REVIEW:RefCell<Option<Approved>>=const {RefCell::new(None)};
}

pub(super) fn init() {
    if window().location().pathname().as_deref() == Ok("/recordings/yoto") {
        let query = window().location().search().unwrap_or_default();
        let folio = window()
            .session_storage()
            .ok()
            .flatten()
            .is_some_and(|storage| {
                let value = storage.get_item(FOLIO).ok().flatten();
                let _ = storage.remove_item(FOLIO);
                value.is_some()
            });
        let _ = window().history().unwrap().replace_state_with_url(
            &JsValue::NULL,
            "",
            Some(if folio {
                "/recordings?folio=1"
            } else {
                "/recordings"
            }),
        );
        let params = UrlSearchParams::new_with_str(&query).unwrap();
        let ticket = window()
            .session_storage()
            .ok()
            .flatten()
            .and_then(|storage| {
                let value = storage.get_item(LOGIN).ok().flatten();
                let _ = storage.remove_item(LOGIN);
                value
            });
        if let (Some(ticket), Some(code), Some(state)) =
            (ticket, params.get("code"), params.get("state"))
        {
            CALLBACK
                .with_borrow_mut(|c| *c = Some(json!({"ticket":ticket,"code":code,"state":state})));
        } else {
            notify("Yoto sign-in cancelled or expired.")
        }
    }
    click("recordingSync", |_| {
        let p = STATE.with_borrow(|s| s.current.clone());
        toggle(&id("recordingSync"), "disabled", true);
        spawn_local(async move {
            let started = api::send(
                "POST",
                "/api/recordings/yoto/start",
                json!({"id":p.id,"revision":p.revision}),
            )
            .await;
            toggle(&id("recordingSync"), "disabled", false);
            if router::path() != "/recordings"
                || STATE.with_borrow(|s| s.current.id != p.id || s.editing || !s.drafts.is_empty())
            {
                return;
            }
            let Ok(data) = started else {
                notify("Couldn’t start Yoto sign-in. Check your home connection and sign-in.");
                return;
            };
            let url = string(&data["url"]);
            if !url.starts_with("https://login.yotoplay.com/authorize?")
                || !window().session_storage().ok().flatten().is_some_and(|s| {
                    let mode = if router::folio() {
                        s.set_item(FOLIO, "1")
                    } else {
                        s.remove_item(FOLIO)
                    };
                    mode.is_ok() && s.set_item(LOGIN, string(&data["ticket"])).is_ok()
                })
                || window().location().assign(url).is_err()
            {
                notify("Allow session storage to sign in to Yoto.")
            }
        });
    });
    click("yotoCancel", |_| router::close(SHEET));
    on(&id(SHEET), "close", |_| {
        REVIEW.with_borrow_mut(|r| *r = None);
        id("yotoImages").set_text_content(None);
    });
    on(&id("yotoImages"), "change", |e| {
        let Some(field) = closest(&e, "input") else {
            return;
        };
        let name = field
            .unchecked_ref::<HtmlInputElement>()
            .files()
            .and_then(|l| l.get(0))
            .map(|f| f.name())
            .unwrap_or_default();
        if let Some(row) = closest(&e, "div")
            && let Ok(Some(hint)) = row.query_selector("small")
        {
            hint.set_text_content(Some(&name))
        }
    });
    click("yotoSend", |_| {
        let Some(auth) = REVIEW.with_borrow_mut(Option::take) else {
            return;
        };
        let p = STATE.with_borrow(|s| s.current.clone());
        toggle(&id("yotoSend"), "disabled", true);
        toggle(&id("yotoArt"), "disabled", true);
        text("yotoError", "");
        spawn_local(async move {
            let result = submit(&auth, &p).await;
            show("yotoProgress", false);
            text("yotoStatus", "");
            toggle(&id("yotoArt"), "disabled", false);
            match result {
                Ok(message) => {
                    router::close(SHEET);
                    notify(message);
                    if router::path() == "/recordings" {
                        route()
                    }
                }
                Err((message, retry)) => {
                    if query("#yotoSheet[open]").is_none() {
                        notify(&message);
                        return;
                    }
                    text("yotoError", &message);
                    if retry {
                        REVIEW.with_borrow_mut(|r| *r = Some(auth));
                        toggle(&id("yotoSend"), "disabled", false);
                    } else {
                        text("yotoCancel", "Close")
                    }
                }
            }
        });
    });
}

pub(super) async fn returned() -> Option<Approved> {
    let callback = CALLBACK.with_borrow_mut(Option::take)?;
    let result = api::send("POST", "/api/recordings/yoto/return", callback)
        .await
        .ok()
        .and_then(|v| serde_json::from_value(v).ok());
    if result.is_none() {
        notify(EXPIRED)
    }
    result
}

fn image_input(key: &str, title: &str, action: &str, accept: &str) {
    let row = el("div", "", "");
    let info = el("span", "field", title);
    append(&info, &el("small", "field-hint", ""));
    append(&row, &info);
    let button = el("label", "button", action);
    let file = el("input", "", "");
    attribute(&file, "type", "file");
    attribute(&file, "name", key);
    attribute(&file, "accept", accept);
    attribute(&file, "aria-label", &format!("{action} · {title}"));
    append(&button, &file);
    append(&row, &button);
    append(&id("yotoImages"), &row);
}
pub(super) fn review(auth: Approved) {
    let p = STATE.with_borrow(|s| s.current.clone());
    if router::path() != "/recordings"
        || p.id != auth.id
        || p.revision != auth.revision
        || p.yoto.is_none()
    {
        notify(EXPIRED);
        return;
    }
    id("yotoImages").set_text_content(None);
    image_input("cover", "Playlist cover", "Cover", "image/jpeg,image/png");
    for (index, t) in p.tracks.iter().enumerate() {
        image_input(
            &t.id,
            &format!("{:02}  {}", index + 1, t.title),
            "Icon",
            "image/png",
        );
    }
    text(
        "yotoSend",
        match p.yoto.as_deref() {
            Some("create") => "Create Dad",
            Some("check") => "Check Dad",
            _ => "Update Dad",
        },
    );
    text(
        "yotoStatus",
        "JPEG or PNG cover up to 3 MiB · 16 × 16 PNG icons",
    );
    let checking = p.yoto.as_deref() == Some("check");
    show("yotoArt", !checking);
    if checking {
        text(
            "yotoStatus",
            "Check the previous sync without changing Yoto.",
        )
    }
    text("yotoCancel", "Cancel");
    text("yotoError", "");
    toggle(&id("yotoSend"), "disabled", false);
    REVIEW.with_borrow_mut(|r| *r = Some(auth));
    router::open(SHEET);
}

// The gateway admits only the player to anonymous streams. Check local
// audio through the owner’s signed-in preview without playing it.
async fn playable(id: &str) -> Result<bool, JsValue> {
    let init = RequestInit::new();
    init.set_credentials(RequestCredentials::SameOrigin);
    init.set_redirect(RequestRedirect::Error);
    let headers = web_sys::Headers::new()?;
    headers.set("Range", "bytes=0-0")?;
    init.set_headers_headers(&headers);
    let controller = web_sys::AbortController::new()?;
    init.set_signal(Some(&controller.signal()));
    let _timeout = gloo_timers::callback::Timeout::new(8000, move || controller.abort());
    let r = JsFuture::from(
        window().fetch_with_str_and_init(&format!("/recording-preview/{}", encode(id)), &init),
    )
    .await?
    .unchecked_into::<Response>();
    Ok(r.status() == 206
        && r.headers().get("content-type")?.as_deref() == Some("audio/mpeg")
        && r.headers()
            .get("content-range")?
            .is_some_and(|v| v.starts_with("bytes 0-0/"))
        && js_sys::Uint8Array::new(&JsFuture::from(r.array_buffer()?).await?).length() == 1)
}
async fn submit(auth: &Approved, p: &List) -> Result<&'static str, (String, bool)> {
    let body = FormData::new().unwrap();
    body.append_with_str("ticket", &auth.ticket).unwrap();
    for input in all("#yotoImages input") {
        let field = input.unchecked_ref::<HtmlInputElement>();
        if let Some(file) = field.files().and_then(|files| files.get(0)) {
            body.append_with_blob_and_filename(&field.name(), &file, "image")
                .map_err(|_| ("Couldn’t read the selected image.".into(), true))?;
        }
    }
    if p.yoto.as_deref() != Some("check") {
        for (i, t) in p.tracks.iter().enumerate() {
            text(
                "yotoStatus",
                &format!("Checking recording {} of {}…", i + 1, p.tracks.len()),
            );
            if !playable(&t.id).await.unwrap_or(false) {
                return Err((
                    format!(
                        "Can’t preview “{}”. Check your sign-in and try again.",
                        t.title
                    ),
                    true,
                ));
            }
            if query("#yotoSheet[open]").is_none() {
                return Err(("Cancelled.".into(), false));
            }
        }
    }
    text("yotoStatus", "Syncing Dad…");
    text("yotoCancel", "Close");
    show("yotoProgress", true);
    let r = api::upload("/api/recordings/yoto/sync", &body, "yotoProgress", || {})
        .await
        .map_err(|_| ("Connection lost. Check Dad before retrying.".into(), false))?;
    let raw = r.response_text().ok().flatten().unwrap_or_default();
    match r.status() {
        Ok(401 | 403) => {
            return Err((
                "Check your Zak Radio sign-in and home connection.".into(),
                false,
            ));
        }
        Ok(422) => {
            return Err((
                "Yoto declined the playlist. Sign in again to retry.".into(),
                false,
            ));
        }
        Ok(429) => {
            return Err((
                "Zak Radio is busy. Wait a moment, then sign in again.".into(),
                false,
            ));
        }
        _ => {}
    }
    if r.status() == Ok(400) {
        text("yotoCancel", "Cancel");
        return Err(("Check the cover and icons, then try again.".into(), true));
    }
    if r.status() == Ok(409) {
        return Err((
            "Dad changed or sign-in expired. Check the Yoto playlist and sign in again.".into(),
            false,
        ));
    }
    let reply = serde_json::from_str::<serde_json::Value>(&raw).unwrap_or_default();
    match reply["result"].as_str() {
        Some("created") => Ok("Dad created. Link your card in the Yoto app."),
        Some("updated") => Ok("Dad updated on Yoto."),
        Some("checked") => Ok("Previous sync checked. Sync again to send any changes."),
        Some("verified") => Ok("Dad is up to date on Yoto."),
        _ => Err((
            "Couldn’t confirm sync. Check Dad on Yoto before trying again.".into(),
            false,
        )),
    }
}
