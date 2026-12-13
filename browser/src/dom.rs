use gloo_timers::callback::Timeout;
use serde_json::Value;
use std::cell::RefCell;
use std::collections::HashMap;
use wasm_bindgen::{JsCast, closure::Closure};
use web_sys::{Document, Element, Event, EventTarget, HtmlElement, Window};

pub fn window() -> Window {
    web_sys::window().expect("browser window")
}
pub fn document() -> Document {
    window().document().expect("browser document")
}
pub fn id(name: &str) -> Element {
    document()
        .get_element_by_id(name)
        .unwrap_or_else(|| panic!("Missing #{name}"))
}
pub fn query(selector: &str) -> Option<Element> {
    document().query_selector(selector).ok().flatten()
}
pub fn all(selector: &str) -> Vec<Element> {
    let Ok(nodes) = document().query_selector_all(selector) else {
        return vec![];
    };
    (0..nodes.length())
        .filter_map(|i| nodes.item(i)?.dyn_into().ok())
        .collect()
}
pub fn el(tag: &str, class: &str, text: &str) -> Element {
    let node = document().create_element(tag).expect("valid tag");
    if !class.is_empty() {
        node.set_class_name(class);
    }
    if !text.is_empty() {
        node.set_text_content(Some(text));
    }
    node
}
pub fn append(parent: &Element, child: &Element) {
    let _ = parent.append_child(child);
}
pub fn text(name: &str, value: &str) {
    let node = id(name);
    if node.text_content().as_deref() != Some(value) {
        node.set_text_content(Some(value));
    }
}
pub fn attribute(node: &Element, key: &str, value: &str) {
    if node.get_attribute(key).as_deref() != Some(value) {
        let _ = node.set_attribute(key, value);
    }
}
pub fn attr(name: &str, key: &str, value: &str) {
    attribute(&id(name), key, value);
}
pub fn toggle(node: &Element, key: &str, active: bool) {
    let _ = node.toggle_attribute_with_force(key, active);
}
pub fn class(node: &Element, key: &str, active: bool) {
    let _ = node.class_list().toggle_with_force(key, active);
}
pub fn style(node: &Element, key: &str, value: &str) {
    let _ = node
        .unchecked_ref::<HtmlElement>()
        .style()
        .set_property(key, value);
}
pub fn show(name: &str, visible: bool) {
    toggle(&id(name), "hidden", !visible);
}
pub fn closest(event: &Event, selector: &str) -> Option<Element> {
    event
        .target()?
        .dyn_into::<Element>()
        .ok()?
        .closest(selector)
        .ok()
        .flatten()
}
/// For page-lifetime events. Dynamic lists use delegation on a stable ancestor.
pub fn on(target: &EventTarget, event: &str, f: impl FnMut(Event) + 'static) {
    let listener = Closure::<dyn FnMut(Event)>::new(f);
    target
        .add_event_listener_with_callback(event, listener.as_ref().unchecked_ref())
        .expect("install listener");
    listener.forget();
}
pub fn click(name: &str, f: impl FnMut(Event) + 'static) {
    on(&id(name), "click", f);
}
pub fn focus(node: &Element) {
    let options = web_sys::FocusOptions::new();
    options.set_prevent_scroll(true);
    if let Some(e) = node.dyn_ref::<HtmlElement>() {
        let _ = e.focus_with_options(&options);
    }
}
pub fn time(seconds: f64) -> String {
    let s = if seconds.is_finite() {
        seconds as u64
    } else {
        0
    };
    format!("{}:{:02}", s / 60, s % 60)
}
pub fn encode(value: &str) -> String {
    js_sys::encode_uri_component(value).into()
}
pub fn random(bytes: usize) -> String {
    let mut data = vec![0; bytes];
    window()
        .crypto()
        .and_then(|c| c.get_random_values_with_u8_array(&mut data))
        .expect("secure random");
    data.iter().map(|b| format!("{b:02x}")).collect()
}
thread_local! {
    static STORAGE: RefCell<HashMap<String,String>>=RefCell::default();
}
pub fn get(key: &str) -> String {
    window()
        .local_storage()
        .ok()
        .flatten()
        .and_then(|s| s.get_item(key).ok().flatten())
        .or_else(|| STORAGE.with_borrow(|m| m.get(key).cloned()))
        .unwrap_or_default()
}
pub fn set(key: &str, value: &str) {
    STORAGE.with_borrow_mut(|m| m.insert(key.to_owned(), value.to_owned()));
    if let Ok(Some(s)) = window().local_storage() {
        let _ = s.set_item(key, value);
    }
}
pub fn remove(key: &str) {
    STORAGE.with_borrow_mut(|m| m.remove(key));
    if let Ok(Some(s)) = window().local_storage() {
        let _ = s.remove_item(key);
    }
}

pub fn string(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}
pub fn number(value: &Value) -> f64 {
    value
        .as_f64()
        .or_else(|| value.as_str()?.parse().ok())
        .unwrap_or_default()
}

fn label(raw: &str) -> Option<&str> {
    let mut s = raw.trim_start_matches('#').trim();
    if let Some((key, value)) = s.split_once(':')
        && matches!(
            key.trim_start_matches('🎵').trim().to_lowercase().as_str(),
            "title" | "subject"
        )
    {
        s = value.trim();
    }
    s = s.trim_matches(['“', '”', '"', '\'', '`']).trim();
    let kind = s
        .split(':')
        .next()?
        .trim()
        .trim_end_matches(']')
        .to_lowercase();
    let weak = s.is_empty()
        || s.encode_utf16().count() > 88
        || s.bytes().all(|b| b.is_ascii_digit())
        || (s.starts_with(['[', '(']) && s.ends_with([']', ')']))
        || matches!(
            kind.as_str(),
            "lyric"
                | "lyrics"
                | "hook"
                | "verse"
                | "chorus"
                | "bridge"
                | "intro"
                | "outro"
                | "prechorus"
                | "pre-chorus"
        )
        || (kind == "artist" && s.contains(':'));
    (!weak).then_some(s)
}
pub fn title(track: &Value) -> String {
    label(string(&track["title"]))
        .or_else(|| label(string(&track["summary"]).lines().next()?))
        .unwrap_or("Untitled")
        .to_owned()
}
pub fn group(track: &Value) -> String {
    label(string(&track["group"]))
        .unwrap_or_default()
        .to_owned()
}
pub fn byline(track: &Value) -> String {
    let artist = track["artist"]
        .as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or("Zak");
    let group = group(track);
    if title(track) == "Untitled" && !group.is_empty() {
        format!("{artist} · {group}")
    } else {
        artist.to_owned()
    }
}
pub fn media(track: &Value) -> String {
    format!(
        "/media/{}/audio?v={}",
        encode(string(&track["id"])),
        encode(string(&track["audio_sha256"]))
    )
}
pub fn cover(track: &Value) -> String {
    if track["has_cover"] != true {
        return String::new();
    }
    if let Some(saved) = crate::downloads::matching(track)
        && saved.track["cover_sha256"] == track["cover_sha256"]
        && let Some(url) = &saved.cover
    {
        return url.clone();
    }
    format!(
        "/media/{}/cover?v={}",
        encode(string(&track["id"])),
        encode(string(&track["cover_sha256"]))
    )
}
pub fn artwork(track: &Value) -> Element {
    let tile = el("span", "track-cover-fallback", "");
    attribute(&tile, "aria-hidden", "true");
    let src = cover(track);
    if src.is_empty() {
        crate::covers::sleeve::paint(&tile, string(&track["id"]));
    } else {
        let image = el("img", "", "");
        attribute(&image, "alt", "");
        attribute(&image, "data-art", string(&track["id"]));
        crate::covers::lazy(&image, &src);
        append(&tile, &image);
    }
    tile
}

type Action = Box<dyn FnOnce()>;
#[derive(Default)]
struct Notice {
    action: Option<Action>,
    timer: Option<Timeout>,
    previous: Option<Element>,
}
thread_local! {static NOTICE:RefCell<Notice>=RefCell::default();}
pub fn notify(message: &str) {
    notice(message, "", None);
}
pub fn notify_action(message: &str, label: &str, action: impl FnOnce() + 'static) {
    notice(message, label, Some(Box::new(action)));
}
fn notice(message: &str, label: &str, action: Option<Action>) {
    dismiss(false);
    let host = all("dialog[open]").pop().unwrap_or_else(|| id("toast"));
    let bar = el("div", "snackbar", "");
    attribute(&bar, "role", "region");
    attribute(&bar, "aria-label", "Notification");
    append(&bar, &el("p", "snackbar-message", message));
    if action.is_some() {
        let button = el("button", "button-quiet snackbar-action", label);
        attribute(&button, "type", "button");
        append(&bar, &button);
    }
    let close = el("button", "icon-button snackbar-close", "×");
    attribute(&close, "aria-label", "Dismiss");
    attribute(&close, "type", "button");
    append(&bar, &close);
    let _ = host.prepend_with_node_1(&bar);
    reserve();
    let speech = if label == "Undo" {
        format!("{message} Undo from the notification, or press Control+Z.")
    } else {
        message.into()
    };
    text("notifyAnnouncer", &speech);
    NOTICE.with_borrow_mut(|n| {
        n.action = action;
        n.previous = document().active_element();
    });
    schedule();
}
fn reserve() {
    let height = query("#toast > .snackbar").map_or(0, |el| el.client_height() + 24);
    style(
        &document().document_element().unwrap(),
        "--notice-space",
        &format!("{height}px"),
    );
}
fn schedule() {
    let Some(bar) = query(".snackbar") else {
        return;
    };
    let label = bar
        .query_selector(".snackbar-action")
        .ok()
        .flatten()
        .and_then(|b| b.text_content());
    if label.as_deref() == Some("Undo") {
        return;
    }
    NOTICE.with_borrow_mut(|n| {
        n.timer = Some(Timeout::new(
            if label.is_some() { 10000 } else { 5000 },
            || dismiss(false),
        ))
    });
}
fn dismiss(run: bool) {
    let Some(bar) = query(".snackbar") else {
        return;
    };
    let notice = NOTICE.take();
    let restore = bar.contains(document().active_element().as_deref());
    bar.remove();
    text("notifyAnnouncer", "");
    reserve();
    if restore && let Some(opener) = notice.previous {
        focus(&opener);
    }
    if run && let Some(action) = notice.action {
        action();
    }
}

// Keep the chips swipeable, with a keyboard and pointer shortcut to the
// ones outside the viewport. At the end the same button returns to All.
fn filter_strip(button: Element) {
    let Some(row) = button.previous_element_sibling() else {
        return;
    };
    let label = button.get_attribute("aria-label").unwrap_or_default();
    let direction = {
        let row = row.clone();
        let button = button.clone();
        move || {
            let end = row.scroll_left() + row.client_width() >= row.scroll_width() - 1;
            class(&button, "at-end", end);
            attribute(
                &button,
                "aria-label",
                if end { "Back to first filter" } else { &label },
            );
        }
    };
    let resize = {
        let row = row.clone();
        let button = button.clone();
        let direction = direction.clone();
        Closure::<dyn FnMut()>::new(move || {
            // Account for the space the button itself takes when shown.
            let fits = row.scroll_width() <= row.client_width() + button.client_width();
            toggle(&button, "hidden", fits);
            direction();
        })
    };
    if let Ok(observer) = web_sys::ResizeObserver::new(resize.as_ref().unchecked_ref()) {
        // The button changes the row's width. Observe the stable outer
        // strip instead so showing the button never retriggers this callback.
        if let Some(strip) = row.parent_element() {
            observer.observe(&strip);
        }
        for chip in all(&format!("#{} .filter-chip", row.id())) {
            observer.observe(&chip);
        }
        resize.forget();
    }
    on(&row, "scroll", move |_| direction());
    on(&button, "click", move |_| {
        let left = row.scroll_left() + row.client_width();
        let options = web_sys::ScrollToOptions::new();
        options.set_left(if left >= row.scroll_width() - 1 {
            0.
        } else {
            f64::from(left - 44)
        });
        if window()
            .match_media("(prefers-reduced-motion: no-preference)")
            .ok()
            .flatten()
            .is_some_and(|m| m.matches())
        {
            options.set_behavior(web_sys::ScrollBehavior::Smooth);
        }
        row.scroll_to_with_scroll_to_options(&options);
    });
}

pub fn init() {
    // The offline status can change the space available to every sticky panel.
    if let Some(rail) = query(".app-rail") {
        let header = rail.clone();
        let resize = Closure::<dyn FnMut()>::new(move || {
            style(
                &id("main"),
                "--app-rail-height",
                &format!("{}px", header.get_bounding_client_rect().height()),
            );
        });
        if let Ok(observer) = web_sys::ResizeObserver::new(resize.as_ref().unchecked_ref()) {
            let options = web_sys::ResizeObserverOptions::new();
            options.set_box(web_sys::ResizeObserverBoxOptions::BorderBox);
            observer.observe_with_options(&rail, &options);
            resize.forget();
        }
    }
    for button in all(".filter-step") {
        filter_strip(button);
    }
    on(&document(), "click", |e| {
        if closest(&e, ".snackbar-action, .snackbar-close").is_some() {
            dismiss(closest(&e, ".snackbar-action").is_some());
        }
    });
    on(&document(), "pointerdown", |e| {
        if closest(&e, ".snackbar, [data-keep-notice]").is_none()
            && query(".snackbar-action")
                .and_then(|b| b.text_content())
                .as_deref()
                == Some("Undo")
        {
            dismiss(false);
        }
    });
    for event in ["focusin", "mouseover", "focusout", "mouseout"] {
        on(&document(), event, move |e| {
            if closest(&e, ".snackbar").is_some() {
                if matches!(event, "focusin" | "mouseover") {
                    NOTICE.with_borrow_mut(|n| n.timer = None);
                } else {
                    schedule();
                }
            }
        });
    }
    on(&document(), "keydown", |e| {
        let k = e.unchecked_ref::<web_sys::KeyboardEvent>();
        if k.key() == "Escape" && closest(&e, ".snackbar").is_some() {
            dismiss(false);
        } else if (k.ctrl_key() || k.meta_key())
            && !k.shift_key()
            && !k.alt_key()
            && k.key().eq_ignore_ascii_case("z")
            && closest(&e, "input, textarea, select, [contenteditable]").is_none()
            && query(".snackbar-action")
                .and_then(|b| b.text_content())
                .as_deref()
                == Some("Undo")
        {
            e.prevent_default();
            dismiss(true);
        }
    });
    for dialog in all("dialog") {
        on(&dialog, "close", |_| {
            if let Some(bar) = query("dialog:not([open]) .snackbar") {
                append(&id("toast"), &bar);
                reserve();
            }
        });
    }
}
