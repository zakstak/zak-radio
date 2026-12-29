use crate::{api, dom::*, library, player, radio, reader, recordings};
use gloo_timers::callback::Timeout;
use std::{cell::RefCell, collections::HashMap};
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::spawn_local;
use web_sys::{
    Event, EventInit, HtmlDialogElement, MouseEvent, ScrollRestoration, UrlSearchParams,
};

// A dialog owns one history entry. When the page closes it, wait for popstate
// before writing a new URL. Opening a replacement dialog reuses the entry.
#[derive(Default)]
struct History {
    dialogs: Vec<String>,
    release: Option<Timeout>,
    pending_layers: i32,
    returning: bool,
    deferred: Vec<Write>,
    page: String,
    scroll: HashMap<String, f64>,
    debounce: Option<Timeout>,
}
enum Write {
    Push(String),
    Replace(String),
    Navigate(String),
}
thread_local! {static HISTORY:RefCell<History>=RefCell::default();}
pub fn path() -> &'static str {
    match window().location().pathname().unwrap_or_default().as_str() {
        "/" => "/",
        "/library" | "/library/" => "/library",
        "/reader" | "/reader/" => "/reader",
        "/recordings" | "/recordings/" => "/recordings",
        _ => "/404",
    }
}
pub fn folio() -> bool {
    path() == "/recordings" && param("folio").as_deref() == Some("1")
}
pub fn param(name: &str) -> Option<String> {
    UrlSearchParams::new_with_str(&window().location().search().ok()?)
        .ok()?
        .get(name)
}
pub fn push(url: &str) {
    write(Write::Push(url.to_owned()));
}
pub fn replace(url: &str) {
    write(Write::Replace(url.to_owned()));
}
pub fn navigate(url: &str) {
    write(Write::Navigate(url.to_owned()));
}
fn page_key() -> String {
    if path() == "/reader"
        && let Some(item) = param("item")
    {
        return format!("/reader?item={item}");
    }
    path().to_owned()
}
fn history() -> web_sys::History {
    window().history().expect("history")
}
fn y() -> f64 {
    window().scroll_y().unwrap_or_default()
}
fn save_scroll() {
    let scroll = y();
    let _ = history().replace_state(&scroll.into(), "");
    HISTORY.with_borrow_mut(|h| {
        h.scroll.insert(page_key(), scroll);
        h.debounce = None;
    });
}
fn write(action: Write) {
    if matches!(action, Write::Navigate(_)) {
        for name in HISTORY.with_borrow(|h| h.dialogs.clone()).into_iter().rev() {
            close(&name);
        }
    }
    if HISTORY.with_borrow(|h| !h.dialogs.is_empty() || h.returning || h.release.is_some()) {
        HISTORY.with_borrow_mut(|h| h.deferred.push(action));
        return;
    }
    let navigate = matches!(action, Write::Navigate(_));
    let replace = matches!(action, Write::Replace(_));
    let mut url = match action {
        Write::Navigate(s) | Write::Replace(s) | Write::Push(s) => s,
    };
    if navigate {
        if url == "/" {
            url = radio::href();
        } else if url == "/library" && path() != "/library" {
            url = library::page_href();
        } else if url == "/reader" && path() != "/reader" && !reader::page_href().is_empty() {
            url = reader::page_href();
        }
        let _ = window().dispatch_event(&Event::new("zak-before-route").unwrap());
    }
    let previous = page_key();
    if replace {
        let _ = history().replace_state_with_url(&y().into(), "", Some(&url));
        return;
    }
    save_scroll();
    let location = window().location();
    let current = [location.pathname(), location.search(), location.hash()]
        .map(Result::unwrap_or_default)
        .concat();
    if url != current {
        let _ = history().push_state_with_url(&0.into(), "", Some(&url));
    }
    if navigate {
        let key = page_key();
        let scroll = if previous == key || url.contains('#') {
            0.
        } else {
            HISTORY.with_borrow(|h| h.scroll.get(&key).copied().unwrap_or_default())
        };
        display(scroll, true);
    }
}
fn layer() {
    let h = history();
    let _ = h.push_state(&y().into(), "");
}
pub fn open(name: &str) {
    let dialog = id(name).unchecked_into::<HtmlDialogElement>();
    if dialog.open() || dialog.show_modal().is_err() {
        return;
    }
    HISTORY.with_borrow_mut(|h| {
        if h.pending_layers == 0 {
            layer();
        } else {
            h.pending_layers -= 1;
            if h.pending_layers == 0 {
                h.release = None;
            }
        }
        h.dialogs.push(name.to_owned());
    });
}
pub fn close(name: &str) {
    let dialog = id(name).unchecked_into::<HtmlDialogElement>();
    if dialog.open() {
        dialog.close();
        closed(name);
    }
}
fn closed(name: &str) {
    HISTORY.with_borrow_mut(|h| {
        if let Some(i) = h.dialogs.iter().position(|id| id == name) {
            h.dialogs.remove(i);
            h.pending_layers += 1;
            h.release = Some(Timeout::new(20, || {
                let layers = HISTORY.with_borrow_mut(|h| {
                    h.release = None;
                    h.returning = true;
                    std::mem::take(&mut h.pending_layers)
                });
                let count = history().length().unwrap_or(1);
                if count <= layers as u32 || history().go_with_delta(-layers).is_err() {
                    returned();
                }
            }));
        }
    });
}
fn returned() {
    let actions = HISTORY.with_borrow_mut(|h| {
        h.returning = false;
        std::mem::take(&mut h.deferred)
    });
    for action in actions {
        write(action);
    }
}
fn back() {
    if HISTORY.with_borrow(|h| h.returning) {
        returned();
        return;
    }
    if let Some(name) = HISTORY.with_borrow_mut(|h| h.dialogs.pop()) {
        let dialog = id(&name).unchecked_into::<HtmlDialogElement>();
        let options = EventInit::new();
        options.set_cancelable(true);
        let request = Event::new_with_event_init_dict("cancel", &options).unwrap();
        if dialog.dispatch_event(&request).unwrap_or(true) {
            dialog.close();
        }
        if dialog.open() {
            layer();
            HISTORY.with_borrow_mut(|h| h.dialogs.push(name));
        } else {
            returned();
        }
        return;
    }
    display(
        history()
            .state()
            .ok()
            .and_then(|s| s.as_f64())
            .unwrap_or_default(),
        true,
    );
}
pub fn links() {
    for link in all("[data-route]") {
        let route = link.get_attribute("data-route").unwrap_or_default();
        if route == path() {
            attribute(&link, "aria-current", "page");
        } else {
            let _ = link.remove_attribute("aria-current");
        }
        if route == "/" {
            attribute(&link, "href", &radio::href());
        }
    }
}
fn display(scroll: f64, move_focus: bool) {
    let path = path();
    let old = HISTORY.with_borrow_mut(|h| std::mem::replace(&mut h.page, path.to_owned()));
    if old == "/reader" && path != "/reader" {
        reader::leave();
    }
    if old == "/recordings" && path != old {
        recordings::leave();
    }
    let item = path == "/reader" && param("item").is_some();
    class(&id("readerView"), "has-item", item);
    let heading = match path {
        "/recordings" => "recordingHeading",
        "/library" => "libraryViewTitle",
        "/reader" if item => "readerTitle",
        "/reader" => "readerLibraryTitle",
        "/404" => "notFoundTitle",
        _ => "title",
    };
    attr("skipToContent", "href", &format!("#{heading}"));
    for view in all("[data-view]") {
        toggle(
            &view,
            "hidden",
            view.get_attribute("data-view").as_deref() != Some(path),
        );
    }
    match path {
        "/recordings" => recordings::route(),
        "/library" => library::route(),
        "/reader" => reader::route(),
        "/" => radio::route(),
        _ => {}
    }
    links();
    chrome();
    window().scroll_to_with_x_and_y(0., scroll);
    let fragment = window().location().hash().unwrap_or_default();
    Timeout::new(0, move || {
        if self::path() != path {
            return;
        }
        if let Some(target) = fragment
            .strip_prefix('#')
            .and_then(|s| document().get_element_by_id(s))
        {
            target.scroll_into_view();
            if move_focus {
                attribute(&target, "tabindex", "-1");
                focus(&target);
            }
        } else if scroll > 0. {
            window().scroll_to_with_x_and_y(0., scroll);
        } else if move_focus
            && !(path == "/reader"
                && document()
                    .active_element()
                    .is_some_and(|e| e.has_attribute("data-item-id")))
        {
            focus(&id(heading));
        }
    })
    .forget();
}
pub fn chrome() {
    let (context, subject) = match path() {
        "/library" => ("Original music archive".into(), "Library".into()),
        "/reader" => (
            "Source reading room".into(),
            if reader::title().is_empty() {
                "Reader".into()
            } else {
                format!("{} · Reader", reader::title())
            },
        ),
        "/recordings" => ("Private playlists".into(), "On demand".into()),
        "/404" => ("Page not found".into(), "Page not found".into()),
        _ => (
            match radio::count() {
                0 => "Shared listening".into(),
                1 => "1 song".into(),
                n => format!("{n} songs"),
            },
            if radio::current_id().is_empty() {
                String::new()
            } else {
                let marker = if radio::hearing() { "▶ " } else { "" };
                let song = id("title").text_content().unwrap_or_default();
                if radio::href() == "/" {
                    format!("{marker}{song}")
                } else {
                    format!("{marker}{song} · {}", radio::label())
                }
            },
        ),
    };
    text("shellContext", &context);
    let title = if subject.is_empty() {
        "Zak Radio".to_owned()
    } else {
        format!("{subject} · Zak Radio")
    };
    if document().title() != title {
        document().set_title(&title);
    }
    player::render();
}
fn claim() {
    let hash = window().location().hash().unwrap_or_default();
    let Some((station, token)) = hash.strip_prefix("#edit=").and_then(|s| s.split_once('.')) else {
        return;
    };
    let _ = history().replace_state_with_url(
        &JsValue::NULL,
        "",
        Some(&format!(
            "{}{}",
            path(),
            window().location().search().unwrap_or_default()
        )),
    );
    if station.len() != 32
        || token.len() != 48
        || !station
            .bytes()
            .chain(token.bytes())
            .all(|x| x.is_ascii_hexdigit())
    {
        return;
    }
    let station = station.to_owned();
    let token = token.to_owned();
    spawn_local(async move {
        match api::send(
            "PATCH",
            &format!("/api/stations/{station}"),
            serde_json::json!({"owner_token":token}),
        )
        .await
        {
            Ok(_) => {
                radio::own(&station, &token);
                radio::load_stations().await;
                notify("You can now edit that station on this device too.");
            }
            Err(_) => notify(
                "That edit link didn’t work. Check the connection or copy a new link from the original device.",
            ),
        }
    });
}
pub fn init() {
    let _ = history().set_scroll_restoration(ScrollRestoration::Manual);
    for (event, value) in [("keydown", "true"), ("pointerdown", "false")] {
        on(&document(), event, move |_| {
            attribute(
                &document().document_element().unwrap(),
                "data-keyboard",
                value,
            )
        });
    }
    on(&document(), "click", |event| {
        let Some(link) = closest(&event, "a[data-route]") else {
            return;
        };
        let mouse = event.unchecked_ref::<MouseEvent>();
        if event.default_prevented()
            || mouse.button() != 0
            || mouse.meta_key()
            || mouse.shift_key()
            || mouse.ctrl_key()
            || mouse.alt_key()
        {
            return;
        }
        event.prevent_default();
        navigate(&link.get_attribute("data-route").unwrap_or_default());
    });
    click("skipToContent", |event| {
        if let Some(el) = query(
            &id("skipToContent")
                .get_attribute("href")
                .unwrap_or_default(),
        ) {
            event.prevent_default();
            el.scroll_into_view();
            focus(&el);
        }
    });
    for dialog in all("dialog") {
        on(&dialog, "close", |e| {
            if let Some(dialog) = closest(&e, "dialog:not([open])") {
                closed(&dialog.id());
            }
        });
    }
    on(&window(), "popstate", |_| back());
    on(&window(), "scroll", |_| {
        HISTORY.with_borrow_mut(|h| {
            if h.dialogs.is_empty() {
                h.debounce = Some(Timeout::new(120, save_scroll));
            }
        })
    });
    if !folio() {
        claim();
    }
    display(y(), false);
}
