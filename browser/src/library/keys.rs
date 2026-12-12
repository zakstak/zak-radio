//! Upload keys are visible once. Keep the secret out of list state, URLs
//! and local storage, and clear the input on every completed close.
use super::*;
use js_sys::{Date, Intl};
use wasm_bindgen::JsValue;

const PATH: &str = "/api/song-upload/keys";
const DIALOG: &str = "songKeysDialog";
const NAME: &str = "songKeysName";
const DAYS: &str = "songKeysDays";
const LIST: &str = "songKeysList";
const SECRET: &str = "songKeysSecret";
const CREATE: &str = "songKeysCreate";
const ERROR: &str = "songKeysError";
const STATUS: &str = "songKeysStatus";
const DISCARD: &str = "songKeysDiscard";

#[derive(Default)]
struct Keys {
    active: Vec<Value>,
    limit: usize,
    creating: bool,
    uncopied: bool,
    confirming: Option<String>,
    generation: u64,
}
thread_local! {static KEYS:RefCell<Keys>=RefCell::default();}

fn full() -> bool {
    KEYS.with_borrow(|st| st.limit != 0 && st.active.len() >= st.limit)
}

fn sync_limit() {
    let limit = KEYS.with_borrow(|st| st.limit);
    text(
        "songKeysLimit",
        &format!("You can have up to {limit} active upload keys. Revoke one to create another."),
    );
    show("songKeysLimit", full());
    if full() {
        attr(CREATE, "aria-describedby", "songKeysLimit");
    } else {
        let _ = id(CREATE).remove_attribute("aria-describedby");
    }
    if full() || KEYS.with_borrow(|st| st.creating) {
        attr(CREATE, "aria-disabled", "true");
    } else {
        let _ = id(CREATE).remove_attribute("aria-disabled");
    }
}

fn date(timestamp: &Value) -> Date {
    Date::new(&(number(timestamp) * 1000.).into())
}

fn date_label(date: &Date, year: bool, clock: bool) -> String {
    let options = Intl::DateTimeFormatOptions::new();
    options.set_month(Intl::MonthFormat::Short);
    options.set_day(Intl::DayFormat::Numeric);
    if year {
        options.set_year(Intl::YearFormat::Numeric);
    }
    if clock {
        options.set_hour(Intl::NumericFormat::Numeric);
        options.set_minute(Intl::NumericFormat::TwoDigit);
    }
    Intl::DateTimeFormat::new(&js_sys::Array::new(), &options)
        .format()
        .call1(&JsValue::UNDEFINED, date)
        .ok()
        .and_then(|v| v.as_string())
        .unwrap_or_default()
}

fn row(key: &Value, keys: &[Value], confirming: bool) -> Element {
    let key_id = s(&key["id"]);
    let name = s(&key["name"]);
    let created = date(&key["created_at"]);
    let twin = keys.iter().any(|other| {
        other["id"] != key_id
            && other["name"] == name
            && date(&other["created_at"]).to_date_string() == created.to_date_string()
    });
    let created = date_label(
        &created,
        created.get_full_year() != Date::new_0().get_full_year(),
        twin,
    );
    let expires = date_label(&date(&key["expires_at"]), true, false);
    let row = el("li", "song-key-item", "");
    put(&row, "data-key-id", key_id);
    let copy = el("div", "song-key-copy", "");
    append(&copy, &el("strong", "", name));
    append(
        &copy,
        &el(
            "span",
            "",
            &format!("Created {created} · expires {expires}"),
        ),
    );
    append(&row, &copy);
    if confirming {
        let group = el("div", "song-key-confirm", "");
        let question = el(
            "p",
            "",
            &format!(
                "Revoke “{name}”, created {created}? Agents using it stop working right away."
            ),
        );
        question.set_id(&format!("songKeyConfirm-{key_id}"));
        put(&group, "role", "group");
        put(&group, "aria-labelledby", &question.id());
        let actions = el("div", "editor-discard-actions", "");
        append(&actions, &button("Cancel", "button", "cancel"));
        append(
            &actions,
            &button("Revoke key", "button is-danger", "confirm"),
        );
        append(&group, &question);
        append(&group, &actions);
        append(&row, &group);
    } else {
        let revoke = button("Revoke", "button", "revoke");
        put(&revoke, "data-control", "revoke");
        put(
            &revoke,
            "aria-label",
            &format!("Revoke {name}, created {created}, expires {expires}"),
        );
        append(&row, &revoke);
    }
    row
}

fn render() {
    let list = id(LIST);
    clear(&list);
    KEYS.with_borrow(|st| {
        text(
            "songKeysCount",
            &format!("{} of {} active keys", st.active.len(), st.limit),
        );
        if st.active.is_empty() {
            append(&list, &el("li", "song-key-empty", "No active upload keys."));
        }
        for key in &st.active {
            append(
                &list,
                &row(
                    key,
                    &st.active,
                    st.confirming.as_deref() == key["id"].as_str(),
                ),
            );
        }
    });
    sync_limit();
}

fn clear_secret() {
    input(SECRET).set_value("");
    show("songKeysReveal", false);
    let _ = id("songKeysReveal").remove_attribute("data-key-id");
    show(DISCARD, false);
    KEYS.with_borrow_mut(|st| st.uncopied = false);
}

fn failure(error: &api::Error, action: &str, key: &str) {
    let signed_out = error.status == 401 || error.status == 200;
    let message=match error.code.as_str(){
        "key_limit" if full()=>"Revoke an active upload key to create another.".into(),
        "key_limit"=>"Zak Radio can’t hold more upload keys right now. Ask the person who runs it to remove unused keys.".into(),
        "invalid_key_request"=>"Use a name up to 80 characters and 1 to 90 days.".into(),
        _ if signed_out=>"You’re signed out. Sign in again in a new tab, then try again.".into(),
        _=>problem(error),
    };
    let retry = button("Try again", "button", action);
    put(&retry, "data-key-id", key);
    forms::error(ERROR, &message, signed_out, Some(retry));
}

async fn load() {
    let generation = KEYS.with_borrow_mut(|st| {
        st.generation += 1;
        st.generation
    });
    let response = api::get(PATH).await;
    if !is_open(DIALOG) || KEYS.with_borrow(|st| st.generation != generation) {
        return;
    }
    match response {
        Ok(mut payload) => {
            KEYS.with_borrow_mut(|st| {
                st.limit = payload["max_keys"].as_u64().unwrap_or(5) as usize;
                st.active = payload["keys"]
                    .as_array_mut()
                    .map(std::mem::take)
                    .unwrap_or_default();
                st.confirming = None;
            });
            render();
        }
        Err(e) => {
            text("songKeysCount", "");
            clear(&id(LIST));
            failure(&e, "load", "");
        }
    }
}

async fn revoke(key: String) {
    let Some((index, name)) = KEYS.with_borrow(|st| {
        st.active
            .iter()
            .enumerate()
            .find(|(_, k)| k["id"] == key)
            .map(|(i, k)| (i, s(&k["name"]).to_owned()))
    }) else {
        return;
    };
    let result = api::send("DELETE", &format!("{PATH}/{key}"), Value::Null).await;
    KEYS.with_borrow_mut(|st| st.confirming = None);
    match result {
        Err(error) if error.status != 404 => {
            render();
            failure(&error, "retry-revoke", &key);
            return;
        }
        Err(_) => text(STATUS, &format!("“{name}” was already revoked.")),
        Ok(_) => text(STATUS, &format!("Revoked “{name}”.")),
    }
    if prop(&id("songKeysReveal"), "data-key-id") == key {
        clear_secret();
    }
    forms::clear_error(ERROR);
    load().await;
    if is_open(DIALOG) {
        let buttons = all(&id(LIST), "[data-control=revoke]");
        focus(
            buttons
                .get(index)
                .or_else(|| buttons.last())
                .unwrap_or(&id(CREATE)),
        );
    }
}

fn confirm(key: Option<String>) {
    let selector = if let Some(key) = &key {
        format!(r#"[data-key-id="{key}"] [data-lib=cancel]"#)
    } else {
        let previous = KEYS.with_borrow(|st| st.confirming.clone().unwrap_or_default());
        format!(r#"[data-key-id="{previous}"] [data-control=revoke]"#)
    };
    KEYS.with_borrow_mut(|st| st.confirming = key);
    render();
    focus_first(&id(LIST), &selector);
}

fn select_secret() {
    focus(&id(SECRET));
    input(SECRET).select();
}

async fn copy_secret(close: bool) {
    let value = input(SECRET).value();
    if value.is_empty() {
        return;
    }
    let copied = copy(&value).await;
    if input(SECRET).value() != value {
        return;
    }
    show(DISCARD, false);
    if copied {
        KEYS.with_borrow_mut(|st| st.uncopied = false);
        text(STATUS, "Upload key copied.");
        if close {
            router::close(DIALOG);
            text("songUploadResult", "Upload key copied.");
        }
    } else {
        select_secret();
        text(STATUS, "Copy the selected upload key.");
    }
}

fn discard() {
    show(DISCARD, true);
    id(DISCARD).scroll_into_view();
    focus(&id("songKeysDiscardCopy"));
}
fn request_close() {
    if KEYS.with_borrow(|st| st.uncopied) {
        discard();
    } else {
        router::close(DIALOG);
    }
}

async fn create() {
    if full() || KEYS.with_borrow(|st| st.creating) {
        focus(&id(CREATE));
        return;
    }
    if KEYS.with_borrow(|st| st.uncopied) {
        text(
            STATUS,
            "Copy the current upload key before creating another.",
        );
        select_secret();
        return;
    }
    let name = input(NAME).value().trim().to_owned();
    let days = input(DAYS).value().parse::<u32>().unwrap_or_default();
    if !forms::validate(&[
        (NAME, &forms::name(&name, 80, "Enter a key name.")),
        (
            DAYS,
            if (1..=90).contains(&days) {
                ""
            } else {
                "Choose from 1 to 90 days."
            },
        ),
    ]) {
        return;
    }
    forms::clear_error(ERROR);
    clear_secret();
    KEYS.with_borrow_mut(|st| {
        st.creating = true;
        st.confirming = None;
    });
    sync_limit();
    text(STATUS, "Creating upload key…");
    focus(&id(CREATE));
    let result = api::send("POST", PATH, json!({"name":name,"expires_in_days":days})).await;
    KEYS.with_borrow_mut(|st| st.creating = false);
    sync_limit();
    match result {
        Ok(payload) => {
            // An upload key cannot be fetched a second time. If its request
            // outlived the dialog, make it visible again before showing it.
            router::open(DIALOG);
            input(SECRET).set_value(s(&payload["token"]));
            attr("songKeysReveal", "data-key-id", s(&payload["key"]["id"]));
            show("songKeysReveal", true);
            KEYS.with_borrow_mut(|st| st.uncopied = true);
            text(
                STATUS,
                "Key created. Copy it before closing. It won’t be shown again.",
            );
            select_secret();
            load().await;
        }
        Err(error) => {
            text(STATUS, "");
            if error.code == "key_limit" {
                load().await;
            }
            failure(&error, "retry-create", "");
        }
    }
}

fn action(event: Event) {
    let Some(control) = target(&event, "[data-lib]") else {
        return;
    };
    let key = target(&event, "[data-key-id]")
        .map(|e| prop(&e, "data-key-id"))
        .unwrap_or_default();
    forms::clear_error(ERROR);
    match prop(&control, "data-lib").as_str() {
        "revoke" => confirm(Some(key)),
        "cancel" => confirm(None),
        "confirm" | "retry-revoke" => {
            flag(&control, "disabled", true);
            spawn_local(revoke(key));
        }
        "load" => spawn_local(load()),
        "retry-create" => spawn_local(create()),
        _ => {}
    }
}

pub(super) fn init() {
    click("songKeysOpen", |_| {
        forms::clear_error(ERROR);
        text(STATUS, "");
        text("songKeysCount", "Loading keys…");
        clear(&id(LIST));
        router::open(DIALOG);
        spawn_local(load());
    });
    click("songKeysClose", |_| request_close());
    click("songKeysDiscardConfirm", |_| {
        clear_secret();
        router::close(DIALOG);
    });
    click("songKeysCopy", |_| spawn_local(copy_secret(false)));
    click("songKeysDiscardCopy", |_| spawn_local(copy_secret(true)));
    click("songKeysCopyGuide", |_| {
        spawn_local(async {
            let url = format!("{}/ai.json", origin());
            if copy(&url).await {
                text(STATUS, "Agent instructions link copied.");
            } else {
                text(STATUS, &format!("Give your agent this link: {url}"));
            }
        })
    });
    on(&id(SECRET), "copy", |_| {
        let secret = input(SECRET);
        if !secret.value().is_empty()
            && secret.selection_start().ok().flatten() == Some(0)
            && secret.selection_end().ok().flatten() == Some(secret.value().len() as u32)
        {
            KEYS.with_borrow_mut(|st| st.uncopied = false);
        }
    });
    on(&id(DIALOG), "cancel", |e| {
        e.prevent_default();
        if KEYS.with_borrow(|st| st.confirming.is_some()) {
            confirm(None);
        } else if !id(DISCARD).has_attribute("hidden") {
            show(DISCARD, false);
            select_secret();
        } else {
            request_close();
        }
    });
    on(&id(DIALOG), "close", |_| {
        if KEYS.with_borrow(|st| st.uncopied) {
            router::open(DIALOG);
            discard();
            return;
        }
        clear_secret();
        KEYS.with_borrow_mut(|st| st.confirming = None);
        forms::restore("songKeysOpen");
    });
    for name in [NAME, DAYS] {
        on(&id(name), "input", move |_| forms::field(name, ""));
    }
    on(&id("songKeysForm"), "submit", |e| {
        e.prevent_default();
        spawn_local(create());
    });
    click(DIALOG, action);
}
