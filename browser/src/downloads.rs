//! Private, device-local copies. The station catalog stays server-owned.
//! Blob URLs borrow disk-backed files, so neither startup nor playback copies
//! the MP3s into WebAssembly memory.
use crate::{dom::*, library, player, radio, router};
use serde_json::Value;
use std::{
    cell::RefCell,
    collections::{BTreeMap, HashSet},
    rc::Rc,
};
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::spawn_local;
use web_sys::{Blob, Element, Url};

#[wasm_bindgen(raw_module = "/static/downloads.js")]
extern "C" {
    type Record;
    #[wasm_bindgen(method, getter)]
    fn metadata(this: &Record) -> String;
    #[wasm_bindgen(method, getter)]
    fn audio(this: &Record) -> Blob;
    #[wasm_bindgen(method, getter)]
    fn cover(this: &Record) -> Option<Blob>;

    #[wasm_bindgen(catch, js_name = readDownloads)]
    async fn read() -> Result<js_sys::Array, JsValue>;
    #[wasm_bindgen(catch, js_name = saveDownload)]
    async fn save(metadata: &str, source: &str, artwork: &str) -> Result<Record, JsValue>;
    #[wasm_bindgen(catch, js_name = removeDownload)]
    async fn remove(id: &str) -> Result<(), JsValue>;
    #[wasm_bindgen(catch, js_name = prepareOffline)]
    async fn prepare_offline() -> Result<(), JsValue>;
}

pub struct Song {
    pub track: Value,
    pub audio: String,
    pub cover: Option<String>,
}

impl Song {
    fn open(record: Record) -> Option<Self> {
        let track: Value = serde_json::from_str(&record.metadata()).ok()?;
        let audio = record.audio();
        if string(&track["id"]).is_empty() || number(&track["audio_bytes"]) != audio.size() {
            return None;
        }
        Some(Self {
            track,
            audio: Url::create_object_url_with_blob(&audio).ok()?,
            cover: record
                .cover()
                .and_then(|b| Url::create_object_url_with_blob(&b).ok()),
        })
    }
}

// A player can finish the current song even after its download is removed.
impl Drop for Song {
    fn drop(&mut self) {
        let _ = Url::revoke_object_url(&self.audio);
        if let Some(url) = &self.cover {
            let _ = Url::revoke_object_url(url);
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Storage {
    #[default]
    Loading,
    Ready,
    Unavailable,
}

#[derive(Default)]
struct Downloads {
    songs: BTreeMap<String, Rc<Song>>,
    pending: HashSet<String>,
    storage: Storage,
}

thread_local! {
    static DOWNLOADS: RefCell<Downloads> = RefCell::default();
}

pub fn get(id: &str) -> Option<Rc<Song>> {
    DOWNLOADS.with_borrow(|d| d.songs.get(id).cloned())
}

pub fn storage() -> Storage {
    DOWNLOADS.with_borrow(|d| d.storage)
}

pub fn matching(track: &Value) -> Option<Rc<Song>> {
    get(string(&track["id"])).filter(|s| s.track["audio_sha256"] == track["audio_sha256"])
}

pub fn bind(button: &Element, track: &Value) {
    attribute(button, "data-download", string(&track["id"]));
    attribute(button, "data-digest", string(&track["audio_sha256"]));
    paint(button);
}

fn paint(button: &Element) {
    let Some(key) = button.get_attribute("data-download") else {
        return;
    };
    let digest = button.get_attribute("data-digest").unwrap_or_default();
    let (saved, pending) = DOWNLOADS.with_borrow(|d| {
        (
            d.songs
                .get(&key)
                .is_some_and(|s| s.track["audio_sha256"] == digest),
            d.pending.contains(&key),
        )
    });
    let (label, short) = match (saved, pending) {
        (true, true) => ("Removing…", "Removing…"),
        (true, false) => ("Remove download", "Remove"),
        (false, true) => ("Downloading…", "Saving…"),
        (false, false) => ("Download", "Download"),
    };
    toggle(
        button,
        "disabled",
        storage() == Storage::Loading || pending || !saved && !window().navigator().on_line(),
    );
    toggle(button, "data-downloaded", saved);
    attribute(button, "aria-label", label);
    attribute(button, "title", label);
    if let Ok(Some(span)) = button.query_selector("[data-download-label]") {
        let text = if button.has_attribute("data-lib") {
            label
        } else {
            short
        };
        if span.text_content().as_deref() != Some(text) {
            span.set_text_content(Some(text));
        }
    }
}

fn refresh() {
    for button in all("[data-download]") {
        paint(&button);
    }
    show(
        "radioDownloads",
        DOWNLOADS.with_borrow(|d| !d.songs.is_empty()),
    );
}

fn open_downloads() {
    router::navigate("/library?filter=downloaded");
}

fn change(key: String, digest: String) {
    let saved = get(&key).filter(|s| s.track["audio_sha256"] == digest);
    let track = saved
        .as_ref()
        .map(|s| s.track.clone())
        .or_else(|| radio::track(&key));
    let Some(track) = track.filter(|t| t["audio_sha256"] == digest) else {
        return;
    };
    if storage() == Storage::Unavailable {
        notify("Downloads need access to storage on this device.");
        return;
    }
    if !DOWNLOADS.with_borrow_mut(|d| d.pending.insert(key.clone())) {
        return;
    }
    refresh();
    spawn_local(async move {
        let name = title(&track);
        let mut offline = true;
        let result = if saved.is_some() {
            remove(&key).await.map(|_| None)
        } else {
            notify(&format!("Downloading “{name}”…"));
            let (shell, song) = futures::join!(prepare_offline(), async {
                save(&track.to_string(), &media(&track), &cover(&track)).await
            });
            offline = shell.is_ok();
            song.and_then(|record| Song::open(record).map(Some).ok_or(JsValue::NULL))
        };
        DOWNLOADS.with_borrow_mut(|d| d.pending.remove(&key));
        match result {
            Ok(Some(song)) => {
                DOWNLOADS.with_borrow_mut(|d| d.songs.insert(key.clone(), Rc::new(song)));
                let message = if offline {
                    format!("Downloaded “{name}” on this device.")
                } else {
                    format!("Downloaded “{name}”. Keep Zak Radio open to play offline.")
                };
                notify_action(&message, "Show downloads", open_downloads);
            }
            Ok(None) => {
                DOWNLOADS.with_borrow_mut(|d| d.songs.remove(&key));
                notify(&format!("Removed “{name}” from this device."));
            }
            Err(e) => {
                let message = if e
                    .dyn_ref::<web_sys::DomException>()
                    .is_some_and(|e| e.name() == "QuotaExceededError")
                {
                    "Storage is full. Remove a download or free up space on this device."
                } else if saved.is_some() {
                    "Couldn’t remove this download."
                } else {
                    "Couldn’t download this song. Check your connection and available storage."
                };
                notify_action(message, "Try again", move || change(key, digest));
                refresh();
                return;
            }
        }
        refresh();
        library::download_changed(&key);
        player::render();
    });
}

pub fn init() {
    on(&document(), "click", |e| {
        if let Some(button) = closest(&e, "[data-download]:enabled") {
            change(
                button.get_attribute("data-download").unwrap_or_default(),
                button.get_attribute("data-digest").unwrap_or_default(),
            );
        }
    });
    for event in ["online", "offline"] {
        on(&window(), event, |_| refresh());
    }
    spawn_local(async {
        let result = read().await;
        DOWNLOADS.with_borrow_mut(|d| {
            if let Ok(records) = result {
                d.storage = Storage::Ready;
                for record in records {
                    if let Some(song) = Song::open(record.unchecked_into()) {
                        d.songs
                            .insert(string(&song.track["id"]).to_owned(), Rc::new(song));
                    }
                }
            } else {
                d.storage = Storage::Unavailable;
            }
        });
        refresh();
        let tracks = DOWNLOADS.with_borrow(|d| d.songs.values().map(|s| s.track.clone()).collect());
        library::load_downloads(tracks);
        radio::sync();
    });
}
