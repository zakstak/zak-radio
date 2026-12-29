//! Recordings stay out of song state, local downloads and the station player.
mod yoto;
use crate::{api, dom::*, player};
use serde::Deserialize;
use serde_json::json;
use std::cell::RefCell;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::{JsFuture, spawn_local};
use web_sys::{
    DragEvent, Element, File, FileList, FormData, HtmlAudioElement, HtmlElement, HtmlInputElement,
    HtmlSelectElement,
};

#[derive(Clone, Default, Deserialize)]
struct List {
    id: String,
    name: String,
    revision: u64,
    tracks: Vec<Track>,
    yoto: Option<String>,
    cover: Option<String>,
}
#[derive(Clone, Deserialize)]
struct Track {
    id: String,
    title: String,
    path: Option<String>,
    seconds: Option<u32>,
    icon: Option<String>,
}
#[derive(Clone)]
struct Draft {
    file: File,
    title: String,
    key: String,
}
#[derive(Default)]
struct State {
    lists: Vec<List>,
    current: List,
    drafts: Vec<Draft>,
    editing: bool,
    busy: bool,
    previous: Option<String>,
}
thread_local! {static STATE:RefCell<State>=RefCell::default();}
const API: &str = "/api/recordings";
const PROGRESS: &str = "recordingProgress";

fn input(name: &str) -> HtmlInputElement {
    id(name).unchecked_into()
}
fn select() -> HtmlSelectElement {
    id("recordingList").unchecked_into()
}
fn fresh() -> List {
    List {
        id: random(16),
        ..Default::default()
    }
}
fn error(message: &str) {
    text("recordingError", message);
    text("recordingStatus", "");
}
pub fn leave() {
    let audio = preview_audio();
    if let Some(controls) = audio.parent_element() {
        let _ = audio.pause();
        preview_state();
        if let Some(li) = controls.parent_element() {
            class(&li, "is-current", false);
            class(&li, "is-playing", false);
        }
        let _ = audio.remove_attribute("src");
        audio.load();
        controls.remove();
        audio.remove();
    }
}
pub fn route() {
    if STATE.with_borrow(|s| s.busy || s.editing || !s.drafts.is_empty()) {
        return;
    }
    show("recordingRetry", false);
    show("recordingNew", false);
    show("recordingFields", false);
    text("recordingLoadError", "");
    error("");
    STATE.with_borrow_mut(|s| s.busy = true);
    spawn_local(async {
        let approved = yoto::returned().await;
        let response = api::get(API).await;
        STATE.with_borrow_mut(|s| s.busy = false);
        match response {
            Ok(data) => {
                let Ok(lists) = serde_json::from_value::<Vec<List>>(data["playlists"].clone())
                else {
                    text("recordingLoadError", "Couldn’t read playlists.");
                    show("recordingRetry", true);
                    return;
                };
                STATE.with_borrow_mut(|s| {
                    if let Some(a) = &approved {
                        s.current.id = a.id.clone();
                    }
                    s.current = lists
                        .iter()
                        .find(|p| p.id == s.current.id)
                        .or_else(|| {
                            // Only the server can identify the owner's configured Dad.
                            lists
                                .iter()
                                .find(|p| p.yoto.is_some() && crate::router::folio())
                        })
                        .or_else(|| lists.first())
                        .cloned()
                        .unwrap_or_else(fresh);
                    s.previous = None;
                    s.lists = lists;
                });
                render();
                show("recordingFields", true);
                if let Some(a) = approved {
                    yoto::review(a)
                }
            }
            Err(e) => {
                text(
                    "recordingLoadError",
                    if e.status == 401 {
                        "Sign in to manage private recordings."
                    } else {
                        "Couldn’t load your playlists. Check your connection and sign-in."
                    },
                );
                show("recordingRetry", true);
            }
        }
    });
}

fn icon(tools: &Element, action: &str, label: &str, svg: &str) -> Element {
    let b = el("button", "icon-button", "");
    attribute(&b, "data-recording-action", action);
    attribute(&b, "aria-label", label);
    attribute(&b, "title", label);
    b.set_inner_html(svg);
    append(tools, &b);
    b
}
fn item(parent: &str, i: usize, classes: &str) -> Element {
    let li = el("li", classes, "");
    attribute(&li, "data-position", &i.to_string());
    append(&id(parent), &li);
    li
}
fn editor(parent: &str, i: usize, len: usize, offset: usize, label: &str, source: Option<&str>) {
    let li = item(parent, i, "");
    let number = offset + i + 1;
    append(&li, &el("span", "tabular", &format!("{number:02}")));
    let field = el("input", "text-input", "");
    attribute(&field, "aria-label", &format!("Title {number}"));
    attribute(&field, "maxlength", "120");
    field.unchecked_ref::<HtmlInputElement>().set_value(label);
    append(&li, &field);
    let tools = el("div", "recording-moves", "");
    append(&li, &tools);
    let up = icon(
        &tools,
        "up",
        &format!("Move up · {label}"),
        r#"<svg viewBox="0 0 24 24" aria-hidden="true"><path d="m6 15 6-6 6 6"/></svg>"#,
    );
    let down = icon(
        &tools,
        "down",
        &format!("Move down · {label}"),
        r#"<svg viewBox="0 0 24 24" aria-hidden="true"><path d="m6 9 6 6 6-6"/></svg>"#,
    );
    toggle(&up, "disabled", i == 0);
    toggle(&down, "disabled", i + 1 == len);
    if let Some(name) = source {
        icon(
            &tools,
            "remove",
            &format!("Remove file · {label}"),
            r#"<svg viewBox="0 0 24 24" aria-hidden="true"><path d="m6 6 12 12M6 18 18 6"/></svg>"#,
        );
        append(&li, &el("p", "field-hint", name));
    }
}

fn recording_art(id: &str, data: Option<&str>, mime: &str) -> Element {
    let Some(bytes) = data else {
        return artwork(&json!({"id":id}));
    };
    let img = el("img", "recording-art", "");
    attribute(&img, "alt", "");
    attribute(&img, "src", &format!("data:image/{mime};base64,{bytes}"));
    img
}

fn track_row(i: usize, t: &Track) {
    let li = item("recordingTracks", i, "track-card is-list");
    let cover = el("div", "track-card-art", "");
    append(&cover, &recording_art(&t.id, t.icon.as_deref(), "png"));
    append(&li, &cover);
    let body = el("div", "track-card-body", "");
    append(&body, &el("strong", "track-card-title", &t.title));
    append(
        &body,
        &el(
            "span",
            "track-card-meta tabular",
            &format!("Track {:02}", i + 1),
        ),
    );
    append(&li, &body);
    let duration = t.seconds.map(|s| time(s.into())).unwrap_or_default();
    append(&li, &el("span", "track-card-duration tabular", &duration));
    let tools = el("div", "track-card-actions", "");
    append(&li, &tools);
    let play = icon(
        &tools,
        "preview",
        &format!("Preview {}", t.title),
        crate::icons::PLAY,
    );
    class(&play, "track-card-preview", true);
    attribute(&play, "data-preview", &format!("Preview {}", t.title));
    if t.path.is_none() {
        return;
    }
    let more = icon(
        &tools,
        "more",
        &format!("More options for {}", t.title),
        crate::icons::MORE,
    );
    class(&more, "track-card-more", true);
    let target = format!("recordingMenu{i}");
    attribute(&more, "popovertarget", &target);
    let menu = el("div", "menu-popover library-menu recording-actions", "");
    attribute(&menu, "id", &target);
    attribute(&menu, "popover", "auto");
    let head = el("div", "library-menu-head", "");
    append(&head, &el("strong", "", &t.title));
    append(
        &head,
        &el(
            "span",
            "",
            "Anyone on your home network with this link can play the recording.",
        ),
    );
    append(&menu, &head);
    for (action, label) in [("copy", "Copy link"), ("rotate", "Reset link")] {
        let b = el("button", "", label);
        attribute(&b, "data-recording-action", action);
        attribute(&b, "popovertarget", &target);
        attribute(&b, "popovertargetaction", "hide");
        class(&b, "is-danger", action == "rotate");
        append(&menu, &b);
    }
    append(&li, &menu);
}
fn render() {
    leave();
    STATE.with_borrow(|s| {
        let p = &s.current;
        let saved = p.revision > 0;
        let adding = !s.drafts.is_empty();
        let browsing = saved && !adding && !s.editing;
        let linked = p.tracks.first().is_some_and(|t| t.path.is_some());
        let picker = id("recordingList");
        picker.set_text_content(None);
        for list in &s.lists {
            let option = el("option", "", &list.name);
            attribute(&option, "value", &list.id);
            append(&picker, &option);
        }
        select().set_value(&p.id);
        text("recordingTitle", &p.name);
        attr("recordingList", "title", "Switch playlist");
        show("recordingPicker", saved && !s.editing);
        toggle(&picker, "disabled", !browsing || s.lists.len() < 2);
        toggle(&id("recordingFields"), "disabled", s.busy);
        show("recordingNew", browsing && !s.busy);
        show("recordingEdit", browsing);
        show("recordingExport", linked && browsing);
        show("recordingSync", linked && browsing && p.yoto.is_some());
        show("recordingNameLabel", !saved || s.editing);
        input("recordingName").set_value(&p.name);
        let cover = id("recordingCover");
        cover.set_text_content(None);
        append(&cover, &recording_art(&p.id, p.cover.as_deref(), "jpeg"));
        let n = p.tracks.len();
        let total: Option<u64> = p.tracks.iter().map(|t| t.seconds.map(u64::from)).sum();
        let mut count = String::new();
        if saved && !s.editing {
            count = format!("{n} track{}", if n == 1 { "" } else { "s" });
            if let Some(seconds) = total {
                count.push_str(&format!(" · {}", time(seconds as f64)))
            }
        }
        text("recordingCount", &count);
        show("recordingChoose", !s.editing);
        class(&id("recordingChoose"), "is-primary", !adding);
        text(
            "recordingChooseLabel",
            if adding { "Add more" } else { "Add MP3s" },
        );
        show("recordingReview", adding);
        text(
            "recordingReview",
            if saved {
                "Append tracks"
            } else {
                "Review files"
            },
        );
        show(
            "recordingActions",
            adding || s.editing || (!saved && !s.lists.is_empty()),
        );
        show("recordingSave", adding || s.editing);
        text(
            "recordingSave",
            if s.editing {
                "Save changes"
            } else {
                "Add recordings"
            },
        );
        text(
            "recordingHelp",
            if adding {
                "Each MP3 can be up to 20 minutes and 32 MiB."
            } else if !saved {
                "Choose or drop MP3s here. Up to 20 minutes and 32 MiB each."
            } else if browsing && !linked {
                "Home streaming links are disabled on this server."
            } else {
                ""
            },
        );
        id("recordingDraft").set_text_content(None);
        for (i, d) in s.drafts.iter().enumerate() {
            editor(
                "recordingDraft",
                i,
                s.drafts.len(),
                n,
                &d.title,
                Some(&d.file.name()),
            );
        }
        let tracks = id("recordingTracks");
        tracks.set_text_content(None);
        tracks.set_class_name(if s.editing {
            "recording-editor"
        } else {
            "track-grid is-list"
        });
        if !adding {
            for (i, t) in p.tracks.iter().enumerate() {
                if s.editing {
                    editor("recordingTracks", i, n, 0, &t.title, None)
                } else {
                    track_row(i, t)
                }
            }
        }
    });
}
fn stage(files: FileList) {
    if STATE.with_borrow(|s| s.busy || s.editing) {
        return;
    }
    error("");
    let mut items: Vec<_> = (0..files.length()).filter_map(|i| files.get(i)).collect();
    if STATE.with_borrow(|s| s.current.tracks.len() + s.drafts.len() + items.len() > 100) {
        notify("A playlist holds up to 100 recordings.");
        return;
    }
    let options = js_sys::Object::new();
    let _ = js_sys::Reflect::set(&options, &"numeric".into(), &true.into());
    let locales = js_sys::Array::new();
    items.sort_by(|a, b| {
        js_sys::JsString::from(a.name())
            .locale_compare(&b.name(), &locales, &options)
            .cmp(&0)
    });
    STATE.with_borrow_mut(|s| {
        for file in items {
            let name = file.name();
            let stem = name
                .rsplit_once('.')
                .map_or(name.as_str(), |(stem, _)| stem)
                .replace('_', " ");
            let rest = stem.trim().trim_start_matches(|c: char| c.is_ascii_digit());
            let label = if rest.starts_with([' ', '.', '-', '–']) {
                rest.trim_start_matches([' ', '.', '-', '–'])
            } else {
                stem.trim()
            };
            let title = if label.is_empty() { stem.trim() } else { label }
                .chars()
                .take(120)
                .collect();
            s.drafts.push(Draft {
                file,
                title,
                key: random(16),
            });
        }
    });
    render();
}

fn url(t: &Track) -> String {
    format!(
        "{}{}",
        window().location().origin().unwrap_or_default(),
        t.path.as_deref().unwrap_or_default()
    )
}
fn export() {
    let contents = STATE.with_borrow(|s| {
        let mut out = String::from("#EXTM3U\n");
        for t in &s.current.tracks {
            out.push_str(&format!("#EXTINF:-1,{}\n{}\n", t.title, url(t)));
        }
        out
    });
    let a = el("a", "", "");
    attribute(
        &a,
        "href",
        &format!("data:audio/x-mpegurl;charset=utf-8,{}", encode(&contents)),
    );
    attribute(&a, "download", "recordings.m3u");
    a.unchecked_into::<HtmlElement>().click();
}
// One reusable, detached media element. Only a preview gesture assigns a source.
thread_local! {
    static PREVIEW: HtmlAudioElement = el("audio","","").unchecked_into();
}
fn preview_audio() -> HtmlAudioElement {
    PREVIEW.with(Clone::clone)
}
fn preview_state() {
    let audio = preview_audio();
    let Some(play) = query("#recordingTracks .is-current .track-card-preview") else {
        return;
    };
    let paused = audio.paused();
    if let Ok(Some(row)) = play.closest("li") {
        class(&row, "is-playing", !paused);
    }
    play.set_inner_html(if paused {
        crate::icons::PLAY
    } else {
        crate::icons::PAUSE
    });
    let label = if paused {
        play.get_attribute("data-preview").unwrap_or_default()
    } else {
        "Pause preview".into()
    };
    attribute(&play, "aria-label", &label);
    attribute(&play, "title", &label);
}
fn preview_position() {
    let audio = preview_audio();
    if !audio.is_connected() {
        return;
    }
    let seek = input("recordingSeek");
    let now = audio.current_time();
    let length = audio.duration();
    seek.set_disabled(!length.is_finite());
    if length.is_finite() {
        seek.set_max(&length.to_string());
        seek.set_value_as_number(now);
        attribute(
            &seek,
            "aria-valuetext",
            &format!("{} of {}", time(now), time(length)),
        );
    }
    text("recordingElapsed", &time(now));
}
fn preview(li: &Element, track: &Track) {
    let audio = preview_audio();
    if li.class_list().contains("is-current") {
        if !audio.paused() {
            let _ = audio.pause();
            return;
        }
    } else {
        leave();
        class(li, "is-current", true);
        let controls = el("div", "recording-seek tabular", "");
        controls.set_inner_html(r#"<span id="recordingElapsed">0:00</span><input id="recordingSeek" type="range" min="0" value="0" step="0.1" aria-label="Seek preview" disabled>"#);
        append(&controls, &audio);
        append(li, &controls);
        audio.set_src(&format!("/recording-preview/{}", encode(&track.id)));
    }
    player::stop();
    if let Ok(promise) = audio.play() {
        spawn_local(async move {
            if JsFuture::from(promise).await.is_err()
                && audio.is_connected()
                && audio.error().is_some()
            {
                leave();
                notify("Couldn’t preview this recording. Check your sign-in and try again.")
            }
        });
    }
}
fn commit(list: List) {
    STATE.with_borrow_mut(|s| {
        if let Some(item) = s.lists.iter_mut().find(|p| p.id == list.id) {
            *item = list.clone()
        } else {
            s.lists.push(list.clone())
        }
        s.previous = None;
        s.current = list;
        s.editing = false;
    });
}
async fn send_file(p: &List, d: &Draft) -> Result<List, String> {
    let name = d.file.name();
    if !name.to_ascii_lowercase().ends_with(".mp3")
        || d.file.size() == 0.
        || d.file.size() > 33554432.
    {
        return Err("Choose a nonempty .mp3 file up to 32 MiB.".into());
    }
    let body = FormData::new().unwrap();
    for (key, value) in [
        ("playlist", &p.id),
        ("name", &p.name),
        ("revision", &p.revision.to_string()),
        ("title", &d.title),
        ("request", &d.key),
    ] {
        body.append_with_str(key, value).unwrap();
    }
    body.append_with_blob_and_filename("audio", &d.file, &name)
        .map_err(|_| "Couldn’t read the file.")?;
    let r = api::upload("/api/recordings/audio", &body, PROGRESS, || {
        text("recordingStatus", "Checking MP3…")
    })
    .await
    .map_err(|_| "Couldn’t connect.")?;
    let raw = r.response_text().ok().flatten().unwrap_or_default();
    match r.status().unwrap_or_default() {
        200 | 201 => {
            serde_json::from_str(&raw).map_err(|_| "Check your sign-in and try again.".into())
        }
        413 => Err("This MP3 is too large.".into()),
        429 => Err(format!(
            "Try again in {} seconds.",
            r.get_response_header("Retry-After")
                .ok()
                .flatten()
                .unwrap_or_else(|| "a few".into())
        )),
        0 => Err("Connection lost. Retry when you’re back online.".into()),
        _ => {
            let response: serde_json::Value = serde_json::from_str(&raw).unwrap_or_default();
            Err(response["error"]["message"]
                .as_str()
                .unwrap_or(raw.trim())
                .chars()
                .take(180)
                .collect())
        }
    }
}
async fn upload() -> Result<(), String> {
    let count = STATE.with_borrow(|s| s.drafts.len());
    show(PROGRESS, true);
    for i in 0..count {
        let (list, draft) = STATE.with_borrow(|s| (s.current.clone(), s.drafts[0].clone()));
        text(
            "recordingStatus",
            &format!("Uploading {} of {count} · {}", i + 1, draft.title),
        );
        attr(PROGRESS, "value", "0");
        let list = send_file(&list, &draft)
            .await
            .map_err(|e| format!("{} · {e}", draft.file.name()))?;
        commit(list);
        STATE.with_borrow_mut(|s| s.drafts.remove(0));
        render();
    }
    Ok(())
}
async fn edit(rotate: Option<String>) -> Result<(), String> {
    let payload = STATE.with_borrow(|s| {
        let p = &s.current;
        let tracks: Vec<_> = p
            .tracks
            .iter()
            .map(|t| json!({"id":t.id,"title":t.title}))
            .collect();
        json!({"id":p.id,"revision":p.revision,"name":p.name,"tracks":tracks,"rotate":rotate})
    });
    let response = api::send("PATCH", API, payload)
        .await
        .map_err(|e| e.to_string())?;
    commit(serde_json::from_value(response).map_err(|_| "Couldn’t read saved playlist.")?);
    Ok(())
}
fn save(rotate: Option<String>) {
    let ready = STATE.with_borrow(|s| {
        !s.current.name.trim().is_empty()
            && s.current.tracks.iter().all(|t| !t.title.trim().is_empty())
            && s.drafts.iter().all(|d| !d.title.trim().is_empty())
    });
    if !ready {
        error("Enter a playlist name and a title for each recording.");
        return;
    }
    if STATE.with_borrow(|s| s.busy) {
        return;
    }
    error("");
    STATE.with_borrow_mut(|s| s.busy = true);
    toggle(&id("recordingFields"), "disabled", true);
    spawn_local(async move {
        let adding = STATE.with_borrow(|s| !s.drafts.is_empty());
        let resetting = rotate.is_some();
        let result = if adding {
            upload().await
        } else {
            edit(rotate).await
        };
        STATE.with_borrow_mut(|s| s.busy = false);
        show(PROGRESS, false);
        text("recordingStatus", "");
        render();
        match result {
            Ok(()) => notify(if resetting {
                "Old link revoked. Copy the new link to update your devices."
            } else {
                "Playlist saved."
            }),
            Err(e) if resetting => notify(&e),
            Err(e) => {
                error(&e);
                if adding {
                    text("recordingSave", "Retry upload")
                }
            }
        }
    });
}

fn action(li: Element, key: &str, i: usize) {
    error("");
    if matches!(key, "up" | "down" | "remove") {
        let next = STATE.with_borrow_mut(|s| {
            if key == "remove" {
                s.drafts.remove(i);
                return i.min(s.drafts.len().saturating_sub(1));
            }
            let j = if key == "up" { i - 1 } else { i + 1 };
            if s.editing {
                s.current.tracks.swap(i, j)
            } else {
                s.drafts.swap(i, j)
            }
            j
        });
        render();
        let row = format!("#recordingFields li[data-position='{next}']");
        let target = query(&format!("{row} [data-recording-action='{key}']:enabled"))
            .or_else(|| query(&format!("{row} button:enabled")))
            .unwrap_or_else(|| id("recordingChoose"));
        let _ = target.unchecked_ref::<HtmlElement>().focus();
        return;
    }
    if key == "more" {
        return;
    }
    let t = STATE.with_borrow(|s| s.current.tracks[i].clone());
    match key {
        "preview" => preview(&li, &t),
        "copy" => spawn_local(async move {
            let c = window().navigator().clipboard();
            if !c.is_undefined()
                && !c.is_null()
                && JsFuture::from(c.write_text(&url(&t))).await.is_ok()
            {
                notify("Private link copied.");
            } else {
                notify("Couldn’t copy the link. Allow clipboard access or export the playlist.")
            }
        }),
        "rotate"
            if window()
                .confirm_with_message(&format!(
                    "Revoke the link for “{}”? Existing devices and exports will need a new link.",
                    t.title
                ))
                .unwrap_or(false) =>
        {
            save(Some(t.id))
        }
        _ => {}
    }
}

pub fn init() {
    yoto::init();
    for event in ["pause", "play", "ended"] {
        on(&preview_audio(), event, |_| preview_state());
    }
    for event in ["timeupdate", "durationchange"] {
        on(&preview_audio(), event, |_| preview_position());
    }

    click("recordingRetry", |_| route());
    click("recordingNew", |_| {
        STATE.with_borrow_mut(|s| {
            s.previous = Some(s.current.id.clone());
            s.current = fresh()
        });
        error("");
        render();
        focus(&id("recordingName"));
    });
    click("recordingEdit", |_| {
        STATE.with_borrow_mut(|s| s.editing = true);
        error("");
        render()
    });
    click("recordingExport", |_| export());
    click("recordingCancel", |_| {
        STATE.with_borrow_mut(|s| {
            s.drafts.clear();
            s.editing = false;
            let previous = s.previous.take().unwrap_or_else(|| s.current.id.clone());
            if let Some(p) = s.lists.iter().find(|p| p.id == previous) {
                s.current = p.clone()
            }
        });
        error("");
        render();
    });
    click("recordingSave", |_| save(None));
    on(&select(), "change", |_| {
        let value = select().value();
        STATE.with_borrow_mut(|s| {
            if let Some(p) = s.lists.iter().find(|p| p.id == value) {
                s.previous = None;
                s.current = p.clone()
            }
        });
        error("");
        render();
    });
    on(&id("recordingName"), "input", |_| {
        STATE.with_borrow_mut(|s| s.current.name = input("recordingName").value())
    });
    click("recordingChoose", |_| input("recordingFiles").click());
    on(&id("recordingFiles"), "change", |_| {
        let picker = input("recordingFiles");
        if let Some(files) = picker.files() {
            stage(files)
        }
        picker.set_value("");
    });
    for name in ["dragover", "dragleave", "drop"] {
        on(&id("recordingDrop"), name, move |e| {
            e.prevent_default();
            class(&id("recordingDrop"), "is-over", name == "dragover");
            if name == "drop"
                && let Some(files) = e
                    .unchecked_ref::<DragEvent>()
                    .data_transfer()
                    .and_then(|d| d.files())
            {
                stage(files)
            }
        });
    }
    on(&id("recordingFields"), "input", |e| {
        let Some(li) = closest(&e, "li[data-position]") else {
            return;
        };
        let Some(i) = li
            .get_attribute("data-position")
            .and_then(|s| s.parse::<usize>().ok())
        else {
            return;
        };
        let Some(field) = closest(&e, "input") else {
            return;
        };
        if field.id() == "recordingSeek" {
            preview_audio().set_current_time(input("recordingSeek").value_as_number());
            return;
        }
        let value = field.unchecked_into::<HtmlInputElement>().value();
        for (key, label) in [
            ("up", "Move up"),
            ("down", "Move down"),
            ("remove", "Remove file"),
        ] {
            if let Ok(Some(b)) = li.query_selector(&format!("[data-recording-action='{key}']")) {
                let description = format!("{label} · {value}");
                attribute(&b, "aria-label", &description);
                attribute(&b, "title", &description);
            }
        }
        STATE.with_borrow_mut(|s| {
            if s.editing {
                s.current.tracks[i].title = value
            } else {
                s.drafts[i].title = value
            }
        });
    });
    on(&id("recordingFields"), "click", |e| {
        let Some(b) = closest(&e, "[data-recording-action]") else {
            return;
        };
        let Some(li) = closest(&e, "li[data-position]") else {
            return;
        };
        if let Some(i) = li
            .get_attribute("data-position")
            .and_then(|s| s.parse().ok())
        {
            action(
                li,
                &b.get_attribute("data-recording-action").unwrap_or_default(),
                i,
            );
        }
    });
}
