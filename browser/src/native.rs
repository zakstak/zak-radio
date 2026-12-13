//! Optional playback controls for the Zak Radio Android app and the browser
//! Media Session API. The shared HTML audio element always plays the audio.
use crate::player::Owner;
use crate::{dom::*, library, player, radio, reader};
use futures::{
    channel::oneshot,
    future::{Either, select},
};
use gloo_timers::future::TimeoutFuture;
use js_sys::{Array, Function, JSON, Reflect};
use serde_json::{Value, json};
use std::{cell::RefCell, collections::HashMap};
use wasm_bindgen::{JsCast, JsValue, closure::Closure};

type MediaAction = (&'static str, Closure<dyn FnMut(JsValue)>);
const SCHEMA: &str = "zakstak.native.v1";
#[derive(Default)]
struct Bridge {
    capabilities: Option<Value>,
    pending: HashMap<String, oneshot::Sender<bool>>,
    last: String,
    artwork: Option<(String, JsValue)>,
    actions: Vec<MediaAction>,
}
thread_local! {static BRIDGE:RefCell<Bridge>=RefCell::default();}
fn field(object: &JsValue, key: &str) -> Option<JsValue> {
    Reflect::get(object, &key.into())
        .ok()
        .filter(|v| !v.is_undefined() && !v.is_null())
}
fn bridge() -> Option<JsValue> {
    field(window().as_ref(), "ZakstakNativeBridge")
}
fn session() -> Option<JsValue> {
    field(window().navigator().as_ref(), "mediaSession")
}
fn send(raw: &str) -> bool {
    let Some(host) = bridge() else { return false };
    let Some(send) = field(&host, "postMessage").and_then(|m| m.dyn_into::<Function>().ok()) else {
        return false;
    };
    send.call1(&host, &raw.into()).is_ok()
}
fn clip(value: &str, fallback: &str, n: usize) -> String {
    let value = if value.is_empty() { fallback } else { value };
    value.chars().take(n).collect()
}

pub async fn prepare(title: &str, current: impl Fn() -> bool) -> bool {
    if bridge().is_none() {
        return true;
    }
    for _ in 0..20 {
        if BRIDGE.with_borrow(|b| b.capabilities.is_some()) {
            break;
        }
        TimeoutFuture::new(50).await;
    }
    let required = BRIDGE.with_borrow_mut(|b| {
        b.capabilities.get_or_insert(Value::Null)["foregroundMediaPreparation"] == true
    });
    if !current() {
        return false;
    }
    if !required {
        return true;
    }
    let id = format!("radio-media-{}", random(8));
    let (tx, rx) = oneshot::channel();
    BRIDGE.with_borrow_mut(|b| {
        b.last.clear();
        b.pending.insert(id.clone(), tx);
    });
    let request = json!({"schema":SCHEMA,"type":"media.prepare","requestId":id,"title":clip(title,"Zak Radio",120),"subtitle":"Zak Radio"});
    let ready = send(&request.to_string())
        && matches!(
            select(rx, TimeoutFuture::new(5500)).await,
            Either::Left((Ok(true), _))
        );
    BRIDGE.with_borrow_mut(|b| b.pending.remove(&id));
    ready
}
pub fn report(state: &str, title: &str, subtitle: &str) {
    if let Some(s) = session() {
        let playback = match state {
            "playing" => "playing",
            "none" => "none",
            _ => "paused",
        };
        let _ = Reflect::set(&s, &"playbackState".into(), &playback.into());
    }
    if bridge().is_none() {
        return;
    }
    let buffering = BRIDGE.with_borrow(|b| {
        b.capabilities
            .as_ref()
            .is_some_and(|v| v["mediaBuffering"] == true)
    });
    let state = if !buffering && state == "buffering" {
        "paused"
    } else {
        state
    };
    let raw = json!({
        "schema": SCHEMA,
        "type": "media",
        "state": state,
        "title": clip(title, "Zak Radio", 120),
        "subtitle": clip(subtitle, "Zakstak", 160),
        "canSkipNext": matches!(state, "playing" | "paused") && can_skip_next(player::owner()),
    })
    .to_string();
    if BRIDGE.with_borrow(|b| b.last != raw) && send(&raw) {
        BRIDGE.with_borrow_mut(|b| b.last = raw);
    }
}

pub fn clear() {
    if let Some(session) = session() {
        let _ = Reflect::set(&session, &"metadata".into(), &JsValue::NULL);
        clear_position(&session);
    }
    actions();
}
fn clear_position(session: &JsValue) {
    if let Some(clear) =
        field(session, "setPositionState").and_then(|v| v.dyn_into::<Function>().ok())
    {
        let _ = clear.call0(session);
    }
}
pub fn metadata(title: &str, artist: &str, cover: &str) {
    let Some(session) = session() else { return };
    let Some(constructor) =
        field(window().as_ref(), "MediaMetadata").and_then(|v| v.dyn_into::<Function>().ok())
    else {
        return;
    };
    let artwork = BRIDGE.with_borrow(|b| {
        b.artwork
            .as_ref()
            .filter(|(url, _)| url == cover)
            .map(|(_, images)| images.clone())
    });
    let album = if player::owner() == Owner::Radio {
        format!("Zak Radio · {}", radio::label())
    } else {
        "Zak Radio".into()
    };
    let metadata = json!({"title":title,"artist":artist,"album":album,"artwork":[
        {"src":"/static/radio-braille.svg", "sizes":"any", "type":"image/svg+xml"}
    ]});
    let Ok(object) = JSON::parse(&metadata.to_string()) else {
        return;
    };
    if let Some(images) = artwork {
        let _ = Reflect::set(&object, &"artwork".into(), &images);
    }
    if let Ok(data) = Reflect::construct(&constructor, &Array::of1(&object)) {
        let _ = Reflect::set(&session, &"metadata".into(), &data);
    }
    clear_position(&session);
    actions();
}
pub fn position(at: f64, duration: f64, rate: f64) {
    if duration <= 0. || !duration.is_finite() || !at.is_finite() {
        return;
    }
    let Some(session) = session() else { return };
    let Some(set) = field(&session, "setPositionState").and_then(|v| v.dyn_into::<Function>().ok())
    else {
        return;
    };
    let state = js_sys::Object::new();
    for (key, value) in [
        ("duration", duration),
        ("position", at.clamp(0., duration)),
        ("playbackRate", rate),
    ] {
        let _ = Reflect::set(&state, &key.into(), &value.into());
    }
    let _ = set.call1(&session, &state);
}
fn can_skip_next(owner: Owner) -> bool {
    match owner {
        Owner::Idle => false,
        Owner::Radio => radio::can_skip(),
        Owner::Library => library::can_step(),
        Owner::Reader => reader::has_next_segment(),
    }
}

pub fn actions() {
    let Some(session) = session() else { return };
    let Some(set) = field(&session, "setActionHandler").and_then(|v| v.dyn_into::<Function>().ok())
    else {
        return;
    };
    let owner = player::owner();
    BRIDGE.with_borrow(|b| {
        for (action, callback) in &b.actions {
            let enabled = match *action {
                "nexttrack" => can_skip_next(owner),
                "previoustrack" | "seekbackward" | "seekforward" | "seekto" => {
                    owner == Owner::Reader
                        || owner == Owner::Library
                        || owner == Owner::Radio && radio::seekable()
                }
                _ => true,
            };
            let none = JsValue::NULL;
            let _ = set.call2(
                &session,
                &(*action).into(),
                if enabled { callback.as_ref() } else { &none },
            );
        }
    });
}
fn command(action: &str, data: &JsValue) {
    let owner = player::owner();
    let amount = field(data, "seekOffset")
        .and_then(|v| v.as_f64())
        .unwrap_or(10.);
    match action {
        "play" if owner == Owner::Reader && player::audio().paused() => reader::play_pause(),
        "play" if owner == Owner::Library => wasm_bindgen_futures::spawn_local(async {
            player::play().await;
        }),
        "play" if matches!(owner, Owner::Radio | Owner::Idle) && radio::live() => radio::listen(),
        "pause" => {
            radio::interrupt();
            player::pause();
        }
        "stop" => player::stop(),
        // The station, filter or active narration can change after Android
        // draws the button. Recheck permission against the current owner.
        "nexttrack" if !can_skip_next(owner) => {}
        "nexttrack" if owner == Owner::Reader => reader::next(),
        "previoustrack" if owner == Owner::Reader => reader::previous(),
        "nexttrack" if owner == Owner::Library => library::step(1),
        "previoustrack" if owner == Owner::Library => library::step(-1),
        "nexttrack" if owner == Owner::Radio => radio::skip(),
        "previoustrack" if owner == Owner::Radio && radio::seekable() => {
            id("prev").unchecked_ref::<web_sys::HtmlElement>().click()
        }
        "seekbackward" => player::seek_by(-amount),
        "seekforward" => player::seek_by(amount),
        "seekto" => {
            if let Some(t) = field(data, "seekTime").and_then(|v| v.as_f64()) {
                player::seek(t);
            }
        }
        _ => {}
    }
}
fn receive(event: JsValue) {
    let Some(raw) = field(&event, "data").and_then(|x| x.as_string()) else {
        return;
    };
    let Ok(v) = serde_json::from_str::<Value>(&raw) else {
        return;
    };
    if v["schema"] != SCHEMA {
        return;
    }
    match string(&v["type"]) {
        "capabilities" => BRIDGE.with_borrow_mut(|b| b.capabilities = Some(v)),
        "media.ready" => {
            if let Some(reply) =
                BRIDGE.with_borrow_mut(|b| b.pending.remove(string(&v["requestId"])))
            {
                let _ = reply.send(v["ready"] == true);
            }
        }
        _ => {}
    }
}
pub fn init() {
    if let Some(host) = bridge() {
        let listener = Closure::<dyn FnMut(JsValue)>::new(receive);
        if Reflect::set(&host, &"onmessage".into(), listener.as_ref()).is_ok() {
            listener.forget();
        }
        send(&json!({"schema":SCHEMA,"type":"hello","product":"zak-radio"}).to_string());
    }
    on(&window(), "zakstak-native-media-command", |e| {
        let detail = e.unchecked_into::<web_sys::CustomEvent>().detail();
        if let Some(name) = field(&detail, "command").and_then(|v| v.as_string())
            && matches!(name.as_str(), "play" | "pause" | "stop" | "nexttrack")
        {
            command(&name, &detail);
        }
    });
    if session().is_some() {
        for name in [
            "play",
            "pause",
            "stop",
            "nexttrack",
            "previoustrack",
            "seekforward",
            "seekbackward",
            "seekto",
        ] {
            let callback = Closure::new(move |data: JsValue| command(name, &data));
            BRIDGE.with_borrow_mut(|b| b.actions.push((name, callback)));
        }
        actions();
    }
}

// Media Session chooses a square image for each lock-screen surface. Cache
// only the current cover and ignore late image loads after an owner switch.
pub fn artwork(url: String, image: &web_sys::HtmlImageElement) {
    let Some(session) = session() else { return };
    let Some(images) = crate::covers::squares(image) else {
        return;
    };
    let Ok(images) = JSON::parse(&images.to_string()) else {
        return;
    };
    if player::has_cover(&url)
        && let Some(data) = field(&session, "metadata")
    {
        let _ = Reflect::set(&data, &"artwork".into(), &images);
    }
    BRIDGE.with_borrow_mut(|b| b.artwork = Some((url, images)));
}
