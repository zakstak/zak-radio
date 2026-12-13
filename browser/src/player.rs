//! A single audio element backs all three views. Every start takes a lease on
//! the selected source. Pausing and changing source invalidate pending starts.
use crate::{dom::*, downloads, icons, library, lyrics, native, radio, reader, router};
use futures::future::{Either, select};
use gloo_timers::{callback::Timeout, future::TimeoutFuture};
use std::{cell::RefCell, rc::Rc};
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::{JsFuture, spawn_local};
use web_sys::{Element, HtmlAudioElement, HtmlInputElement, HtmlSelectElement, KeyboardEvent};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Owner {
    #[default]
    Idle,
    Radio,
    Library,
    Reader,
}

impl Owner {
    fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "",
            Self::Radio => "radio",
            Self::Library => "library",
            Self::Reader => "reader",
        }
    }
}

#[derive(Clone, Default)]
struct Source {
    owner: Owner,
    title: String,
    subtitle: String,
    cover: String,
    src: String,
    download: Option<Rc<downloads::Song>>,
}
#[derive(Default)]
struct Transport {
    source: Source,
    operation: u64,
    preparing: bool,
    audible: bool,
    activated: bool,
    redraw: Option<Timeout>,
}
thread_local! {static PLAYER:RefCell<Transport>=RefCell::default();}
pub fn audio() -> HtmlAudioElement {
    id("audio").unchecked_into()
}
pub fn owner() -> Owner {
    PLAYER.with_borrow(|p| p.source.owner)
}
pub fn has_source(who: Owner, src: &str) -> bool {
    PLAYER.with_borrow(|p| p.source.owner == who && p.source.src == src)
}
pub fn has_cover(url: &str) -> bool {
    PLAYER.with_borrow(|p| p.source.cover == url)
}
pub fn starting() -> bool {
    PLAYER.with_borrow(|p| p.preparing)
}
fn report() {
    publish_state();
    if router::path() == "/" {
        router::chrome();
    } else {
        render();
    }
}

// Access and filter changes can affect the controls without an audio event.
pub fn refresh_controls() {
    native::actions();
    if owner() != Owner::Idle {
        publish_state();
    }
}

fn publish_state() {
    let audio = audio();
    let active = radio::hearing();
    PLAYER.with_borrow(|p| {
        // Loading the station on first visit is not a playback session.
        let state = if p.source.owner == Owner::Idle || !p.activated && !p.preparing && !active {
            "none"
        } else if p.audible && !audio.paused() && !audio.ended() && audio.error().is_none() {
            "playing"
        } else if active
            || p.preparing
            || !audio.paused() && audio.error().is_none() && !audio.ended()
        {
            "buffering"
        } else {
            "paused"
        };
        let subtitle = match p.source.owner {
            Owner::Reader => "Zak Reader",
            Owner::Library => "Library preview",
            _ => &p.source.subtitle,
        };
        native::report(state, &p.source.title, subtitle);
    });
}
fn release(next: Owner) {
    let previous = owner();
    if previous == next {
        return;
    }
    if previous == Owner::Reader {
        reader::release(audio().current_time(), !audio().paused());
    }
    if previous == Owner::Radio || next == Owner::Idle {
        radio::released();
    }
}

fn local_song(who: Owner, src: &str) -> Option<Rc<downloads::Song>> {
    match who {
        Owner::Radio => downloads::get(&radio::current_id()),
        Owner::Library => downloads::get(&library::preview_id()),
        _ => None,
    }
    .filter(|song| media(&song.track) == src)
}

fn download_removed() -> bool {
    PLAYER.with_borrow(|p| {
        p.source
            .download
            .as_ref()
            .is_some_and(|song| downloads::matching(&song.track).is_none())
    })
}

pub fn set_loop(enabled: bool) {
    audio().set_loop(enabled && !download_removed());
}

// A stream and its verified local copy share the same timeline.
fn switch_copy(audio: &HtmlAudioElement, src: &str) {
    let position = if audio.ended() {
        0.
    } else {
        audio.current_time()
    };
    audio.set_src(src);
    audio.load();
    audio.set_current_time(position);
}

// Let an active copy finish, but don't keep a removed file for replay.
pub fn release_removed_download() {
    if !download_removed() {
        return;
    }
    let audio = audio();
    audio.set_loop(false);
    // A pending Android start is still paused. Canceling it won't emit a pause event.
    if !audio.paused() {
        return;
    }
    if owner() == Owner::Radio {
        let src = PLAYER.with_borrow_mut(|p| {
            p.source.download = None;
            p.source.src.clone()
        });
        switch_copy(&audio, &src);
    } else {
        stop();
    }
}

fn claim(
    who: Owner,
    src: &str,
    title: &str,
    subtitle: &str,
    cover: &str,
    position: f64,
    resume: bool,
) -> bool {
    let audio = audio();
    let changed = !has_source(who, src) || audio.error().is_some() || audio.network_state() == 3;
    if !changed {
        // Seeking within an already playing segment must retain audio focus and
        // the current host preparation, including any in-flight play request.
        audio.set_current_time(position.max(0.));
        return false;
    }
    release(who);
    // Compare the canonical URL above so station updates never restart a
    // local copy, or interrupt a stream when its download finishes.
    let download = local_song(who, src);
    PLAYER.with_borrow_mut(|p| {
        p.operation += 1;
        p.audible = false;
        p.preparing = resume;
        p.source = Source {
            owner: who,
            title: title.into(),
            subtitle: subtitle.into(),
            cover: cover.into(),
            src: src.into(),
            download: download.clone(),
        };
    });
    let _ = audio.pause();
    audio.set_loop(false);
    audio.set_src(download.as_ref().map_or(src, |s| s.audio.as_str()));
    audio.load();
    audio.set_playback_rate(if who == Owner::Reader {
        reader::speed()
    } else {
        1.
    });
    audio.set_current_time(position.max(0.));
    native::metadata(title, subtitle, cover);
    report();
    changed
}
pub fn load(
    who: Owner,
    src: &str,
    title: &str,
    subtitle: &str,
    cover: &str,
    position: f64,
) -> bool {
    claim(who, src, title, subtitle, cover, position, false)
}
pub async fn start(
    who: Owner,
    src: &str,
    title: &str,
    subtitle: &str,
    cover: &str,
    position: f64,
) -> bool {
    claim(who, src, title, subtitle, cover, position, true);
    play().await
}
pub async fn play() -> bool {
    if owner() == Owner::Idle {
        return false;
    }
    let audio = audio();
    if !audio.paused() && PLAYER.with_borrow(|p| p.audible) {
        return true;
    }
    // A download may have finished while streaming this same song. Switch
    // on resume so a later loss of connectivity can't strand the player.
    if audio.paused()
        && let Some(song) = PLAYER.with_borrow(|p| {
            let source = &p.source;
            if source.download.is_some() {
                return None;
            }
            local_song(source.owner, &source.src)
        })
    {
        switch_copy(&audio, &song.audio);
        PLAYER.with_borrow_mut(|p| p.source.download = Some(song));
    }
    let (operation, title) = PLAYER.with_borrow_mut(|p| {
        p.operation += 1;
        p.preparing = true;
        p.activated = true;
        (p.operation, p.source.title.clone())
    });
    let current = || PLAYER.with_borrow(|p| p.operation == operation);
    if audio.error().is_some() || audio.network_state() == 3 {
        audio.load();
    }
    report();
    let ready = native::prepare(&title, current).await;
    if !current() {
        report();
        return false;
    }
    if !ready || owner() == Owner::Radio && !radio::hearing() {
        if owner() == Owner::Radio {
            radio::interrupt();
        }
        pause();
        if !ready {
            notify("Playback couldn’t start on this device. Try again.");
        }
        return false;
    }
    let result = match audio.play() {
        Ok(promise) => match select(JsFuture::from(promise), TimeoutFuture::new(4000)).await {
            Either::Left((result, _)) => result.map(|_| ()),
            Either::Right(_) => Err("Playback timed out".into()),
        },
        Err(error) => Err(error),
    };
    if !current() {
        return false;
    }
    PLAYER.with_borrow_mut(|p| p.preparing = false);
    if let Err(error) = result {
        let name = js_sys::Reflect::get(&error, &"name".into())
            .ok()
            .and_then(|v| v.as_string())
            .unwrap_or_default();
        if name == "NotAllowedError" && owner() == Owner::Radio {
            radio::interrupt();
        }
        if name != "AbortError" {
            notify_action("Playback couldn’t start here.", "Try again", || {
                if owner() == Owner::Radio {
                    radio::listen();
                } else {
                    spawn_local(async {
                        play().await;
                    });
                }
            });
        }
        report();
        return false;
    }
    report();
    true
}
pub fn pause() {
    PLAYER.with_borrow_mut(|p| {
        p.operation += 1;
        p.preparing = false;
        p.audible = false;
    });
    let _ = audio().pause();
    report();
}
pub fn stop() {
    release(Owner::Idle);
    pause();
    PLAYER.with_borrow_mut(|p| {
        p.source = Source::default();
        p.activated = false;
    });
    let audio = audio();
    let _ = audio.remove_attribute("src");
    audio.load();
    native::clear();
    report();
}

fn position() -> (f64, f64) {
    match owner() {
        Owner::Reader => reader::position(),
        Owner::Library => (audio().current_time(), audio().duration().max(0.)),
        _ => radio::position(),
    }
}
pub fn seek(value: f64) {
    if !value.is_finite() {
        return;
    }
    let value = value.clamp(0., position().1);
    match owner() {
        Owner::Reader => reader::seek(value),
        Owner::Library => audio().set_current_time(value),
        _ => radio::seek(value),
    }
}
pub fn seek_by(delta: f64) {
    seek(position().0 + delta);
}
fn toggle_audio() {
    match owner() {
        Owner::Reader => reader::play_pause(),
        Owner::Library if audio().paused() => spawn_local(async {
            play().await;
        }),
        Owner::Library => pause(),
        _ => radio::toggle(),
    }
}

fn inner(parent: &Element, selector: &str) -> Element {
    parent
        .query_selector(selector)
        .unwrap()
        .unwrap_or_else(|| panic!("Missing {selector}"))
}
fn label(node: &Element, message: &str) {
    if node.text_content().as_deref() != Some(message) {
        node.set_text_content(Some(message));
    }
}
pub fn progress(row: &Element, position: f64, duration: f64, seekable: bool) {
    toggle(row, "hidden", duration <= 0.);
    if duration <= 0. {
        return;
    }
    let track = inner(row, ".range-track");
    let input = inner(row, ".range-input").unchecked_into::<HtmlInputElement>();
    let thumb = inner(row, ".range-thumb");
    let scrubbing = input.has_attribute("data-scrubbing");
    let at = if scrubbing {
        input.value_as_number()
    } else {
        position.clamp(0., duration)
    };
    let percent = format!("{:.3}%", at * 100. / duration);
    style(&inner(row, ".range-fill"), "width", &percent);
    style(&thumb, "left", &percent);
    label(&row.first_element_child().unwrap(), &time(at));
    label(
        &row.last_element_child().unwrap(),
        &format!("−{}", time(duration - at)),
    );
    let description = format!("{} of {}", time(at), time(duration));
    toggle(&input, "hidden", !seekable);
    toggle(&thumb, "hidden", !seekable);
    if seekable {
        if track.has_attribute("role") {
            for name in [
                "role",
                "aria-label",
                "aria-valuemin",
                "aria-valuemax",
                "aria-valuenow",
                "aria-valuetext",
            ] {
                let _ = track.remove_attribute(name);
            }
        }
        input.set_max(&duration.to_string());
        if !scrubbing {
            input.set_value_as_number(at);
        }
        attribute(&input, "aria-valuetext", &description);
    } else {
        for (name, value) in [
            ("role", "progressbar"),
            ("aria-label", "Playback position"),
            ("aria-valuemin", "0"),
            ("aria-valuemax", &duration.round().to_string()),
            ("aria-valuenow", &at.round().to_string()),
            ("aria-valuetext", &description),
        ] {
            attribute(&track, name, value);
        }
    }
}

fn volume() {
    let audio = audio();
    let value = if audio.muted() { 0. } else { audio.volume() };
    let percent = (value * 100.).round();
    let title = if value == 0. { "Unmute" } else { "Mute" };
    for wrap in all(".volume-control") {
        let button = inner(&wrap, ".volume-mute");
        attribute(&button, "title", title);
        attribute(&button, "aria-label", title);
        attribute(&button, "aria-pressed", &(value == 0.).to_string());
        attribute(
            &wrap,
            "data-level",
            if value == 0. {
                "off"
            } else if value < 0.5 {
                "low"
            } else {
                "high"
            },
        );
        let input = inner(&wrap, ".volume-range").unchecked_into::<HtmlInputElement>();
        input.set_value_as_number(percent);
        attribute(&input, "aria-valuetext", &format!("{percent}%"));
        style(&input, "--volume", &format!("{percent}%"));
    }
}
fn height() {
    let dock = id("player").get_bounding_client_rect().height().ceil();
    let nav = query(".primary-nav")
        .filter(|el| {
            window()
                .get_computed_style(el)
                .ok()
                .flatten()
                .is_some_and(|s| s.get_property_value("position").is_ok_and(|v| v == "fixed"))
        })
        .map_or(0., |n| n.get_bounding_client_rect().height().ceil());
    let page = document().document_element().unwrap();
    style(&page, "--player-height", &format!("{dock}px"));
    style(&page, "--bottom-chrome", &format!("{}px", dock + nav));
}
pub fn paint_artwork(target: &Element, seed: &str, cover: &str, book: Option<&str>) {
    let key = format!("{seed}/{cover}");
    if target.get_attribute("data-art-key").as_deref() == Some(&key) {
        return;
    }
    attribute(target, "data-art-key", &key);
    target.set_text_content(None);
    class(target, "is-reader", book.is_some());
    class(target, "has-art-seed", false);
    if let Some(title) = book {
        let hue = seed.chars().fold(0x811c9dc5u32, |n, ch| {
            (n ^ ch as u32).wrapping_mul(0x01000193)
        }) % 360;
        style(target, "--art-h", &hue.to_string());
        style(target, "--art-h2", &((hue + 36) % 360).to_string());
        let letter = title
            .chars()
            .find(|c| c.is_alphanumeric())
            .unwrap_or('R')
            .to_uppercase()
            .to_string();
        append(target, &el("span", "type-art-letter", &letter));
        append(target, &el("span", "type-art-label", "Reader"));
    } else if !cover.is_empty() {
        let image = el("img", "", "");
        attribute(&image, "alt", "");
        attribute(&image, "data-art", seed);
        crate::covers::load(&image, cover);
        append(target, &image);
    } else {
        crate::covers::sleeve::paint(target, seed);
    }
}
fn compact() -> bool {
    window()
        .match_media("(max-width: 639px)")
        .ok()
        .flatten()
        .is_some_and(|q| q.matches())
}
fn current_key() -> String {
    if owner() == Owner::Library {
        library::preview_id()
    } else {
        radio::current_id()
    }
}
pub fn render() {
    PLAYER.with_borrow_mut(|p| {
        if p.redraw.is_none() {
            p.redraw = Some(Timeout::new(0, paint));
        }
    });
}
// Time updates only need the progress indicators. Avoid relayout of the
// dock and its controls several times per second while audio is playing.
pub fn tick() {
    let owner = owner();
    if owner == Owner::Idle {
        return;
    }
    let seekable = owner != Owner::Radio || radio::seekable();
    let (position, duration) = position();
    if seekable {
        native::position(position, duration, audio().playback_rate());
    }
    let root = id("player");
    if root.has_attribute("hidden") {
        return;
    }
    let line = inner(&root, ".player-line");
    toggle(&line, "hidden", duration <= 0.);
    style(
        &inner(&line, "span"),
        "width",
        &format!("{}%", position * 100. / duration.max(0.01)),
    );
    progress(&inner(&root, ".range-row"), position, duration, seekable);
    let sheet = id("playerSheet");
    if sheet.has_attribute("open") {
        progress(&inner(&sheet, ".range-row"), position, duration, seekable);
    }
}
fn paint() {
    let (source, active) = PLAYER.with_borrow_mut(|p| {
        p.redraw = None;
        (p.source.clone(), p.activated)
    });
    let reader = source.owner == Owner::Reader;
    let radio = source.owner == Owner::Radio;
    let root = id("player");
    let sheet = id("playerSheet");
    let expanded = sheet.has_attribute("open");
    let home = router::path() == "/";
    let offscreen = home && {
        let progress = id("stationProgress").get_bounding_client_rect();
        progress.height() > 0.
            && progress.bottom()
                < query(".app-rail").map_or(0., |n| n.get_bounding_client_rect().bottom().max(0.))
                    + 4.
    };
    let hidden = source.owner == Owner::Idle
        || home && reader && audio().paused()
        || radio && !expanded && if home { !offscreen } else { !active };
    show("player", !hidden);
    if hidden {
        if expanded {
            router::close("playerSheet");
        }
        height();
        return;
    }
    let key = if reader {
        reader::href()
    } else {
        current_key()
    };
    let catalog_track = if reader {
        None
    } else {
        radio::track(&key).filter(|track| media(track) == source.src)
    };
    let song = catalog_track
        .as_ref()
        .or_else(|| source.download.as_ref().map(|s| &s.track));
    let downloadable =
        catalog_track.is_some() || song.is_some_and(|t| downloads::matching(t).is_some());
    let (kind, context, href, go) = match source.owner {
        Owner::Radio => ("Radio", radio::label(), radio::href(), "Open Radio"),
        Owner::Reader => (
            "Reader",
            reader::heading(),
            reader::href(),
            "Open in Reader",
        ),
        _ => (
            "Preview",
            song.map(group).unwrap_or_default(),
            "/library".to_string(),
            "Open Library",
        ),
    };
    let note = if radio && !radio::live() {
        if radio::control() {
            "Paused for everyone"
        } else {
            "Paused by its owner"
        }
    } else {
        ""
    };
    let context = if context.is_empty() {
        context
    } else {
        format!(" · {context}")
    };
    let small = compact();
    attribute(&root, "data-owner", source.owner.as_str());
    attribute(&root, "data-kind", if radio { "live" } else { "ondemand" });
    attribute(&sheet, "data-owner", source.owner.as_str());
    label(&inner(&root, ".player-source"), kind);
    label(&inner(&root, ".player-context"), &context);
    label(&inner(&root, ".player-title"), &source.title);
    label(&inner(&root, ".player-note"), note);
    toggle(&inner(&root, ".player-note"), "hidden", note.is_empty());
    attribute(
        &inner(&root, ".player-open"),
        "aria-label",
        &format!("{kind}: {}. Open player", source.title),
    );
    for link in all("[data-player=navigate]") {
        if small && root.contains(Some(&link)) {
            let _ = link.remove_attribute("href");
        } else {
            attribute(&link, "href", &href);
        }
    }
    let contents = reader && reader::has_contents();
    let art = inner(&root, ".player-art");
    toggle(&art, "hidden", contents && !small);
    paint_artwork(&art, &key, &source.cover, reader.then_some(&source.title));
    let seekable = !radio || radio::seekable();
    let shared = radio && radio::control() && radio::connected();
    let live = !radio && radio::live() && radio::connected();
    let message = if radio {
        id("playPauseLabel").text_content().unwrap_or_default()
    } else if audio().paused() {
        "Play".into()
    } else {
        "Pause".into()
    };
    let icon = if radio && message.starts_with("Stop") {
        icons::STOP
    } else if !radio && !audio().paused() {
        icons::PAUSE
    } else {
        icons::PLAY
    };
    let toggle_disabled = radio && id("playPause").has_attribute("disabled");
    tick();
    class(
        &root,
        "has-extras",
        live || !reader && !radio || shared && !small,
    );
    for surface in [&root, &sheet] {
        if surface == &sheet && !expanded {
            continue;
        }
        let toggle_button = inner(surface, "[data-player=toggle]");
        if toggle_button.get_attribute("aria-label").as_deref() != Some(&message) {
            toggle_button.set_inner_html(icon);
        }
        attribute(&toggle_button, "aria-label", &message);
        attribute(&toggle_button, "title", &message);
        toggle(&toggle_button, "disabled", toggle_disabled);
        for (action, shown) in [
            ("contents", contents),
            ("follow", reader && !reader::following()),
            ("back", seekable),
            ("forward", seekable),
            ("skip", shared),
            ("live", live),
            ("download", downloadable && (!radio || surface == &sheet)),
        ] {
            let node = inner(surface, &format!("[data-player={action}]"));
            toggle(&node, "hidden", !shown);
            if action == "download"
                && shown
                && let Some(track) = song
            {
                downloads::bind(&node, track);
            }
            if action == "skip" || action == "live" {
                label(
                    &inner(&node, ".player-action-label"),
                    if action == "skip" {
                        "Skip for everyone"
                    } else {
                        "Listen live"
                    },
                );
            }
        }
        toggle(&inner(surface, ".player-rate"), "hidden", !reader);
        if reader {
            inner(surface, "select")
                .unchecked_into::<HtmlSelectElement>()
                .set_value(&reader::speed().to_string());
        }
    }
    if expanded {
        paint_artwork(
            &inner(&sheet, ".player-sheet-art"),
            &key,
            &source.cover,
            reader.then_some(&source.title),
        );
        label(
            &inner(&sheet, ".player-sheet-source"),
            &format!("{kind}{context}"),
        );
        text("playerSheetTitle", &source.title);
        label(&inner(&sheet, ".player-sheet-subtitle"), &source.subtitle);
        label(&inner(&sheet, ".player-sheet-note"), note);
        label(&inner(&sheet, ".player-sheet-go"), go);
        toggle(
            &inner(&sheet, ".player-sheet-go"),
            "hidden",
            href == format!(
                "{}{}",
                router::path(),
                window().location().search().unwrap_or_default()
            ),
        );
        for (selector, show) in [
            (".player-sheet-song", !reader),
            (".player-sheet-shared", shared),
            (".player-sheet-lyrics", radio && lyrics::available()),
            (".player-sheet-queue", radio),
            ("[data-player=previous]", reader),
            ("[data-player=next]", reader),
        ] {
            toggle(&inner(&sheet, selector), "hidden", !show);
        }
        toggle(
            &inner(&sheet, "[data-player=next]"),
            "disabled",
            reader && !reader::has_next_section(),
        );
        label(
            &inner(&sheet, ".player-sheet-scope"),
            &id("stationControlsNote").text_content().unwrap_or_default(),
        );
        label(
            &inner(&sheet, "[data-player=shared] .player-action-label"),
            if radio::live() {
                "Pause for everyone"
            } else {
                "Resume for everyone"
            },
        );
        if let Some(track) = song {
            for kind in ["like", "dislike"] {
                let button = inner(&sheet, &format!("[data-reaction={kind}]"));
                attribute(
                    &button,
                    "aria-pressed",
                    &(radio::reaction(&key) == kind).to_string(),
                );
                label(
                    &inner(&button, ".reaction-count"),
                    &number(&track[format!("{kind}_count")]).to_string(),
                );
            }
        }
        for button in all("#playerSheet [data-reaction], #playerSheet [data-player=add]") {
            toggle(
                &button,
                "disabled",
                catalog_track.is_none() || !radio::connected(),
            );
        }
    }
    height();
}
fn action(button: Element) {
    let action = button.get_attribute("data-player").unwrap_or_default();
    if matches!(
        action.as_str(),
        "close" | "follow" | "contents" | "navigate" | "lyrics" | "queue" | "live"
    ) {
        router::close("playerSheet");
    }
    match action.as_str() {
        "toggle" => toggle_audio(),
        "open" => {
            router::open("playerSheet");
            render();
        }
        "navigate" => {
            if let Some(href) = button.get_attribute("href") {
                router::navigate(&href);
            } else {
                router::open("playerSheet");
                render();
            }
        }
        "follow" => reader::follow(),
        "contents" => reader::open_contents(),
        "back" => seek_by(-10.),
        "forward" => seek_by(10.),
        "previous" => reader::section(-1),
        "next" => reader::section(1),
        "skip" => radio::skip(),
        "shared" => radio::shared(),
        "live" => radio::listen(),
        "lyrics" => lyrics::open(),
        "queue" => {
            router::navigate(&format!("{}#radioQueueTitle", radio::href()));
        }
        "add" => library::add_to_station(&current_key()),
        _ => {}
    }
}
fn controls() {
    for select in all(".player-rate-select") {
        for rate in reader::RATES {
            let option = el("option", "", &format!("{rate}×"));
            attribute(&option, "value", &rate.to_string());
            append(&select, &option);
        }
    }
    on(&document(), "click", |e| {
        if let Some(button) = closest(&e, "[data-player]:not([data-player=download])") {
            e.prevent_default();
            action(button);
        } else if let Some(button) = closest(&e, "#playerSheet [data-reaction]") {
            radio::react(
                &current_key(),
                &button.get_attribute("data-reaction").unwrap_or_default(),
            );
        } else if closest(&e, ".volume-mute").is_some() {
            let audio = audio();
            if audio.volume() == 0. {
                audio.set_volume(0.6);
                audio.set_muted(false);
            } else {
                audio.set_muted(!audio.muted());
            }
        }
    });
    on(&document(), "input", |e| {
        if let Some(input) = closest(&e, ".volume-range") {
            let value = input.unchecked_into::<HtmlInputElement>().value_as_number() / 100.;
            audio().set_muted(false);
            audio().set_volume(value);
            set("zak-volume", &value.to_string());
        } else if let Some(input) = closest(&e, ".range-row .range-input") {
            toggle(&input, "data-scrubbing", true);
            if let Some(row) = closest(&e, ".range-row") {
                let input = input.unchecked_into::<HtmlInputElement>();
                progress(
                    &row,
                    input.value_as_number(),
                    input.max().parse().unwrap_or_default(),
                    true,
                );
            }
        }
    });
    on(&document(), "change", |e| {
        if let Some(field) = closest(&e, ".player-rate-select") {
            if let Ok(rate) = field.unchecked_into::<HtmlSelectElement>().value().parse() {
                reader::rate(rate);
            }
        } else if let Some(field) = closest(&e, ".range-row .range-input") {
            toggle(&field, "data-scrubbing", false);
            let position = field.unchecked_into::<HtmlInputElement>().value_as_number();
            if closest(&e, "#stationProgress,#lyricsSheetProgress").is_some() {
                radio::seek(position);
            } else {
                seek(position);
            }
        }
    });
    on(&document(), "keydown", |e| {
        let key = e.unchecked_ref::<KeyboardEvent>();
        if e.default_prevented()
            || key.meta_key()
            || key.shift_key()
            || key.ctrl_key()
            || key.alt_key()
            || closest(
                &e,
                "input,textarea,select,button,a,summary,dialog,#lyricsViewport,[contenteditable]",
            )
            .is_some()
        {
            return;
        }
        if owner() == Owner::Idle && router::path() != "/" {
            return;
        }
        match key.key().as_str() {
            " " => toggle_audio(),
            "ArrowLeft" | "ArrowRight" if owner() != Owner::Radio || radio::seekable() => {
                seek_by(if key.key() == "ArrowLeft" { -10. } else { 10. })
            }
            _ => return,
        }
        e.prevent_default();
    });
}
pub fn init() {
    id("player").set_inner_html(include_str!("dock.html"));
    id("radioVolume").set_inner_html(include_str!("volume.html"));
    let _ = document()
        .body()
        .unwrap()
        .insert_adjacent_html("beforeend", include_str!("sheet.html"));
    let audio = audio();
    if let Ok(v) = get("zak-volume").parse()
        && (0.0..=1.0).contains(&v)
    {
        audio.set_volume(v);
    }
    volume();
    controls();
    native::init();
    on(&audio, "volumechange", |_| volume());
    for name in [
        "playing",
        "play",
        "pause",
        "waiting",
        "error",
        "ended",
        "loadedmetadata",
        "timeupdate",
        "ratechange",
        "stalled",
    ] {
        on(&audio, name, move |_| {
            if matches!(name, "timeupdate" | "ratechange" | "loadedmetadata") {
                tick();
                return;
            }
            if !matches!(name, "play" | "stalled") {
                PLAYER.with_borrow_mut(|p| p.audible = name == "playing");
            }
            match (owner(), name) {
                (Owner::Radio, "playing") => radio::resumed(),
                (Owner::Radio, "pause")
                    if !starting()
                        && !self::audio().ended()
                        && self::audio().paused()
                        && self::audio().error().is_none() =>
                {
                    radio::interrupt()
                }
                (Owner::Radio, "error" | "stalled" | "ended" | "waiting") => radio::recover(),
                (Owner::Reader, "ended") => {
                    // Reader can claim the next segment in its ended handler.
                    // Report after it runs to keep foreground audio active.
                    Timeout::new(0, report).forget();
                    return;
                }
                (Owner::Library, "ended") => library::ended(),
                (Owner::Library | Owner::Reader, "error") => {
                    notify("Couldn’t play this audio. Try again.")
                }
                _ => {}
            }
            if (name == "pause" && !self::audio().ended()) || name == "ended" {
                release_removed_download();
            }
            report();
        });
    }
    on(&id("playerSheet"), "close", |_| render());
    on(&window(), "scroll", |_| {
        if owner() == Owner::Radio && router::path() == "/" {
            render();
        }
    });
    on(&window(), "resize", |_| render());
    height();
}
