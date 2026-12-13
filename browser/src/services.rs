use crate::{api, dom::*};
use serde::Deserialize;
use std::collections::HashSet;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::spawn_local;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Directory {
    schema: String,
    services: Vec<Service>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Service {
    id: String,
    name: String,
    role: String,
    href: String,
    enabled: bool,
    order: u32,
}
fn text_ok(s: &str, max: usize) -> bool {
    !s.is_empty()
        && s.encode_utf16().count() <= max
        && s.trim() == s
        && !s.chars().any(char::is_control)
}
fn slug(s: &str) -> bool {
    s.bytes()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
}
fn validate(raw: serde_json::Value) -> Option<Vec<Service>> {
    let mut dir: Directory = serde_json::from_value(raw).ok()?;
    if dir.schema != "zakstak.service-directory.v1" || !(1..=64).contains(&dir.services.len()) {
        return None;
    }
    let mut ids = HashSet::new();
    let mut urls = HashSet::new();
    let mut order = HashSet::new();
    for s in &dir.services {
        let parsed = web_sys::Url::new(&s.href).ok()?;
        let host = parsed.hostname();
        let name = host.strip_suffix(".home.zakstak.com")?;
        if !slug(&s.id)
            || !s.id.as_bytes().first()?.is_ascii_lowercase()
            || s.id.len() > 40
            || !text_ok(&s.name, 48)
            || !text_ok(&s.role, 96)
            || !text_ok(&s.href, 256)
            || !s.href.starts_with(&format!("https://{host}"))
            || !slug(name)
            || name.starts_with('-')
            || name.ends_with('-')
            || !(1..=63).contains(&name.len())
            || !parsed.port().is_empty()
            || !parsed.username().is_empty()
            || !parsed.password().is_empty()
            || !parsed.search().is_empty()
            || !parsed.hash().is_empty()
            || s.order > 9999
            || !ids.insert(&s.id)
            || !urls.insert(&s.href)
            || !order.insert(s.order)
        {
            return None;
        }
    }
    dir.services.sort_unstable_by_key(|s| s.order);
    Some(dir.services)
}
pub fn init() {
    let Some(root) = query("[data-zs-service-switcher]") else {
        return;
    };
    for event in ["pointerdown", "focusin", "click", "keydown"] {
        let menu = root.clone();
        on(&document(), event, move |e| {
            if !menu.has_attribute("open") {
                return;
            }
            let outside = closest(&e, "[data-zs-service-switcher]").is_none();
            if event == "keydown" && e.unchecked_ref::<web_sys::KeyboardEvent>().key() == "Escape" {
                toggle(&menu, "open", false);
                if let Ok(Some(summary)) = menu.query_selector("summary") {
                    focus(&summary);
                }
            } else if outside || event == "click" && closest(&e, "a").is_some() {
                toggle(&menu, "open", false);
            }
        });
    }
    spawn_local(async move {
        let Some(status) = query("[data-zs-service-status]") else {
            return;
        };
        let Some(list) = query("[data-zs-service-list]") else {
            return;
        };
        let response = api::get("https://services.home.zakstak.com/v1/services.json").await;
        let Some(services) = response.ok().and_then(validate) else {
            attribute(&root, "data-directory-state", "fallback");
            status.set_inner_html(r#"Apps didn’t load. Open <a href="https://fleet.home.zakstak.com/">Fleet</a> to see them all."#);
            return;
        };
        list.set_text_content(None);
        for s in services {
            let tile = el(
                if s.enabled { "a" } else { "span" },
                "zs-service-switcher__link",
                "",
            );
            attribute(&tile, "data-service-id", &s.id);
            attribute(
                &tile,
                "data-initial",
                &s.name.chars().next().unwrap().to_uppercase().to_string(),
            );
            let label = el("span", "zs-service-switcher__identity", "");
            append(&label, &el("strong", "", &s.name));
            if s.enabled {
                attribute(&tile, "href", &s.href);
            } else {
                attribute(&tile, "aria-disabled", "true");
                append(&label, &el("small", "", "Unavailable"));
            }
            if s.id == "zak-radio" {
                class(&tile, "is-current", true);
                attribute(&tile, "aria-current", "page");
            }
            append(&tile, &label);
            append(&list, &tile);
        }
        attribute(&root, "data-directory-state", "current");
        toggle(&status, "hidden", true);
    });
}
