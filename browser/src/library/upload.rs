use super::*;
use futures::channel::oneshot;
use std::cell::Cell;
use wasm_bindgen::{JsValue, closure::Closure};
use web_sys::{
    File, FormData, HtmlFormElement, HtmlTextAreaElement, ProgressEvent, XmlHttpRequest,
};

const DIALOG: &str = "songUploadDialog";
const FORM: &str = "songUploadForm";
const TITLE: &str = "songUploadTitleField";
const ARTIST: &str = "songUploadArtistField";
const AUDIO: &str = "songUploadAudioField";
const LYRICS: &str = "songUploadLyricsField";
const HINT: &str = "songUploadAudioHint";
const RESULT: &str = "songUploadResult";
const STATUS: &str = "songUploadStatus";
const ERROR: &str = "songUploadError";
const RESULT_ERROR: &str = "songUploadResultError";
const PROGRESS: &str = "songUploadProgress";
const ACTIONS: [&str; 2] = ["songUploadStatusActions", "songUploadResultActions"];

thread_local! {
    static BUSY:Cell<bool>=const{Cell::new(false)};
    static KEEP_FOCUS:Cell<bool>=const{Cell::new(false)};
    static LIMITS:RefCell<Value>=const{RefCell::new(Value::Null)};
    static AUDIO_CHECK:RefCell<Option<(File,Option<f64>)>>=const{RefCell::new(None)};
}

pub(super) fn access() {
    spawn_local(async {
        if let Ok(limits) = api::get("/api/song-upload").await {
            show("songUploadEntry", limits["enabled"] == true);
            show("songUploadOpen", limits["can_upload"] == true);
            show("songKeysOpen", limits["can_manage_keys"] == true);
            show("songUploadSignIn", limits["can_upload"] != true);
            attr("songUploadSignIn", "href", &forms::relative());
            LIMITS.set(limits);
        }
    });
}
fn limit(name: &str, fallback: u64) -> u64 {
    LIMITS.with_borrow(|l| l[name].as_u64().unwrap_or(fallback))
}
fn form() -> HtmlFormElement {
    id(FORM).unchecked_into()
}
fn audio() -> Option<File> {
    input(AUDIO).files()?.get(0)
}

async fn audio_facts(file: &File) -> Result<f64, String> {
    if !file.name().to_ascii_lowercase().ends_with(".mp3") {
        return Err("Choose an MP3 file. Its name ends in .mp3.".into());
    }
    if file.size() == 0. {
        return Err("This file is empty. Choose another MP3 file.".into());
    }
    if file.size() > limit("max_audio_bytes", 32 << 20) as f64 {
        return Err(format!(
            "This file is {}. Choose an MP3 up to 32 MB.",
            file_size(file.size())
        ));
    }
    let cached = AUDIO_CHECK.with_borrow(|check| {
        check
            .as_ref()
            .filter(|(f, _)| f == file)
            .map(|(_, duration)| *duration)
    });
    let duration = if let Some(value) = cached {
        value
    } else {
        let bytes = JsFuture::from(file.array_buffer())
            .await
            .map_err(|_| "This file couldn’t be read. Choose another MP3.")?;
        let value = mp3::duration(&js_sys::Uint8Array::new(&bytes).to_vec());
        if audio().as_ref() == Some(file) {
            AUDIO_CHECK.set(Some((file.clone(), value)));
        }
        value
    };
    duration
        .filter(|d| *d <= limit("max_duration_seconds", 1200) as f64)
        .ok_or_else(|| "Choose a complete MP3 up to 20 minutes long.".into())
}

async fn describe() {
    forms::field(AUDIO, "");
    text(HINT, "Up to 32 MB and 20 minutes.");
    let Some(file) = audio() else {
        return;
    };
    let result = audio_facts(&file).await;
    if audio().as_ref() != Some(&file) {
        return;
    }
    match result {
        Ok(seconds) => text(
            HINT,
            &format!("{} · {}", time(seconds), file_size(file.size())),
        ),
        Err(message) => forms::field(AUDIO, &message),
    }
}

async fn validate() -> bool {
    let file = audio();
    let audio_error = match &file {
        Some(file) => audio_facts(file).await.err().unwrap_or_default(),
        None => "Choose an MP3 file.".into(),
    };
    if file != audio() {
        return false;
    }
    let lyrics = id(LYRICS).unchecked_into::<HtmlTextAreaElement>().value();
    // Textarea values use LF, while multipart transmits a CRLF for each line break.
    let bytes = lyrics.len() + lyrics.matches('\n').count();
    let lyrics_error = if bytes > limit("max_lyrics_bytes", 64 << 10) as usize {
        "These lyrics are too long. Shorten them to about 60,000 characters."
    } else if lyrics
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    {
        "Remove hidden control characters from the lyrics."
    } else {
        ""
    };
    forms::validate(&[
        (
            TITLE,
            &forms::name(&input(TITLE).value(), 120, "Enter a title."),
        ),
        (
            ARTIST,
            &forms::name(&input(ARTIST).value(), 120, "Enter the artist."),
        ),
        (AUDIO, &audio_error),
        (LYRICS, lyrics_error),
    ])
}

fn status(message: &str) {
    text(STATUS, message);
    if !is_open(DIALOG) {
        text(RESULT, message);
    }
}

// XMLHttpRequest provides progress events while sending the multipart body.
// The future owns all callbacks until loadend, including error and timeout.
async fn send(body: &FormData, title: String) -> Result<XmlHttpRequest, JsValue> {
    let xhr = XmlHttpRequest::new()?;
    xhr.open("POST", "/api/tracks")?;
    xhr.set_timeout(150_000);
    let upload = xhr.upload()?;
    let progress = Closure::<dyn FnMut(ProgressEvent)>::new(|e: ProgressEvent| {
        if e.length_computable() && e.total() > 0. {
            attr(
                PROGRESS,
                "value",
                &(100. * e.loaded() / e.total()).round().to_string(),
            );
        }
    });
    let sent = Closure::<dyn FnMut()>::new(move || {
        let _ = id(PROGRESS).remove_attribute("value");
        status(&format!("Checking “{title}”…"));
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

fn show_button(key: &str) -> Element {
    let show = button("Show song", "button", "show-song");
    put(&show, "data-track", key);
    show
}
async fn listed(key: &str) -> Option<Value> {
    if key.is_empty() {
        return None;
    }
    for _ in 0..3 {
        if let Some(track) = lookup(key) {
            return Some(track);
        }
        radio::reload().await;
        if lookup(key).is_none() {
            gloo_timers::future::TimeoutFuture::new(150).await;
        }
    }
    lookup(key)
}

async fn finish(request: Option<XmlHttpRequest>) {
    let response = request.as_ref();
    let header = |key: &str| {
        response
            .and_then(|r| r.get_response_header(key).ok().flatten())
            .unwrap_or_default()
    };
    let code = response.and_then(|r| r.status().ok()).unwrap_or_default();
    let payload = if header("Content-Type").contains("application/json") {
        response
            .and_then(|r| r.response_text().ok().flatten())
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .unwrap_or_default()
    } else {
        Value::Null
    };
    let track_id = s(&payload["track"]["id"]);
    if code == 201 && !track_id.is_empty() {
        form().reset();
        let track = listed(track_id).await;
        let title = title(track.as_ref().unwrap_or(&payload["track"]));
        let mut message = format!("“{title}” is now in Library.");
        if track.is_some() {
            for name in ACTIONS {
                append(&id(name), &show_button(track_id));
                show(name, true);
            }
        } else {
            message.push_str(" Refresh Library to see it.");
        }
        text(STATUS, &message);
        text(RESULT, &message);
        if is_open(DIALOG) {
            focus_first(&id(ACTIONS[0]), "button");
        }
        return;
    }
    text(STATUS, "");
    text(RESULT, "");
    let redirected = response.is_some_and(|r| {
        web_sys::Url::new(&r.response_url()).is_ok_and(|u| u.pathname() != "/api/tracks")
    });
    let signed_out = code == 401 || redirected || (code > 0 && code < 400 && payload.is_null());
    let mut retry = Some(button("Try again", "button", "retry-upload"));
    let reason = s(&payload["error"]["code"]);
    let error = api::Error {
        status: if signed_out { 401 } else { code },
        retry_after: header("Retry-After").parse().unwrap_or_default(),
        ..Default::default()
    };
    let message = match reason {
        "duplicate_audio" => {
            let existing = s(&payload["existing_track_id"]);
            let track = listed(existing).await;
            retry = track.as_ref().map(|_| show_button(existing));
            track
                .as_ref()
                .map(|t| format!("This song is already in Library as “{}”.", title(t)))
                .unwrap_or_else(|| "This song is already in Library.".into())
        }
        _ if code == 413 || reason == "invalid_audio" => {
            let message = if code == 413 {
                "This song is too large to upload. Choose an MP3 up to 32 MB."
            } else {
                "Zak Radio couldn’t play this file. Choose a complete MP3 up to 20 minutes long."
            };
            forms::field(AUDIO, message);
            if is_open(DIALOG) {
                focus(&id(AUDIO));
                return;
            }
            retry = None;
            message.into()
        }
        "invalid_request" => {
            retry = None;
            "The song wasn’t added. Check the title, artist, and lyrics.".into()
        }
        "catalog_conflict" | "storage_full" => {
            retry = None;
            "Library is full, so the song wasn’t added. Ask the person who runs Zak Radio to make room.".into()
        }
        "upload_busy" => {
            "Another song is being added, so this one wasn’t. Try again in a moment.".into()
        }
        _ if !id(PROGRESS).has_attribute("value") && (code == 0 || code >= 500) => format!(
            "{} The song may have been added. Trying again won’t add it twice.",
            problem(&error)
        ),
        _ => format!("The song wasn’t added. {}", problem(&error)),
    };
    let dest = if is_open(DIALOG) { ERROR } else { RESULT_ERROR };
    forms::error(dest, &message, signed_out, retry);
}

async fn submit() {
    if BUSY.replace(true) {
        return;
    }
    forms::clear_error(ERROR);
    forms::clear_error(RESULT_ERROR);
    if validate().await {
        let body = FormData::new_with_form(&form());
        let title = input(TITLE).value().trim().to_owned();
        focus(&id("songUploadSubmit"));
        flag(&id("songUploadFields"), "disabled", true);
        attr(FORM, "aria-busy", "true");
        attr("songUploadSubmit", "aria-disabled", "true");
        show("songUploadProgressRow", true);
        attr(PROGRESS, "value", "0");
        for name in ACTIONS {
            forms::clear_error(name);
        }
        text(RESULT, "");
        status(&format!("Uploading “{title}”…"));
        let request = if let Ok(body) = body {
            send(&body, title).await.ok()
        } else {
            None
        };
        show("songUploadProgressRow", false);
        flag(&id("songUploadFields"), "disabled", false);
        let _ = id(FORM).remove_attribute("aria-busy");
        let _ = id("songUploadSubmit").remove_attribute("aria-disabled");
        finish(request).await;
    }
    BUSY.set(false);
}

fn action(e: Event) {
    let Some(item) = target(&e, "[data-lib]") else {
        return;
    };
    match prop(&item, "data-lib").as_str() {
        "retry-upload" => {
            router::open(DIALOG);
            spawn_local(submit());
        }
        "show-song" => {
            KEEP_FOCUS.set(is_open(DIALOG));
            router::close(DIALOG);
            forms::clear_error(RESULT_ERROR);
            show_track(&prop(&item, "data-track"));
        }
        _ => {}
    }
}

pub(super) fn init() {
    for name in [TITLE, ARTIST, LYRICS] {
        on(&id(name), "input", move |_| forms::field(name, ""));
    }
    on(&id(AUDIO), "change", |_| spawn_local(describe()));
    on(&id(FORM), "reset", |_| {
        AUDIO_CHECK.set(None);
        for name in [TITLE, ARTIST, AUDIO, LYRICS] {
            forms::field(name, "");
        }
        text(HINT, "Up to 32 MB and 20 minutes.");
    });
    click("songUploadOpen", |_| {
        KEEP_FOCUS.set(false);
        if !BUSY.get() {
            text(STATUS, "");
            forms::clear_error(ACTIONS[0]);
        }
        router::open(DIALOG);
        if !BUSY.get() {
            focus(&first(&id(FORM), "[aria-invalid=true]").unwrap_or_else(|| id(TITLE)));
        }
    });
    click("songUploadClose", |_| router::close(DIALOG));
    on(&id(DIALOG), "close", |_| {
        if BUSY.get() {
            text(RESULT, &id(STATUS).text_content().unwrap_or_default());
        }
        if !KEEP_FOCUS.replace(false) {
            forms::restore("songUploadOpen");
        }
    });
    on(&id(FORM), "submit", |e| {
        e.prevent_default();
        spawn_local(submit());
    });
    click(DIALOG, action);
    click("songUploadEntry", action);
    on(&document(), "visibilitychange", |_| {
        if active()
            && !document().hidden()
            && LIMITS
                .with_borrow(|limits| limits["enabled"] == true && limits["can_upload"] != true)
        {
            access();
        }
    });
}
