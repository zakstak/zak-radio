//! Recordings stay out of song state, local downloads and the station player.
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
}
#[derive(Clone, Deserialize)]
struct Track {
    id: String,
    title: String,
    path: Option<String>,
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
    if let Some(audio) = query("#recordingTracks audio") {
        let _ = audio.unchecked_ref::<HtmlAudioElement>().pause();
        audio.remove();
    }
}
pub fn route() {
    if STATE.with_borrow(|s| s.busy || s.editing || !s.drafts.is_empty()) {
        return;
    }
    show("recordingRetry", false);
    show("recordingFields", false);
    text("recordingLoadError", "");
    error("");
    STATE.with_borrow_mut(|s| s.busy = true);
    spawn_local(async {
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
                    s.current = lists
                        .iter()
                        .find(|p| p.id == s.current.id)
                        .or_else(|| lists.first())
                        .cloned()
                        .unwrap_or_else(fresh);
                    s.lists = lists;
                });
                render();
                show("recordingFields", true);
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

fn row(parent: &str, i: usize, label: &str, editable: bool, source: Option<&str>) -> Element {
    let li = el("li", "", "");
    attribute(&li, "data-position", &i.to_string());
    append(&li, &el("span", "", &(i + 1).to_string()));
    let content = el("div", "", "");
    if editable {
        let field = el("input", "", "");
        attribute(&field, "aria-label", &format!("Title {}", i + 1));
        attribute(&field, "maxlength", "120");
        field.unchecked_ref::<HtmlInputElement>().set_value(label);
        append(&content, &field);
        if let Some(name) = source {
            append(&content, &el("p", "recording-file", name));
        }
    } else {
        content.set_text_content(Some(label))
    }
    append(&li, &content);
    let tools = el("div", "recording-tools", "");
    append(&li, &tools);
    append(&id(parent), &li);
    tools
}
fn button(tools: &Element, action: &str, label: &str, disabled: bool) {
    let b = el("button", "button", label);
    attribute(&b, "data-recording-action", action);
    if action == "up" || action == "down" {
        attribute(&b, "aria-label", &format!("Move {action}"));
    }
    toggle(&b, "disabled", disabled);
    append(tools, &b);
}
fn arrows(tools: &Element, i: usize, len: usize) {
    button(tools, "up", "↑", i == 0);
    button(tools, "down", "↓", i + 1 == len);
}
fn render() {
    leave();
    STATE.with_borrow(|s| {
        let p = &s.current;
        let saved = p.revision > 0;
        let adding = !s.drafts.is_empty();
        let linked = p.tracks.first().is_some_and(|t| t.path.is_some());
        let picker = id("recordingList");
        picker.set_text_content(None);
        for list in s.lists.iter().chain((!saved).then_some(p)) {
            let option = el(
                "option",
                "",
                if list.revision == 0 {
                    "New playlist"
                } else {
                    &list.name
                },
            );
            attribute(&option, "value", &list.id);
            append(&picker, &option);
        }
        select().set_value(&p.id);
        show("recordingPicker", !s.lists.is_empty());
        toggle(
            &picker,
            "disabled",
            s.editing || adding || s.lists.is_empty(),
        );
        toggle(&id("recordingFields"), "disabled", s.busy);
        show("recordingNew", saved && !adding && !s.editing);
        show("recordingEdit", saved && !adding && !s.editing);
        show("recordingExport", linked && !s.editing && !adding);
        show("recordingNameLabel", !saved || s.editing);
        input("recordingName").set_value(&p.name);
        show("recordingDrop", !s.editing);
        show("recordingReview", adding);
        show("recordingActions", adding || s.editing);
        text(
            "recordingSave",
            if s.editing {
                "Save changes"
            } else {
                "Add recordings"
            },
        );
        show("recordingSaved", saved);
        text(
            "recordingCount",
            &format!(
                "{} recording{}",
                p.tracks.len(),
                if p.tracks.len() == 1 { "" } else { "s" }
            ),
        );
        text(
            "recordingSharing",
            if s.editing {
                "Move tracks or edit titles, then save."
            } else if linked {
                "Anyone on your home network with a link can play that file. Keep exports private."
            } else {
                "Home streaming links are disabled on this server."
            },
        );
        id("recordingDraft").set_text_content(None);
        for (i, d) in s.drafts.iter().enumerate() {
            let tools = row("recordingDraft", i, &d.title, true, Some(&d.file.name()));
            arrows(&tools, i, s.drafts.len());
            button(&tools, "remove", "Remove", false);
        }
        id("recordingTracks").set_text_content(None);
        for (i, t) in p.tracks.iter().enumerate() {
            let tools = row("recordingTracks", i, &t.title, s.editing, None);
            if s.editing {
                arrows(&tools, i, p.tracks.len())
            } else {
                button(&tools, "preview", "Preview", false);
                if linked {
                    button(&tools, "copy", "Copy link", false);
                    button(&tools, "rotate", "Reset link", adding);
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
        error("A playlist holds up to 100 recordings.");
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
fn preview(li: &Element, track: &Track) {
    leave();
    player::stop();
    let audio = el("audio", "", "").unchecked_into::<HtmlAudioElement>();
    audio.set_controls(true);
    audio.set_src(&format!("/recording-preview/{}", encode(&track.id)));
    append(li, &audio);
    if let Ok(promise) = audio.play() {
        spawn_local(async move {
            if JsFuture::from(promise).await.is_err() && audio.is_connected() {
                error("Couldn’t preview this recording. Check your sign-in and try again.")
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
        render();
        match result {
            Ok(()) => text(
                "recordingStatus",
                if resetting {
                    "Old link revoked. Copy the new link to update your devices."
                } else {
                    "Playlist saved."
                },
            ),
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
        STATE.with_borrow_mut(|s| {
            if key == "remove" {
                s.drafts.remove(i);
                return;
            }
            let j = if key == "up" { i - 1 } else { i + 1 };
            if s.editing {
                s.current.tracks.swap(i, j)
            } else {
                s.drafts.swap(i, j)
            }
        });
        render();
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
                error("Couldn’t copy the link. Allow clipboard access or export the playlist.")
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
    click("recordingRetry", |_| route());
    click("recordingNew", |_| {
        STATE.with_borrow_mut(|s| s.current = fresh());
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
            if let Some(p) = s.lists.iter().find(|p| p.id == s.current.id) {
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
        let value = field.unchecked_into::<HtmlInputElement>().value();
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
