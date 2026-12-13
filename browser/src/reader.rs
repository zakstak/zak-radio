//! Reader has two independent lifetimes. Navigation owns the visible article
//! and its fetches. The shared player owns narration, even across navigation.
mod article;
mod controls;
mod header;
mod list;
mod model;
mod playback;

use crate::player::Owner;
use crate::{
    api,
    dom::{
        append as add, attr, attribute as put, class, click, closest as target, document, el,
        encode, focus, get, id, notify, notify_action, on, set, show, text, time, toggle as flag,
        window,
    },
    player, router,
};
use gloo_timers::callback::Timeout;
use js_sys::Date;
use model::{Article, Image, Item, Place, Progress, ResumeError, Segment, Session, fold};
use serde::de::DeserializeOwned;
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
};
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::spawn_local;
use web_sys::{
    Element, Event, HtmlInputElement, HtmlSelectElement, KeyboardEvent, MouseEvent, UrlSearchParams,
};

pub use controls::open_contents;
pub use playback::{
    RATES, follow, following, has_contents, has_next_section, has_next_segment, heading, href,
    next, play_pause, position, previous, rate, release, section, seek, speed,
};

use crate::icons::PLAY;

#[derive(Default)]
struct Reader {
    library: list::Library,
    generation: u64,
    requested: String,
    page_href: String,
    view: Option<Session>,
    active: Option<Session>,
    playback: playback::Playback,
    images: Vec<Image>,
    images_error: bool,
    text_error: Option<u16>,
    refresh: Option<Timeout>,
    following: bool,
    resume_mark: bool,
    last_heading: String,
    list_scroll: f64,
}

impl Reader {
    fn viewing_active(&self) -> bool {
        self.active
            .as_ref()
            .is_some_and(|s| s.id() == self.requested)
    }

    fn visible(&self) -> Option<&Session> {
        if self.viewing_active() {
            self.active.as_ref()
        } else {
            self.view.as_ref()
        }
    }
}

thread_local! {
    static READER: RefCell<Reader> = RefCell::default();
}

fn read<T>(f: impl FnOnce(&Reader) -> T) -> T {
    READER.with_borrow(f)
}
fn change<T>(f: impl FnOnce(&mut Reader) -> T) -> T {
    READER.with_borrow_mut(f)
}

pub fn init() {
    list::init();
    on(&window(), "zak-before-route", |_| {
        if router::path() == "/reader" {
            list::flush_search();
            change(|r| r.page_href = list::path(&params()));
        }
    });
    playback::init();
    article::init();
    controls::init();
}

pub fn title() -> String {
    read(|r| {
        r.visible()
            .map(|s| &s.article.item)
            .or_else(|| r.library.items.iter().find(|i| i.id == r.requested))
            .map(|i| i.title.clone())
            .unwrap_or_default()
    })
}

fn params() -> UrlSearchParams {
    UrlSearchParams::new_with_str(&window().location().search().unwrap_or_default())
        .expect("URL search")
}

fn item_href(item: &str) -> String {
    format!("/reader?item={}", encode(item))
}

fn select_item(item: &str, autoplay: bool) {
    list::flush_search();
    let params = params();
    if item.is_empty() {
        params.delete("item");
    } else {
        change(|r| r.list_scroll = window().scroll_y().unwrap_or_default());
        params.set("item", item);
    }
    router::push(&list::path(&params));
    if !item.is_empty() {
        window().scroll_to_with_x_and_y(0., 0.);
    }
    visit(&params, autoplay);
}

pub fn route() {
    visit(&params(), false);
}

fn visit(query: &UrlSearchParams, autoplay: bool) {
    list::sync(query);
    let requested = query.get("item").unwrap_or_default();
    let previous = change(|r| {
        r.refresh.take();
        if let Some(session) = &r.active
            && session.id() == r.requested
        {
            r.library.remember(session);
        }
        std::mem::replace(&mut r.requested, requested.clone())
    });
    let list_visible = requested.is_empty();
    class(&id("readerView"), "has-item", !list_visible);
    show("readerHero", list_visible);
    show("readerMain", !list_visible);
    list::load(false);
    if list_visible {
        change(|r| {
            r.generation += 1;
            r.view = None;
            r.images.clear();
        });
        attr("skipToContent", "href", "#readerLibraryTitle");
        clear(&id("readerText"));
        list::render();
        if !previous.is_empty() {
            list::restore(&previous);
        }
    } else {
        let background = requested == previous && read(|r| r.view.is_some());
        load(requested, background, autoplay);
    }
    router::chrome();
}

pub fn page_href() -> String {
    read(|r| r.page_href.clone())
}

pub fn leave() {
    change(|r| {
        r.generation += 1;
        r.refresh.take();
        r.library.cancel();
    });
}

fn current(generation: u64) -> bool {
    read(|r| r.generation == generation)
}

fn refresh() {
    let requested = read(|r| r.requested.clone());
    if !requested.is_empty() {
        load(requested, true, false);
    }
}

fn schedule_refresh() {
    change(|r| r.refresh = Some(Timeout::new(5000, refresh)));
}

fn load(requested: String, background: bool, autoplay: bool) {
    let scroll = window()
        .history()
        .ok()
        .and_then(|h| h.state().ok())
        .and_then(|v| v.as_f64())
        .unwrap_or_default();
    let generation = change(|r| {
        r.generation += 1;
        r.refresh.take();
        if !background {
            r.view = None;
            r.images.clear();
            r.images_error = false;
            r.text_error = None;
            r.resume_mark = false;
            r.following = true;
            r.last_heading.clear();
        }
        r.generation
    });
    if !background {
        article::loading(&requested);
    }
    spawn_local(async move {
        match fetch_item(&requested, generation).await {
            Ok((mut session, text_error)) if current(generation) => {
                if background && text_error.is_some() && read(|r| r.text_error.is_none()) {
                    schedule_refresh();
                    return;
                }
                let update = session.article.item.status == "processing"
                    || session
                        .article
                        .segments
                        .iter()
                        .any(|s| matches!(s.status.as_str(), "pending" | "processing"))
                    || (session.total() == 0. && session.article.item.status != "failed");
                let stop = change(|r| {
                    let active = r.viewing_active();
                    r.library.update_item(&session.article.item);
                    if !background {
                        r.resume_mark = !active
                            && session.absolute() >= 1.
                            && session.absolute() < session.total() - 0.75;
                    }
                    r.text_error = text_error;
                    let mut stop = false;
                    if active
                        && text_error.is_none()
                        && let Some(old) = &r.active
                    {
                        stop = !session.can_play() || !session.retain_cursor(old);
                        r.active = (!stop).then(|| session.clone());
                    }
                    r.view = Some(session);
                    stop
                });
                if stop && player::owner() == Owner::Reader {
                    player::stop();
                }
                article::render(background);
                if update {
                    schedule_refresh();
                }
                if autoplay && !playback::playing_selected() {
                    playback::resume();
                } else if !background && !autoplay && scroll > 0. {
                    window().scroll_to_with_x_and_y(0., scroll);
                }
            }
            Err(code) if current(generation) => {
                if background {
                    schedule_refresh();
                } else {
                    article::error(code);
                }
            }
            _ => {}
        }
    });
}

async fn fetch_item(requested: &str, generation: u64) -> Result<(Session, Option<u16>), u16> {
    let item = encode(requested);
    let path = format!("/api/reader/items/{item}");
    let mut payload = api::get(&path).await.map_err(|e| e.status)?;
    let details: Item = serde_json::from_value(payload["item"].take()).map_err(|_| 500u16)?;
    if !current(generation) || details.id != requested {
        return Err(404);
    }
    // The image manifest can take longer than the article itself. Let it
    // arrive independently, without delaying text or playback restoration.
    let image_item = requested.to_owned();
    spawn_local(async move { fetch_images(&image_item, generation).await });
    let mut segments: Vec<Segment> = match pages(
        &format!("{path}/segments"),
        "segments",
        || current(generation),
        |_| {},
    )
    .await
    {
        Ok(segments) => segments,
        Err(404) => return Err(404),
        Err(code) => {
            return Ok((
                Session::new(Article::new(details, vec![]), Ok(Place::default())),
                Some(code),
            ));
        }
    };
    segments.dedup_by_key(|s| s.segment_index);
    let article = Article::new(details, segments);
    let place = if article.playable_from(0).is_some() && current(generation) {
        let result = api::get(&format!("/api/reader/playback?item_id={item}")).await;
        if !current(generation) {
            return Err(404);
        }
        let place = result.ok().and_then(|v| serde_json::from_value(v).ok());
        change(|r| r.playback.restore(requested, place, r.viewing_active()))
    } else {
        Ok(Place::default())
    };
    Ok((Session::new(article, place), None))
}

async fn fetch_images(requested: &str, generation: u64) {
    let result = api::get(&format!("/api/reader/items/{}/images", encode(requested))).await;
    if !current(generation) {
        return;
    }
    let images: Option<Vec<Image>> = result
        .ok()
        .and_then(|mut v| serde_json::from_value(v["images"].take()).ok());
    change(|r| {
        r.images_error = images.is_none();
        r.images = images.unwrap_or_default();
    });
    if read(|r| r.view.is_some() && r.text_error.is_none()) {
        article::images();
    }
}

// List pagination uses a stable keyset cursor. Older servers and article
// segments use an increasing offset. Bound both and reject cyclic responses.
async fn pages<T: DeserializeOwned>(
    path: &str,
    key: &str,
    current: impl Fn() -> bool,
    mut progress: impl FnMut(&[T]),
) -> Result<Vec<T>, u16> {
    let mut records = Vec::new();
    let mut offset = 0;
    let mut seen = HashSet::new();
    let mut page = "offset=0".to_owned();
    for _ in 0..1000 {
        if !current() {
            return Err(0);
        }
        let mut response = api::get(&format!("{path}?{page}"))
            .await
            .map_err(|e| e.status)?;
        if !current() {
            return Err(0);
        }
        let mut batch: Vec<T> = serde_json::from_value(response[key].take()).map_err(|_| 500u16)?;
        if !response["next_cursor"].is_null() || !response["next_offset"].is_null() {
            progress(&batch);
        }
        records.append(&mut batch);
        if !response["next_cursor"].is_null() {
            let cursor = response["next_cursor"]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or(500u16)?;
            if !seen.insert(cursor.to_owned()) {
                return Err(500);
            }
            page = format!("cursor={}", encode(cursor));
        } else if !response["next_offset"].is_null() {
            offset = response["next_offset"]
                .as_u64()
                .filter(|n| *n > offset)
                .ok_or(500u16)?;
            page = format!("offset={offset}");
        } else {
            return Ok(records);
        }
    }
    Err(500)
}

fn message(status: u16) -> (&'static str, &'static str) {
    match status {
        404 => (
            "We can’t find this article",
            "It may have been removed, or the link may be incomplete.",
        ),
        401 => (
            "You’re signed out",
            "Your sign-in may have expired. Sign in again, then try again.",
        ),
        0 if !window().navigator().on_line() => (
            "You’re offline",
            "This device has no network connection. Check Wi-Fi or mobile data, then try again.",
        ),
        0 => (
            "Can’t reach Zak Radio",
            "Zak Radio isn’t answering right now. Try again in a moment. If it persists, check your connection.",
        ),
        _ => (
            "Zak Radio is having trouble",
            "Zak Radio ran into a problem. Try again in a moment. Audio already loaded on this device can keep playing.",
        ),
    }
}

// Only fixed icon markup goes through innerHTML. Article text, titles and
// remote metadata are always inserted as text nodes.
fn clear(parent: &Element) {
    parent.set_text_content(None);
}
fn find(parent: &Element, selector: &str) -> Option<Element> {
    parent.query_selector(selector).ok().flatten()
}
fn all(parent: &Element, selector: &str) -> Vec<Element> {
    let Ok(nodes) = parent.query_selector_all(selector) else {
        return vec![];
    };
    (0..nodes.length())
        .filter_map(|i| nodes.item(i)?.dyn_into().ok())
        .collect()
}
fn button(action: &str, label: &str) -> Element {
    let node = el("button", "button", label);
    put(&node, "type", "button");
    put(&node, "data-reader-action", action);
    node
}
fn plural(count: usize, word: &str) -> String {
    format!("{count} {word}{}", if count == 1 { "" } else { "s" })
}
fn plain_click(event: &Event) -> bool {
    event.dyn_ref::<MouseEvent>().is_none_or(|e| {
        e.button() == 0 && !e.ctrl_key() && !e.meta_key() && !e.shift_key() && !e.alt_key()
    })
}
