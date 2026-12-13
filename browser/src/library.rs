//! Library shares the live catalogue and the single audio element with Radio.
//! Only browsing preferences, the search index and open sheets belong here.

mod cards;
mod editor;
mod forms;
mod keys;
mod stations;
mod upload;

use crate::dom::{
    append, artwork, attr, attribute as put, byline, class, click, closest as target, cover,
    document, el, focus, get, group, id, media, notify, notify_action, number, on, random, set,
    show, string as s, style, text, time, title, toggle as flag, window,
};
use crate::player::Owner;
use crate::{api, downloads, player, radio, router};
use gloo_timers::callback::Timeout;
use radio_shared::{mp3, search};
use search::{Match, Query, SearchEntry};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::HashMap;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::{JsFuture, spawn_local};
use web_sys::{Element, Event, HtmlElement, HtmlInputElement, HtmlSelectElement, KeyboardEvent};

pub use editor::{edit_station, new_list};
pub use stations::{add_to_station, new_station};

const PAGE: usize = 60;
const SORT_KEY: &str = "zak-library-sort";
const VIEW_KEY: &str = "zak-library-view";
const COMPACT: &str = "(max-width: 640px), (max-height: 500px)";
const SORTS: [&str; 6] = ["match", "newest", "archive", "title", "duration", "played"];
const FILTERS: [&str; 6] = ["all", "downloaded", "liked", "mine", "covers", "recent"];

fn label(filter: &str) -> &'static str {
    match filter {
        "liked" => "Liked by listeners",
        "mine" => "Your likes",
        "downloaded" => "Downloaded",
        "covers" => "Songs with original cover art",
        "recent" => "Recently added",
        _ => "Every song",
    }
}

fn plural(n: usize, word: &str) -> String {
    if n == 1 {
        format!("1 {word}")
    } else {
        format!("{n} {word}s")
    }
}

fn array(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}

fn input(name: &str) -> HtmlInputElement {
    id(name).unchecked_into()
}
fn select(name: &str) -> HtmlSelectElement {
    id(name).unchecked_into()
}
fn first(parent: &Element, selector: &str) -> Option<Element> {
    parent.query_selector(selector).ok().flatten()
}
fn focus_first(parent: &Element, selector: &str) {
    if let Some(e) = first(parent, selector) {
        focus(&e);
    }
}
fn all(parent: &Element, selector: &str) -> Vec<Element> {
    let Ok(nodes) = parent.query_selector_all(selector) else {
        return vec![];
    };
    (0..nodes.length())
        .filter_map(|i| nodes.get(i)?.dyn_into().ok())
        .collect()
}
fn prop(e: &Element, key: &str) -> String {
    e.get_attribute(key).unwrap_or_default()
}
fn clear(parent: &Element) {
    parent.set_text_content(None);
}
fn button(label: &str, style: &str, action: &str) -> Element {
    let node = el("button", style, label);
    put(&node, "type", "button");
    put(&node, "data-lib", action);
    node
}
fn is_open(name: &str) -> bool {
    id(name).has_attribute("open")
}
fn matches(query: &str) -> bool {
    window()
        .match_media(query)
        .ok()
        .flatten()
        .is_some_and(|m| m.matches())
}
fn active() -> bool {
    window()
        .location()
        .pathname()
        .is_ok_and(|p| p.starts_with("/library"))
}
fn origin() -> String {
    window().location().origin().unwrap_or_default()
}

async fn copy(value: &str) -> bool {
    let clipboard = window().navigator().clipboard();
    !clipboard.is_undefined()
        && !clipboard.is_null()
        && JsFuture::from(clipboard.write_text(value)).await.is_ok()
}

fn problem(error: &api::Error) -> String {
    match error.status {
        0 if !window().navigator().on_line() => {
            "You’re offline. Check Wi-Fi or mobile data, then try again.".into()
        }
        0 => "Can’t reach Zak Radio. Try again in a moment.".into(),
        401 => "You’re signed out. Sign in again in a new tab, then try again.".into(),
        403 => "This device can’t edit this station anymore.".into(),
        404 => "This station isn’t available anymore.".into(),
        429 => {
            let wait = match error.retry_after {
                0 => "in a moment".into(),
                n @ 1..90 => format!("in {}", plural(n as usize, "second")),
                n => format!("in about {}", plural((n as usize + 30) / 60, "minute")),
            };
            format!("Too many changes right now. Try again {wait}.")
        }
        400 | 409 => {
            "Zak Radio couldn’t accept that change. Check the details and try again.".into()
        }
        _ => "Zak Radio is having trouble. Try again in a moment.".into(),
    }
}

struct Entry {
    track: Value,
    title: String,
    group: String,
    date: i64,
    index: SearchEntry,
}
impl Entry {
    fn new(track: Value) -> Self {
        let title = title(&track);
        let group = group(&track);
        let raw = s(&track["title"]);
        let searchable = if title == raw {
            title.clone()
        } else {
            format!("{title} {raw}")
        };
        let date = js_sys::Date::parse(s(&track["created_at"])) as i64;
        let index = SearchEntry::new([
            &searchable,
            s(&track["artist"]),
            s(&track["group"]),
            s(&track["source"]),
            s(&track["summary"]),
            s(&track["search_text"]),
        ]);
        Self {
            track,
            title,
            group,
            date,
            index,
        }
    }
    fn id(&self) -> &str {
        s(&self.track["id"])
    }
}

#[derive(Default)]
struct Browse {
    query: String,
    group: String,
    artist: String,
    filter: String,
    view: String,
    sort: String,
}

impl Browse {
    fn from_url() -> Self {
        let search = window().location().search().unwrap_or_default();
        let params = web_sys::UrlSearchParams::new_with_str(&search).ok();
        let default_sort = if search.is_empty() {
            get(SORT_KEY)
        } else {
            "match".into()
        };
        let param = |key: &str| params.as_ref().and_then(|p| p.get(key)).unwrap_or_default();
        let filter = param("filter");
        let sort = param("sort");
        let view = param("view");
        let stored = get(VIEW_KEY);
        Self {
            query: param("q").chars().take(160).collect(),
            group: param("group").chars().take(120).collect(),
            artist: param("artist").chars().take(160).collect(),
            filter: if FILTERS.contains(&filter.as_str()) {
                filter
            } else if !window().navigator().on_line() {
                "downloaded".into()
            } else {
                "all".into()
            },
            sort: [sort.as_str(), &default_sort]
                .into_iter()
                .find(|v| SORTS.contains(v))
                .unwrap_or("match")
                .into(),
            view: [view.as_str(), &stored]
                .into_iter()
                .find(|v| matches!(*v, "grid" | "list"))
                .unwrap_or_else(|| default_view())
                .into(),
        }
    }
    fn url(&self) -> String {
        let location = window().location();
        let here = location.pathname().is_ok_and(|p| p == "/library");
        let search = if here {
            location.search().unwrap_or_default()
        } else {
            String::new()
        };
        let Ok(params) = web_sys::UrlSearchParams::new_with_str(&search) else {
            return "/library".into();
        };
        let values = [
            ("q", self.query.trim(), ""),
            ("filter", &self.filter, "all"),
            ("sort", &self.sort, "match"),
            ("view", &self.view, default_view()),
            ("group", &self.group, ""),
            ("artist", &self.artist, ""),
        ];
        for (k, v, fallback) in values {
            params.delete(k);
            if !v.is_empty() && v != fallback {
                params.append(k, v);
            }
        }
        let mut url = "/library".to_owned();
        let query = String::from(params.to_string());
        if !query.is_empty() {
            url.push('?');
            url.push_str(&query);
        }
        if here {
            url.push_str(&location.hash().unwrap_or_default());
        }
        url
    }
    fn heading(&self, searching: bool) -> String {
        if searching {
            return format!("Results for “{}”", self.query.trim());
        }
        if !self.artist.is_empty() {
            return format!("Songs by {}", self.artist);
        }
        if self.group.is_empty() {
            return label(&self.filter).into();
        }
        if self.filter == "all" {
            self.group.clone()
        } else {
            format!("{} in {}", label(&self.filter), self.group)
        }
    }
}

fn default_view() -> &'static str {
    if matches(COMPACT) { "list" } else { "grid" }
}

#[derive(Default)]
struct Results {
    query: Query,
    hits: Vec<(usize, Match)>,
    fuzzy: bool,
}

impl Results {
    fn find(entries: &[Entry], p: &Browse) -> Self {
        let newest = entries.iter().map(|e| e.date).max().unwrap_or_default();
        let artist = search::fold(&p.artist);
        let query = Query::new(&p.query);
        let pool: Vec<_> = entries
            .iter()
            .enumerate()
            .filter(|(_, e)| {
                if (!p.group.is_empty() && p.group != e.group)
                    || (!artist.is_empty() && search::fold(s(&e.track["artist"])) != artist)
                {
                    return false;
                }
                match p.filter.as_str() {
                    "liked" => e.track["liked"] == true,
                    "mine" => radio::reaction(e.id()) == "like",
                    "covers" => e.track["has_cover"] == true,
                    "recent" => newest > 0 && e.date > 0 && e.date >= newest - 180 * 86_400_000,
                    _ => true,
                }
            })
            .collect();
        let collect = |fuzzy| {
            pool.iter()
                .filter_map(|&(i, e)| e.index.score(&query, fuzzy).map(|m| (i, m)))
                .collect::<Vec<_>>()
        };
        let mut hits = collect(false);
        let fuzzy = hits.is_empty() && !query.terms.is_empty();
        if fuzzy {
            hits = collect(true);
        }
        Self { query, hits, fuzzy }
    }
    fn sort(&mut self, entries: &[Entry], sort: &str) {
        use std::cmp::Reverse;
        match sort {
            "archive" => self
                .hits
                .sort_by_key(|&(i, _)| (entries[i].date == 0, entries[i].date)),
            "title" => {
                use js_sys::Intl::{Collator, CollatorOptions, CollatorSensitivity};
                use wasm_bindgen::JsValue;
                let options = CollatorOptions::new();
                options.set_numeric(true);
                options.set_sensitivity(CollatorSensitivity::Base);
                let compare = Collator::new(&js_sys::Array::new(), &options).compare();
                let titles: Vec<_> = entries
                    .iter()
                    .map(|e| JsValue::from_str(&e.title))
                    .collect();
                self.hits.sort_by(|(a, _), (b, _)| {
                    compare
                        .call2(&JsValue::UNDEFINED, &titles[*a], &titles[*b])
                        .ok()
                        .and_then(|v| v.as_f64())
                        .map_or_else(
                            || entries[*a].title.cmp(&entries[*b].title),
                            |v| v.total_cmp(&0.),
                        )
                });
            }
            "duration" | "played" => {
                let key = if sort == "duration" {
                    "duration"
                } else {
                    "play_count"
                };
                self.hits.sort_by(|(i, _), (j, _)| {
                    number(&entries[*j].track[key]).total_cmp(&number(&entries[*i].track[key]))
                });
            }
            "match" if !self.query.terms.is_empty() => {
                self.hits.sort_by_key(|(_, m)| Reverse(m.score))
            }
            _ => self.hits.sort_by_key(|&(i, _)| Reverse(entries[i].date)),
        }
    }
    fn count(&self) -> String {
        let n = self.hits.len();
        if self.fuzzy && n > 0 {
            if n == 1 {
                "1 close match".into()
            } else {
                format!("{n} close matches")
            }
        } else {
            plural(n, "song")
        }
    }
}

#[derive(Default)]
struct Library {
    generation: Option<u64>,
    revision: String,
    entries: Vec<Entry>,
    downloaded: Vec<Entry>,
    indices: HashMap<String, usize>,
    page: Browse,
    results: Results,
    limit: usize,
    current: String,
    interrupted: bool,
    debounce: Option<Timeout>,
    announcement: Option<Timeout>,
}

impl Library {
    fn sync(&mut self) -> bool {
        let generation = radio::generation();
        if self.generation == Some(generation) {
            return false;
        }
        self.generation = Some(generation);
        let revision = radio::catalog_revision();
        radio::with_tracks(|tracks| {
            if !revision.is_empty()
                && self.revision == revision
                && self.entries.len() == tracks.len()
            {
                for (entry, track) in self.entries.iter_mut().zip(tracks) {
                    for key in [
                        "liked",
                        "disliked",
                        "like_count",
                        "dislike_count",
                        "skip_count",
                        "play_count",
                    ] {
                        if entry.track[key] != track[key] {
                            entry.track[key] = track[key].clone();
                        }
                    }
                }
            } else {
                // Indices always refer to the generation they were built for.
                self.revision = revision;
                self.results = Results::default();
                self.entries = tracks.iter().cloned().map(Entry::new).collect();
                self.indices = self
                    .entries
                    .iter()
                    .enumerate()
                    .map(|(i, e)| (e.id().into(), i))
                    .collect();
            }
        });
        true
    }
    fn track(&self, id: &str) -> Option<&Entry> {
        self.entries.get(*self.indices.get(id)?)
    }
    // Keep private copies separate from the server index used by station
    // editors. Downloads remain playable even if the catalog changes.
    fn browsing_downloads(&self) -> bool {
        self.page.filter == "downloaded" || self.entries.is_empty()
    }
    fn songs(&self) -> &[Entry] {
        if self.browsing_downloads() {
            &self.downloaded
        } else {
            &self.entries
        }
    }
    fn search(&mut self) {
        let mut results = Results::find(self.songs(), &self.page);
        results.sort(self.songs(), &self.page.sort);
        self.results = results;
    }
}

thread_local! {
    static LIBRARY:RefCell<Library>=RefCell::default();
}

fn lookup(track_id: &str) -> Option<Value> {
    if LIBRARY.with_borrow(|lib| lib.page.filter == "downloaded")
        && let Some(saved) = downloads::get(track_id)
    {
        return Some(saved.track.clone());
    }
    radio::track(track_id).or_else(|| downloads::get(track_id).map(|s| s.track.clone()))
}

pub fn load_downloads(tracks: Vec<Value>) {
    LIBRARY.with_borrow_mut(|lib| {
        lib.downloaded = tracks.into_iter().map(Entry::new).collect();
    });
    downloads_changed();
}

pub fn download_changed(key: &str) {
    // An open Save MP3 link may point at a revoked blob.
    if first(&id("libraryTrackMenu"), "[data-download]")
        .is_some_and(|item| prop(&item, "data-download") == key)
    {
        cards::close_menu(true);
    }
    // Keep the same order as the initial load and index only the new song.
    LIBRARY.with_borrow_mut(|lib| {
        let songs = &mut lib.downloaded;
        let index = songs.partition_point(|entry| entry.id() < key);
        if songs.get(index).is_some_and(|entry| entry.id() == key) {
            songs.remove(index);
        }
        if let Some(song) = downloads::get(key) {
            songs.insert(index, Entry::new(song.track.clone()));
        }
    });
    downloads_changed();
}

fn downloads_changed() {
    let _ = id("libraryShelves").remove_attribute("data-key");
    if active() {
        render();
    } else if player::owner() == Owner::Library {
        LIBRARY.with_borrow_mut(Library::search);
        player::refresh_controls();
    }
}

pub fn preview_id() -> String {
    LIBRARY.with_borrow(|lib| lib.current.clone())
}

fn preview(track_id: &str) {
    if let Some(track) = lookup(track_id) {
        select_preview(track, true);
    }
}

fn select_preview(track: Value, play: bool) {
    let track_id = s(&track["id"]);
    if player::has_source(Owner::Library, &media(&track)) {
        if player::audio().paused() {
            spawn_local(async {
                player::play().await;
            });
        } else {
            player::pause();
        }
        return;
    }
    if !radio::connected() && downloads::matching(&track).is_none() {
        notify("Only downloaded songs can play offline.");
        return;
    }
    let owner = player::owner();
    let interrupted = owner == Owner::Radio && !player::audio().paused();
    if interrupted {
        notify_action(
            "Radio paused here while you preview. Others keep listening.",
            "Listen live",
            radio::listen,
        );
    }
    LIBRARY.with_borrow_mut(|lib| {
        lib.current = track_id.into();
        if owner != Owner::Library {
            lib.interrupted = interrupted;
        }
    });
    spawn_local(async move {
        let artist = track["artist"]
            .as_str()
            .filter(|a| !a.is_empty())
            .unwrap_or("Zak");
        let subtitle = [artist, &group(&track)]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" · ");
        let (src, title, art) = (media(&track), title(&track), cover(&track));
        if play {
            player::start(Owner::Library, &src, &title, &subtitle, &art, 0.).await;
        } else {
            player::load(Owner::Library, &src, &title, &subtitle, &art, 0.);
        }
        cards::sync_playback();
    });
}

pub fn ended() {
    // A private preview should never start a station another listener paused.
    let resume = LIBRARY.with_borrow_mut(|lib| std::mem::take(&mut lib.interrupted));
    if resume && radio::live() && radio::connected() {
        radio::listen();
        notify("Preview ended. Radio is playing again.");
    }
    cards::sync_playback();
}

pub fn can_step() -> bool {
    adjacent(1).is_some()
}

fn adjacent(delta: i32) -> Option<String> {
    LIBRARY.with_borrow(|lib| {
        let hits = &lib.results.hits;
        if hits.len() < 2 {
            return None;
        }
        let songs = lib.songs();
        let at = hits.iter().position(|&(i, _)| {
            songs[i].id() == lib.current
                && player::has_source(Owner::Library, &media(&songs[i].track))
        })?;
        let connected = radio::connected();
        (1..hits.len() as i32).find_map(|step| {
            let index = (at as i32 + step * delta).rem_euclid(hits.len() as i32) as usize;
            let entry = &songs[hits[index].0];
            (connected || downloads::matching(&entry.track).is_some())
                .then(|| entry.id().to_owned())
        })
    })
}

pub fn step(delta: i32) {
    if let Some(next) = adjacent(delta).and_then(|key| lookup(&key)) {
        select_preview(next, !player::audio().paused());
    }
}

fn render() {
    if !active() {
        return;
    }
    LIBRARY.with_borrow_mut(|lib| {
        lib.search();
        // Announce the settled query once, without reading each keystroke.
        lib.announcement = Some(Timeout::new(900, || {
            if !active() {
                return;
            }
            LIBRARY.with_borrow(|lib| {
                let query = lib.page.query.trim();
                let count = lib.results.count();
                let message = if lib.results.query.terms.is_empty() {
                    format!("{}: {count}.", lib.page.heading(false))
                } else if lib.results.hits.is_empty() {
                    format!("No songs match “{query}”.")
                } else {
                    format!("{count} for “{query}”.")
                };
                text("libraryStatus", &message);
            });
        }));
    });
    LIBRARY.with_borrow(cards::render);
    cards::sync_playback();
    if player::owner() == Owner::Library {
        player::refresh_controls();
    }
}

fn update(push: bool, change: impl FnOnce(&mut Browse)) {
    let url = LIBRARY.with_borrow_mut(|lib| {
        lib.debounce = None;
        change(&mut lib.page);
        lib.limit = PAGE;
        lib.page.url()
    });
    if push {
        router::push(url.split('#').next().unwrap_or(&url));
    } else {
        router::replace(&url);
    }
    render();
}

fn show_track(track_id: &str) {
    let Some(track) = lookup(track_id) else {
        notify("Refresh Library to see the song.");
        return;
    };
    update(true, |p| {
        p.artist.clear();
        p.group.clear();
        p.filter = "all".into();
        p.sort = "match".into();
        p.query = title(&track);
    });
    let more = LIBRARY.with_borrow_mut(|lib| {
        if let Some(i) = lib
            .results
            .hits
            .iter()
            .position(|(i, _)| lib.songs()[*i].id() == track_id)
            && i >= lib.limit
        {
            lib.limit = (i / PAGE + 1) * PAGE;
            return true;
        }
        false
    });
    if more {
        render();
    }
    if let Some(card) = first(
        &id("libraryTracks"),
        &format!(r#"[data-track-id="{track_id}"]"#),
    ) {
        card.scroll_into_view();
        focus_first(&card, ".track-card-preview");
    }
}

/// The Library tab returns to the last search. Browser history goes straight
/// through route() and restores the query belonging to that specific entry.
pub fn page_href() -> String {
    LIBRARY.with_borrow(|lib| {
        if lib.page.view.is_empty() {
            "/library".into()
        } else {
            lib.page.url()
        }
    })
}

pub fn route() {
    if !active() {
        return;
    }
    LIBRARY.with_borrow_mut(|lib| {
        lib.page = Browse::from_url();
        lib.limit = PAGE;
        lib.debounce = None;
        lib.sync();
    });
    render();
    stations::render();
    if window().location().hash().is_ok_and(|h| h == "#stations") {
        stations::expand(true);
    }
    upload::access();
}

pub fn refresh() {
    let editing = is_open("stationEditorDialog");
    if (!active() && !editing) || cards::menu_open() {
        return;
    }
    let changed = LIBRARY.with_borrow_mut(Library::sync);
    if changed || radio::catalog_failed() {
        render();
    }
    if active() {
        stations::render();
        cards::connectivity();
    }
    if changed && editing {
        editor::render();
    }
}

pub fn init() {
    cards::init();
    stations::init();
    editor::init();
    upload::init();
    keys::init();
}

fn file_size(bytes: f64) -> String {
    let kb = bytes / 1024.;
    let mb = kb / 1024.;
    if kb <= 0. {
        String::new()
    } else if kb < 1. {
        "<1 KB".into()
    } else if mb < 0.1 {
        format!("{kb:.0} KB")
    } else if mb < 10. {
        format!("{mb:.1} MB")
    } else {
        format!("{mb:.0} MB")
    }
}

fn art(track: &Value, style: &str) -> Element {
    let holder = el("div", style, "");
    let cover = artwork(track);
    if let Some(image) = first(&cover, "img") {
        image.set_class_name("track-cover");
    }
    append(&holder, &cover);
    holder
}
