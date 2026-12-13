//! Radio follows the station clock. A listener's choice to hear it is local.
//! Station revisions, catalog revisions and browser playback have independent lifetimes.
mod stream;
mod view;
use crate::player::Owner;
pub(crate) use view::{fallback, song_details};

use crate::{api, dom::*, library, lyrics, player, router};
use futures::lock::Mutex;
use gloo_timers::callback::{Interval, Timeout};
use serde_json::{Value, json};
use std::{cell::RefCell, collections::HashMap, rc::Rc};
use wasm_bindgen_futures::spawn_local;

#[derive(Default)]
struct Catalog {
    tracks: Vec<Value>,
    index: HashMap<String, usize>,
    revision: String,
    stats: u64,
    pending_stats: Option<Value>,
    generation: u64,
    failed: bool,
    loading: bool,
}
#[derive(Default)]
struct Radio {
    catalog: Catalog,
    stations: Vec<Value>,
    failed_stations: bool,
    selection: String,
    epoch: u64,
    station: Value,
    received_at: f64,
    clock_offset: Option<f64>,
    failure: Option<u16>,
    stream: Option<stream::Subscription>,
    last_event: Option<f64>,
    connected_at: f64,
    stream_failures: u32,
    listeners: Option<u64>,
    polling: bool,
    intent: Intent,
    recovery: Option<Timeout>,
    attempts: u32,
    creating: bool,
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Intent {
    #[default]
    Silent,
    Waiting,
    Listening,
    Stopped,
}
thread_local! {
    static STATE:RefCell<Radio>=RefCell::default();
    static COMMANDS:Rc<Mutex<()>>=Rc::default();
    static REACTIONS:Rc<Mutex<()>>=Rc::default();
}
fn read<T>(f: impl FnOnce(&Radio) -> T) -> T {
    STATE.with_borrow(f)
}
fn change<T>(f: impl FnOnce(&mut Radio) -> T) -> T {
    STATE.with_borrow_mut(f)
}
fn now() -> f64 {
    window().performance().unwrap().now() / 1000.
}
pub fn generation() -> u64 {
    read(|r| r.catalog.generation)
}
pub fn catalog_revision() -> String {
    read(|r| r.catalog.revision.clone())
}
pub fn count() -> usize {
    read(|r| r.catalog.tracks.len())
}
pub fn with_tracks<T>(f: impl FnOnce(&[Value]) -> T) -> T {
    read(|r| f(&r.catalog.tracks))
}
pub fn stations() -> Vec<Value> {
    read(|r| r.stations.clone())
}
pub fn station() -> Value {
    read(|r| r.station.clone())
}
pub fn connected() -> bool {
    window().navigator().on_line() && read(|r| r.failure.is_none_or(|e| e == 404))
}
pub fn catalog_failed() -> bool {
    read(|r| r.catalog.failed)
}
pub fn stations_failed() -> bool {
    read(|r| r.failed_stations)
}
pub fn token(key: &str) -> String {
    if key == "main" {
        String::new()
    } else {
        get(&format!("zak-radio-owner:{key}"))
    }
}
pub fn own(key: &str, secret: &str) {
    let name = format!("zak-radio-owner:{key}");
    if secret.is_empty() {
        remove(&name);
    } else {
        set(&name, secret);
    }
    change(|r| {
        if r.selection == key && !r.station.is_null() {
            r.station["can_control"] = Value::Bool(key == "main" || !secret.is_empty());
        }
    });
    if player::owner() == Owner::Radio {
        player::refresh_controls();
    }
}
fn selected() -> String {
    read(|r| r.selection.clone())
}
pub fn href() -> String {
    let key = selected();
    if key == "main" || key.is_empty() {
        "/".into()
    } else {
        format!("/?station={key}")
    }
}
pub fn track(key: &str) -> Option<Value> {
    read(|r| {
        r.catalog
            .index
            .get(key)
            .map(|&i| r.catalog.tracks[i].clone())
    })
}
pub fn layout() {
    view::layout();
}
pub fn current_id() -> String {
    read(|r| string(&r.station["track_id"]).to_owned())
}
fn current() -> Option<Value> {
    track(&current_id())
}
pub fn label() -> String {
    read(|r| {
        if r.selection == "main" {
            "All songs".to_owned()
        } else {
            r.station["station_name"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or("Temporary station")
                .to_owned()
        }
    })
}
pub fn control() -> bool {
    read(|r| r.station["can_control"] == true)
}
fn empty(s: &Value) -> bool {
    s["saved"] == true && number(&s["eligible"]) == 0.
}
pub fn can_skip() -> bool {
    connected()
        && control()
        && read(|r| {
            r.catalog.index.contains_key(string(&r.station["track_id"])) && !empty(&r.station)
        })
}
pub fn seekable() -> bool {
    control() && read(|r| r.station["saved"] != true)
}
pub fn live() -> bool {
    read(|r| r.station["playing"] == true)
}
pub fn hearing() -> bool {
    player::owner() == Owner::Radio && live() && read(|r| r.intent == Intent::Listening)
}
pub fn position() -> (f64, f64) {
    let (mut elapsed, duration) = read(|r| {
        let s = &r.station;
        let duration = r
            .catalog
            .index
            .get(string(&s["track_id"]))
            .map_or(0., |&i| number(&r.catalog.tracks[i]["duration"]));
        let offset = if s["playing"] == true {
            (now() - r.received_at).max(0.)
        } else {
            0.
        };
        (number(&s["position"]) + offset, duration)
    });
    if hearing() && !player::audio().paused() && !player::audio().ended() {
        elapsed = player::audio().current_time();
    }
    (elapsed.clamp(0., duration), duration)
}

pub async fn load_stations() {
    let result = api::get("/api/stations").await;
    change(|r| {
        if let Ok(mut v) = result
            && let Some(s) = v["stations"].as_array_mut()
        {
            r.stations = std::mem::take(s);
            r.failed_stations = false;
        } else {
            r.failed_stations = true;
        }
    });
    library::refresh();
    view::picker();
}
async fn catalog() {
    if change(|r| std::mem::replace(&mut r.catalog.loading, true)) {
        return;
    }
    let response = api::get("/api/tracks").await;
    change(|r| {
        let c = &mut r.catalog;
        c.loading = false;
        let changed = if let Ok(mut data) = response
            && let Some(tracks) = data["tracks"].as_array_mut()
            && !tracks.is_empty()
        {
            c.tracks = std::mem::take(tracks);
            c.index = c
                .tracks
                .iter()
                .enumerate()
                .map(|(i, t)| (string(&t["id"]).to_owned(), i))
                .collect();
            c.revision = string(&data["catalog_revision"]).to_owned();
            c.stats = data["track_stats_revision"].as_u64().unwrap_or_default();
            c.failed = false;
            true
        } else {
            let first_failure = c.tracks.is_empty() && !c.failed;
            c.failed = true;
            first_failure
        };
        // A vote received during a failed refresh can still change the cached songs.
        let replayed = c
            .pending_stats
            .take()
            .is_some_and(|snapshot| c.merge_stats(snapshot));
        if changed || replayed {
            c.generation += 1;
        }
    });
    render();
    sync();
}
pub async fn reload() {
    futures::join!(catalog(), load_stations());
    poll().await;
}
impl Catalog {
    // A complete stats snapshot may arrive while an older /api/tracks
    // response is in flight. Keep just the latest event to replay after it.
    fn merge_stats(&mut self, payload: Value) -> bool {
        let revision = payload["revision"].as_u64().unwrap_or_default();
        if revision <= self.stats {
            return false;
        }
        if self.loading {
            if self
                .pending_stats
                .as_ref()
                .is_none_or(|v| v["revision"].as_u64().unwrap_or_default() < revision)
            {
                self.pending_stats = Some(payload);
            }
            return false;
        }
        let Some(tracks) = payload["tracks"].as_array() else {
            return false;
        };
        for stat in tracks {
            let Some(&i) = self.index.get(string(&stat["track_id"])) else {
                continue;
            };
            for key in [
                "liked",
                "disliked",
                "like_count",
                "dislike_count",
                "skip_count",
            ] {
                self.tracks[i][key] = stat[key].clone();
            }
        }
        self.stats = revision;
        true
    }
}

fn stats(payload: Value, local_vote: bool) {
    // The stream may publish a count before our POST completes. Only the
    // POST confirms this listener's pressed state, even on the same revision.
    let updated = change(|r| {
        if !r.catalog.merge_stats(payload) && !local_vote {
            return false;
        }
        r.catalog.generation += 1;
        true
    });
    if updated {
        render();
    }
}
fn apply(mut snapshot: Value, sample: Option<f64>) {
    let key = selected();
    if snapshot["station_id"] != key {
        return;
    }
    let received = now();
    let server = number(&snapshot["server_time"]);
    let mut stale_catalog = false;
    snapshot["can_control"] = Value::Bool(key == "main" || !token(&key).is_empty());
    let accepted = change(|r| {
        let new = number(&snapshot["revision"]);
        let previous = number(&r.station["revision"]);
        if new < previous || new == previous && server <= number(&r.station["server_time"]) {
            return false;
        }
        if let Some(start) = sample {
            let offset = (start + received) / 2. - server;
            r.clock_offset = Some(
                r.clock_offset
                    .map_or(offset, |prior| prior * 0.75 + offset * 0.25),
            );
        }
        r.received_at = r.clock_offset.map_or(received, |offset| server + offset);
        stale_catalog =
            !r.catalog.loading && r.catalog.revision != string(&snapshot["catalog_revision"]);
        r.failure = None;
        if r.intent == Intent::Waiting && snapshot["playing"] == true {
            r.intent = Intent::Listening;
        }
        r.station = snapshot;
        true
    });
    if accepted {
        if stale_catalog {
            spawn_local(catalog());
        }
        render();
        sync();
    }
}
async fn poll() {
    if change(|r| std::mem::replace(&mut r.polling, true)) {
        return;
    }
    let start = now();
    let epoch = read(|r| r.epoch);
    let result = api::get(&format!("/api/station?station_id={}", selected())).await;
    if read(|r| r.epoch) != epoch {
        return;
    }
    change(|r| r.polling = false);
    match result {
        Ok(s) => apply(s, Some(start)),
        Err(e) => {
            if e.status == 429 {
                return;
            }
            change(|r| {
                r.failure = Some(e.status);
                if e.status == 404 {
                    r.station = Value::Null;
                }
            });
            render();
        }
    }
}
fn valid(key: &str) -> bool {
    key == "main"
        || matches!(key.len(), 12 | 32)
            && key
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}
fn choose(key: &str, history: bool) {
    if selected() == key {
        return;
    }
    let resume = hearing() || read(|r| r.intent == Intent::Waiting);
    change(|r| {
        r.selection = key.to_owned();
        r.epoch += 1;
        r.failure = None;
        r.polling = false;
        r.listeners = None;
        r.station = Value::Null;
        r.stream = None;
        r.stream_failures = 0;
        r.recovery = None;
        r.clock_offset = None;
        r.intent = if resume {
            Intent::Listening
        } else if r.intent == Intent::Stopped {
            Intent::Stopped
        } else {
            Intent::Silent
        };
    });
    if player::owner() == Owner::Radio {
        player::pause();
    }
    if let Ok(Some(s)) = window().session_storage() {
        let _ = s.set_item("zak-radio-station", key);
    }
    if history && router::path() == "/" {
        router::push(&href());
    }
    router::links();
    stream::connect();
    render();
}
pub fn open(key: &str) {
    change(|r| r.intent = Intent::Waiting);
    tune(key);
}
pub fn tune(key: &str) {
    if !valid(key) {
        notify("That station link isn’t valid.");
        return;
    }
    let same = selected() == key;
    let resume = hearing() || read(|r| r.intent == Intent::Waiting) || same;
    choose(key, true);
    let epoch = read(|r| r.epoch);
    spawn_local(async move {
        poll().await;
        if read(|r| r.epoch) == epoch && resume {
            listen();
        }
    });
}
pub fn route() {
    let key = router::param("station").unwrap_or_else(|| "main".into());
    if !valid(&key) {
        router::replace("/");
        choose("main", false);
        spawn_local(poll());
    } else if selected() != key {
        choose(&key, false);
        spawn_local(poll());
    }
    view::layout();
}
pub async fn temporary(track_id: &str) -> Result<(), api::Error> {
    if change(|r| std::mem::replace(&mut r.creating, true)) {
        return Err(api::Error {
            message: "A station is already being started.".into(),
            ..Default::default()
        });
    }
    let attempt = "zak-radio-create-attempt";
    let mut body = serde_json::from_str::<Value>(&get(attempt))
        .ok()
        .filter(|v| v["owner_token"].is_string() && v["idempotency_key"].is_string())
        .unwrap_or_else(|| json!({"idempotency_key":random(16),"owner_token":random(24)}));
    if body["track_id"].as_str().is_none() {
        body["track_id"] = json!(if track_id.is_empty() {
            current_id()
        } else {
            track_id.to_owned()
        });
    }
    set(attempt, &body.to_string());
    let response = api::send("POST", "/api/stations", body).await;
    change(|r| r.creating = false);
    if response.is_ok()
        || response
            .as_ref()
            .is_err_and(|e| (400..500).contains(&e.status))
    {
        remove(attempt);
    }
    let result = response?;
    let key = string(&result["station_id"]);
    own(key, string(&result["owner_token"]));
    choose(key, true);
    poll().await;
    if selected() == key {
        listen();
    }
    Ok(())
}
pub async fn command(mut body: Value) -> Result<(), api::Error> {
    let key = selected();
    let epoch = read(|r| r.epoch);
    let queue = COMMANDS.with(Clone::clone);
    let _turn = queue.lock().await;
    if read(|r| r.epoch) != epoch {
        return Ok(());
    }
    body["station_id"] = json!(key);
    body["owner_token"] = json!(token(&key));
    let start = now();
    let result = api::send("POST", "/api/control", body).await;
    if read(|r| r.epoch) != epoch {
        return Ok(());
    }
    match result {
        Ok(s) => {
            apply(s, Some(start));
            Ok(())
        }
        Err(e) => {
            if e.status == 403 {
                own(&key, "");
            }
            spawn_local(poll());
            Err(e)
        }
    }
}
fn request(body: Value) {
    spawn_local(async move {
        if let Err(e) = command(body).await {
            notify(&e.message);
        }
    });
}
pub fn reaction(key: &str) -> String {
    get(&format!("zak-reaction:{key}"))
}
pub fn react(track_id: &str, kind: &str) {
    let key = track_id.to_owned();
    let kind = kind.to_owned();
    spawn_local(async move {
        let queue = REACTIONS.with(Clone::clone);
        let _turn = queue.lock().await;
        let name = format!("zak-reaction:{key}");
        let current = reaction(&key);
        for (reaction, remove_vote) in [(&current, true), (&kind, false)] {
            if reaction.is_empty() || !remove_vote && kind == current {
                continue;
            }
            let body = json!({"track_id":key,"reaction":reaction,"remove":remove_vote});
            match api::send("POST", "/api/reaction", body).await {
                Ok(result) => {
                    if remove_vote {
                        remove(&name);
                    } else {
                        set(&name, &kind);
                    }
                    stats(result, true);
                }
                Err(_) => {
                    notify("Couldn’t save your reaction. Try again.");
                    return;
                }
            }
        }
    });
}

fn render() {
    view::render();
    router::chrome();
    library::refresh();
    if matches!(player::owner(), Owner::Radio | Owner::Library) {
        player::refresh_controls();
    }
}
pub fn released() {
    change(|r| {
        r.intent = Intent::Stopped;
        r.recovery = None;
    });
    view::listener();
}
pub fn interrupt() {
    if hearing() {
        change(|r| r.intent = Intent::Silent);
        view::listener();
    }
}
pub fn resumed() {
    if player::owner() == Owner::Radio && live() {
        change(|r| {
            r.intent = Intent::Listening;
            r.attempts = 0;
            r.recovery = None;
        });
        view::listener();
    }
}
pub fn recover() {
    if !hearing() {
        return;
    }
    change(|r| {
        if r.recovery.is_some() {
            return;
        }
        let wait = 500 << r.attempts.min(5);
        r.attempts += 1;
        r.recovery = Some(Timeout::new(wait, || {
            change(|r| r.recovery = None);
            if hearing() {
                spawn_local(async {
                    poll().await;
                    sync();
                });
            }
        }));
    });
}
pub fn sync() {
    let Some(track) = current() else { return };
    let owner = player::owner();
    let intent = read(|r| r.intent);
    // Let the local index settle before preloading audio on startup.
    // An explicit Play can still start immediately if storage is slow.
    if owner == Owner::Idle
        && intent == Intent::Silent
        && crate::downloads::storage() == crate::downloads::Storage::Loading
    {
        return;
    }
    if intent == Intent::Stopped
        || !matches!(owner, Owner::Radio | Owner::Idle) && intent != Intent::Listening
    {
        return;
    }
    let audio = player::audio();
    let src = media(&track);
    let changed = !player::has_source(Owner::Radio, &src);
    let s = station();
    let estimated = (number(&s["position"])
        + if live() {
            (now() - read(|r| r.received_at)).max(0.)
        } else {
            0.
        })
    .clamp(0., number(&track["duration"]));
    if changed || audio.error().is_some() {
        player::load(
            Owner::Radio,
            &src,
            &title(&track),
            &byline(&track),
            &cover(&track),
            estimated,
        );
    } else if (audio.current_time() - estimated).abs() > 1.25 {
        audio.set_current_time(estimated);
    }
    audio.set_loop(
        (s["repeat_one"] == true || hearing() && !connected()) && !player::download_removed(),
    );
    if !hearing() {
        if !audio.paused() || player::starting() {
            player::pause();
        }
        return;
    }
    if audio.paused() && !player::starting() && !audio.ended() {
        spawn_local(async {
            if hearing() && !player::starting() && !player::play().await {
                recover();
            }
        });
    }
}
pub fn listen() {
    if read(|r| r.station.is_null()) {
        notify("Radio isn’t available right now.");
        return;
    }
    if live() {
        change(|r| r.intent = Intent::Listening);
        sync();
    } else if control() {
        change(|r| r.intent = Intent::Listening);
        request(json!({"action":"play"}));
    } else {
        change(|r| r.intent = Intent::Waiting);
    }
    view::listener();
    player::render();
}
pub fn toggle() {
    if hearing() || read(|r| r.intent == Intent::Waiting) {
        change(|r| {
            r.intent = Intent::Silent;
            r.recovery = None;
        });
        if player::owner() == Owner::Radio {
            player::pause();
        }
        view::listener();
    } else {
        listen();
    }
}
pub fn shared() {
    request(json!({"action":if live(){"pause"}else{"play"}}));
}
pub fn seek(position: f64) {
    if seekable() {
        request(json!({"action":"seek","position":position}));
    }
}
pub fn skip() {
    let track = current_id();
    let position = position().0;
    let name = title(&current().unwrap_or_default());
    let key = selected();
    spawn_local(async move {
        if command(json!({"action":"next"})).await.is_err() {
            notify("The skip didn’t happen. Try again.");
            return;
        }
        if selected() != key {
            return;
        }
        notify_action(
            &format!("Skipped “{name}” for everyone."),
            "Undo",
            move || {
                if selected() != key {
                    return;
                }
                spawn_local(async move {
                    if command(json!({"action":"select","track_id":track}))
                        .await
                        .is_ok()
                        && selected() == key
                    {
                        seek(position);
                    }
                });
            },
        );
    });
}
pub fn init() {
    view::init();
    let session = window()
        .session_storage()
        .ok()
        .flatten()
        .and_then(|s| s.get_item("zak-radio-station").ok().flatten());
    let key = router::param("station")
        .or_else(|| (router::path() != "/").then_some(session).flatten())
        .unwrap_or_else(|| "main".into());
    if valid(&key) {
        choose(&key, false);
    } else {
        router::replace("/");
        choose("main", false);
        notify("That station link isn’t valid. Playing All songs.");
    }
    spawn_local(reload());
    on(&window(), "online", |_| {
        if catalog_failed() || stations_failed() {
            spawn_local(reload());
        } else {
            spawn_local(poll());
        }
    });
    on(&window(), "pageshow", |_| spawn_local(poll()));
    on(&document(), "visibilitychange", |_| spawn_local(poll()));
    on(&window(), "offline", |_| {
        if hearing() {
            player::audio().set_loop(true);
        }
        render();
    });
    Interval::new(500, || {
        if router::path() == "/" || id("lyricsSheet").has_attribute("open") {
            view::progress();
            lyrics::update();
        }
        if !hearing() && live() && player::owner() == Owner::Radio {
            player::tick();
        }
    })
    .forget();
    Interval::new(5000, || {
        if !window().navigator().on_line() {
            return;
        }
        if catalog_failed() {
            spawn_local(reload());
            return;
        }
        stream::maintain();
        if !document().hidden() && (!connected() || !stream::live()) {
            spawn_local(poll());
        }
    })
    .forget();
}
