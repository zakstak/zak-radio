//! Saved stations, temporary stations and immediate list membership changes.
use super::*;
use std::collections::HashSet;
use web_sys::MouseEvent;

const CHOOSER: &str = "newStationDialog";
const ADD: &str = "addToStationDialog";

#[derive(Default)]
struct Stations {
    pending: HashSet<String>,
    deleting: HashSet<String>,
    failed: HashMap<String, String>,
    signature: Value,
    choice: String,
    busy: bool,
    membership: Option<Change>,
    adding: String,
    saving: HashSet<String>,
}
#[derive(Clone)]
struct Change {
    station: String,
    track: String,
    add: bool,
}

thread_local! {static STATE:RefCell<Stations>=RefCell::default();}

pub(super) fn owned() -> Vec<Value> {
    radio::stations()
        .into_iter()
        .filter(|station| {
            station["built_in"] != true && !radio::token(s(&station["station_id"])).is_empty()
        })
        .collect()
}
pub(super) fn queue_target(station: &Value) -> bool {
    station["kind"] == "temporary" && station["saved"] != true && station["can_control"] == true
}

fn summary(station: &Value) -> String {
    let selection = if station["source_type"] == "list" {
        format!(
            "Hand-picked · {}",
            plural(array(&station["track_ids"]).len(), "song")
        )
    } else {
        let scope = match s(&station["filter_mode"]) {
            "liked" => "songs liked by listeners",
            "covers" => "songs with original cover art",
            "recent" => "recently added songs",
            _ => "all songs",
        };
        let query = s(&station["filter_query"]).trim();
        let description = if query.is_empty() {
            format!("Filter · {scope}")
        } else {
            format!("Songs matching “{query}” among {scope}")
        };
        format!(
            "{description} · {}",
            plural(number(&station["eligible_count"]) as usize, "song")
        )
    };
    let shuffle = if station["random_mode"] == "true_random" {
        "Shuffle with repeats"
    } else {
        "No repeats"
    };
    let skip = if station["skip_disliked"] == true {
        " · Skips disliked"
    } else {
        ""
    };
    format!("{selection} · {shuffle}{skip}")
}

fn temporary_name(station: &Value) -> &str {
    if station["station_id"] == "main" {
        "All songs"
    } else {
        station["station_name"]
            .as_str()
            .filter(|n| !n.is_empty())
            .unwrap_or("Temporary station")
    }
}

fn tile(station: &Value, current: &str, temporary: bool) -> Element {
    let sid = s(&station["station_id"]);
    let name = if temporary {
        temporary_name(station)
    } else {
        s(&station["name"])
    };
    let tile = el("li", "station-tile", "");
    put(&tile, "data-station-id", sid);
    put(&tile, "tabindex", "-1");
    let status = STATE.with_borrow(|st| {
        (
            st.pending.contains(sid),
            st.deleting.contains(sid),
            st.failed.get(sid).cloned(),
        )
    });
    if status.0 || status.1 {
        class(&tile, "is-deleted", true);
        put(&tile, "data-keep-notice", "");
        if status.0 {
            let undo = button("Undo", "button", "undo-delete");
            put(&undo, "data-control", "undo");
            put(&undo, "data-keep-notice", "");
            put(&undo, "aria-label", &format!("Undo deleting {name}"));
            append(&tile, &undo);
        }
        let message = if status.1 {
            format!("Deleting “{name}”…")
        } else {
            format!("Deleted “{name}” · Undo stays until your next action.")
        };
        append(&tile, &el("p", "station-tile-deleted", &message));
        return tile;
    }
    class(&tile, "is-temporary", temporary);
    let title_id = format!("station-tile-{sid}");
    put(&tile, "aria-labelledby", &title_id);
    let copy = el("div", "station-tile-copy", "");
    let head = el("p", "station-tile-head", "");
    let title = el("strong", "station-tile-name", name);
    title.set_id(&title_id);
    append(&head, &title);
    if sid == current {
        append(&head, &el("span", "badge is-accent", "On Radio"));
    }
    append(&copy, &head);
    let description = if temporary {
        let count = array(&station["queue"]).len();
        let queue = if count == 0 {
            "queue songs with Play next".into()
        } else {
            format!("{} queued", plural(count, "song"))
        };
        let verb = if station["playing"] == true {
            "Playing"
        } else {
            "Plays"
        };
        format!("{verb} from All songs · {queue} · Ends after 24 hours without use")
    } else {
        summary(station)
    };
    append(&copy, &el("p", "station-tile-meta", &description));
    append(&tile, &copy);
    let actions = el("div", "station-tile-actions", "");
    if temporary {
        let open = button("Open Radio", "button", "open-radio");
        put(&open, "data-control", "open");
        append(&actions, &open);
    } else {
        let link = el("a", "button is-primary", "Listen");
        put(&link, "href", &format!("/?station={sid}"));
        put(&link, "aria-label", &format!("Listen to {name}"));
        put(&link, "data-lib", "listen");
        put(&link, "data-control", "listen");
        append(&actions, &link);
        let edit = button("Edit", "button", "edit");
        put(&edit, "aria-label", &format!("Edit {name}"));
        put(&edit, "data-control", "edit");
        append(&actions, &edit);
        let menu = cards::more(name, "icon-button station-tile-more", "station-menu");
        put(&menu, "data-station", sid);
        put(&menu, "data-keep-notice", "");
        append(&actions, &menu);
    }
    append(&tile, &actions);
    if let Some(failure) = status.2 {
        let box_ = el("div", "station-tile-error", "");
        put(&box_, "role", "alert");
        append(&box_, &el("p", "", &format!("Couldn’t delete. {failure}")));
        append(&box_, &button("Try again", "button", "retry-delete"));
        append(&tile, &box_);
    }
    tile
}

fn on_air(station: &Value) {
    let playing = station["playing"] == true;
    let live = if playing { "Live" } else { "Paused" };
    text(
        "libraryOnAirStation",
        &format!("{live} · {}", temporary_name(station)),
    );
    attr("libraryOnAirStation", "data-live", &playing.to_string());
    let list = id("libraryOnAirList");
    clear(&list);
    LIBRARY.with_borrow(|lib| {
        for (i, entry) in std::iter::once(&station["track_id"])
            .chain(array(&station["up_next"]).iter().take(4))
            .filter_map(|v| lib.track(s(v)))
            .enumerate()
        {
            let item = el("li", "library-on-air-item", "");
            class(&item, "is-now", i == 0);
            append(&item, &art(&entry.track, "library-on-air-art"));
            let copy = el("span", "library-on-air-copy", "");
            append(
                &copy,
                &el(
                    "span",
                    "library-on-air-kicker",
                    if i == 0 { "Now" } else { "Next" },
                ),
            );
            append(&copy, &el("span", "library-on-air-title", &entry.title));
            append(
                &copy,
                &el("span", "library-on-air-artist", &byline(&entry.track)),
            );
            append(&item, &copy);
            append(&list, &item);
        }
    });
    show("libraryOnAir", list.child_element_count() != 0);
    show(
        "libraryQueueNote",
        station["kind"] == "temporary" && station["saved"] != true,
    );
    let note = if queue_target(station) {
        format!(
            "Play next and Add to queue go to your temporary station · {} queued.",
            plural(array(&station["queue"]).len(), "song")
        )
    } else {
        "You’re listening to someone else’s temporary station. Only the person who started it can queue songs.".into()
    };
    text("libraryQueueNote", &note);
}

pub(super) fn render() {
    let station = radio::station();
    let mine = owned();
    let current = s(&station["station_id"]);
    let temporary = queue_target(&station);
    let failed = radio::stations_failed();
    let sig = json!([
        radio::generation(),
        current,
        station["track_id"],
        station["playing"],
        station["queue"],
        station["up_next"],
        temporary,
        failed,
        mine
    ]);
    let changed = STATE.with_borrow_mut(|st| {
        if st.signature == sig {
            return false;
        }
        st.signature = sig;
        true
    });
    if !changed {
        return;
    }
    on_air(&station);
    let list = id("savedStationList");
    let previous = document().active_element().and_then(|active| {
        let tile = active
            .closest("#savedStationList .station-tile")
            .ok()
            .flatten()?;
        Some((
            prop(&tile, "data-station-id"),
            prop(&active, "data-control"),
        ))
    });
    clear(&list);
    let loading = !failed && radio::stations().is_empty();
    put(&list, "aria-busy", &loading.to_string());
    let mut count = usize::from(temporary);
    if temporary {
        append(&list, &tile(&station, current, true));
    }
    for saved in &mine {
        let tile = tile(saved, current, false);
        if !tile.class_list().contains("is-deleted") {
            count += 1;
        }
        append(&list, &tile);
    }
    if list.child_element_count() == 0 {
        let msg = el("li", "station-tile is-message", "");
        if failed {
            class(&msg, "is-error", true);
            append(&msg, &el("strong", "", "Your stations didn’t load"));
            append(&msg, &button("Try again", "button", "retry-stations"));
        } else if loading {
            class(&msg, "is-skeleton", true);
            for _ in 0..3 {
                append(&msg, &el("span", "skeleton library-skeleton-line", ""));
            }
        } else {
            append(&msg, &el("strong", "", "No stations yet"));
            append(
                &msg,
                &el(
                    "p",
                    "",
                    "Make one to keep songs you like playing on Radio: a temporary station, a hand-picked station, or a filter station.",
                ),
            );
        }
        append(&list, &msg);
    }
    text(
        "stationsToggleCount",
        &if count == 0 {
            String::new()
        } else {
            count.to_string()
        },
    );
    let accessible = match (count, temporary) {
        (0, _) if failed || loading => "Your stations".to_owned(),
        (0, _) => "Your stations, none yet".to_owned(),
        (1, true) => "Your stations, 1 temporary".to_owned(),
        (_, true) => format!("Your stations, {count} ({} saved, 1 temporary)", count - 1),
        _ => format!("Your stations, {count} saved"),
    };
    attr("stationsToggle", "aria-label", &accessible);
    if let Some((sid, action)) = previous {
        focus_first(
            &list,
            &format!(r#"[data-station-id="{sid}"] [data-control="{action}"]"#),
        );
    }
    cards::connectivity();
}
fn repaint() {
    STATE.with_borrow_mut(|st| st.signature = Value::Null);
    render();
}

pub(super) fn expand(open: bool) {
    class(&id("stations"), "is-open", open);
    attr("stationsToggle", "aria-expanded", &open.to_string());
    if open {
        id("stations").scroll_into_view();
        focus(&id("newStation"));
    }
}

pub(super) fn delete(sid: &str) {
    STATE.with_borrow_mut(|st| {
        st.pending.insert(sid.into());
        st.failed.remove(sid);
    });
    repaint();
    focus_first(
        &id("savedStationList"),
        &format!(r#"[data-station-id="{sid}"] [data-control=undo]"#),
    );
    LIBRARY.with_borrow_mut(|lib| lib.announcement = None);
    text(
        "libraryStatus",
        "Station deleted. Undo stays in its place until your next action.",
    );
}
async fn destroy(sid: &str) -> Result<(), api::Error> {
    let token = radio::token(sid);
    let path = format!("/api/stations/{sid}");
    if let Err(error) = api::send("DELETE", &path, json!({"owner_token":token})).await
        && error.status != 404
    {
        return Err(error);
    }
    radio::own(sid, "");
    if radio::station()["station_id"] == sid {
        radio::tune("main");
    }
    radio::load_stations().await;
    Ok(())
}
fn commit() {
    let pending = STATE.with_borrow_mut(|st| {
        let pending = std::mem::take(&mut st.pending);
        st.deleting.extend(pending.iter().cloned());
        pending
    });
    if pending.is_empty() {
        return;
    }
    repaint();
    for sid in pending {
        spawn_local(async move {
            let failure = destroy(&sid).await.err();
            STATE.with_borrow_mut(|st| {
                st.deleting.remove(&sid);
                if let Some(error) = failure {
                    st.failed.insert(sid, problem(&error));
                }
            });
            repaint();
        });
    }
}

pub(super) fn share(sid: &str) {
    let sid = sid.to_string();
    spawn_local(async move {
        let url = format!("{}/?station={sid}", origin());
        if copy(&url).await {
            notify("Listen-only link copied.");
            return;
        }
        let Some(tile) = first(
            &id("savedStationList"),
            &format!(r#"[data-station-id="{sid}"]"#),
        ) else {
            return;
        };
        if let Some(prev) = first(&tile, ".station-tile-link") {
            prev.remove();
        }
        let field = el("label", "field station-tile-link", "Listen-only link");
        append(
            &field,
            &el(
                "span",
                "field-hint",
                "People with this link can listen but can’t change the station.",
            ),
        );
        let input = el("input", "text-input", "").unchecked_into::<HtmlInputElement>();
        input.set_read_only(true);
        input.set_value(&url);
        append(&field, &input);
        append(&tile, &field);
        focus(&input);
        input.select();
    });
}

fn choose(track: &str) {
    if is_open("stationEditorDialog") {
        return;
    }
    STATE.with_borrow_mut(|st| st.choice = track.into());
    text(
        "newStationLede",
        "What kind of station do you want to make?",
    );
    show("newStationError", false);
    clear(&id("newStationError"));
    class(&id("newStationError"), "is-guidance", false);
    choices(true);
    router::open(CHOOSER);
    focus_first(&id(CHOOSER), "[data-station-kind]");
}
pub fn new_station() {
    choose("");
}

fn choices(enabled: bool) {
    for option in all(&id(CHOOSER), "[data-station-kind]") {
        put(&option, "aria-disabled", &(!enabled).to_string());
        flag(&option, "disabled", !enabled);
    }
}

// Temporary stations are absent from the public directory. Only look up IDs
// whose owner tokens were saved on this device, and bound stale lookups.
async fn temporary_ids() -> Vec<String> {
    let Ok(Some(storage)) = window().local_storage() else {
        return vec![];
    };
    let saved = radio::stations();
    let ids = (0..storage.length().unwrap_or_default())
        .filter_map(|i| {
            let key = storage.key(i).ok()??;
            let id = key.strip_prefix("zak-radio-owner:")?;
            (matches!(id.len(), 12 | 32)
                && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
                && !saved.iter().any(|station| station["station_id"] == id))
            .then(|| id.to_owned())
        })
        .take(6);
    futures::future::join_all(ids.map(|id| async move {
        match api::get(&format!("/api/station?station_id={id}")).await {
            Ok(station) if station["saved"] != true => Some(id),
            Err(error) if error.status == 404 => {
                radio::own(&id, "");
                None
            }
            _ => None,
        }
    }))
    .await
    .into_iter()
    .flatten()
    .collect()
}

fn capacity_row(sid: &str, name: &str, kind: &str) -> Element {
    let li = el("li", "capacity-row", "");
    let copy = el("span", "capacity-row-copy", "");
    append(&copy, &el("strong", "", name));
    append(
        &copy,
        &el(
            "span",
            "",
            match kind {
                "list" => "Hand-picked station",
                "filter" => "Filter station",
                _ => "Temporary station",
            },
        ),
    );
    let verb = if kind == "temporary" { "End" } else { "Delete" };
    let action = button(verb, "button", "destroy");
    put(&action, "data-station", sid);
    put(&action, "data-verb", verb);
    put(&action, "aria-label", &format!("{verb} {name}"));
    append(&li, &copy);
    append(&li, &action);
    li
}

async fn capacity(error: &api::Error) {
    text("newStationLede", "Make room for a new station.");
    choices(false);
    let panel = id("newStationError");
    class(&panel, "is-guidance", true);
    let who = if error.limit_scope == "creator" {
        "Your limit is"
    } else {
        "This service allows"
    };
    let message = el(
        "p",
        "capacity-list-lede",
        &format!(
            "{who} {} stations. End or delete one below, or wait for a temporary station to expire, then try again.",
            error.limit
        ),
    );
    clear(&panel);
    append(&panel, &message);
    show("newStationError", true);
    let temporary = temporary_ids().await;
    if !is_open(CHOOSER) || !message.is_connected() {
        return;
    }
    let rows = el("ul", "capacity-list", "");
    put(&rows, "role", "list");
    for sid in temporary {
        append(
            &rows,
            &capacity_row(&sid, "Your temporary station", "temporary"),
        );
    }
    for station in owned() {
        append(
            &rows,
            &capacity_row(
                s(&station["station_id"]),
                s(&station["name"]),
                s(&station["source_type"]),
            ),
        );
    }
    append(&panel, &rows);
    if rows.child_element_count() < error.limit {
        append(
            &panel,
            &el(
                "p",
                "field-hint",
                "Stations held on other devices can be ended or deleted there. Temporary stations expire after 24 hours without use. Saved stations stay until deleted.",
            ),
        );
    }
    append(
        &panel,
        &button("Try temporary station again", "button", "retry-temp"),
    );
    focus_first(&panel, "button");
    panel.scroll_into_view();
}

async fn free_slot(control: Element) {
    let verb = prop(&control, "data-verb");
    flag(&control, "disabled", true);
    control.set_text_content(Some(if verb == "End" {
        "Ending…"
    } else {
        "Deleting…"
    }));
    let result = destroy(&prop(&control, "data-station")).await;
    if !control.is_connected() || !is_open(CHOOSER) {
        return;
    }
    if let Err(error) = result {
        flag(&control, "disabled", false);
        flag(&control, "data-armed", false);
        class(&control, "is-danger", false);
        control.set_text_content(Some(&verb));
        notify(&problem(&error));
        return;
    }
    choices(true);
    text("newStationError", "There’s room for a new station now.");
    let panel = id("newStationError");
    class(&panel, "is-guidance", false);
    let start = button("Start temporary station", "button is-primary", "retry-temp");
    append(&panel, &start);
    focus(&start);
}

pub(super) fn start_temporary(track: &str) {
    if STATE.with_borrow_mut(|st| std::mem::replace(&mut st.busy, true)) {
        return;
    }
    let track = track.to_owned();
    let option = first(&id(CHOOSER), "[data-station-kind=temporary]");
    let label = option
        .as_ref()
        .and_then(|o| o.text_content())
        .unwrap_or_default();
    if let Some(option) = &option {
        option.set_text_content(Some("Starting temporary station…"));
    }
    choices(false);
    show("newStationError", false);
    spawn_local(async move {
        let result = radio::temporary(&track).await;
        STATE.with_borrow_mut(|st| st.busy = false);
        if let Some(option) = option {
            option.set_text_content(Some(&label));
        }
        choices(true);
        match result {
            Ok(_) => {
                router::close(CHOOSER);
                notify_action("Your temporary station is playing.", "Open Radio", || {
                    router::navigate("/")
                });
                repaint();
            }
            Err(error) => {
                if error.limit > 0 {
                    choose(&track);
                    capacity(&error).await;
                } else if is_open(CHOOSER) {
                    text("newStationError", &problem(&error));
                    show("newStationError", true);
                } else {
                    notify(&problem(&error));
                }
            }
        }
    });
}

pub(super) async fn patch(sid: &str, mut body: Value) -> Result<(), api::Error> {
    let token = radio::token(sid);
    if token.is_empty() {
        return Err(api::Error {
            status: 403,
            ..Default::default()
        });
    }
    body["owner_token"] = token.into();
    api::send("PATCH", &format!("/api/stations/{sid}"), body).await?;
    radio::load_stations().await;
    Ok(())
}

fn membership_rows() {
    let track = STATE.with_borrow(|st| st.adding.clone());
    let list = id("addToStationList");
    clear(&list);
    let mut filters = false;
    for station in owned() {
        if station["source_type"] != "list" {
            filters = true;
            continue;
        }
        let sid = s(&station["station_id"]);
        let item = el("li", "", "");
        item.set_inner_html(r#"<label class="add-station-row"><input type="checkbox" class="add-station-check"><span class="add-station-mark" aria-hidden="true"><svg viewBox="0 0 24 24"><path d="m5.5 12.5 4 4 9-9"/></svg></span><span class="add-station-name"></span><span class="add-station-meta tabular"></span></label>"#);
        let ids = array(&station["track_ids"]);
        let pending = STATE.with_borrow(|st| st.saving.contains(sid));
        if let Some(input) = first(&item, "input") {
            let input = input.unchecked_into::<HtmlInputElement>();
            put(&input, "data-station-id", sid);
            input.set_checked(ids.iter().any(|v| v == &track));
            input.set_disabled(pending || !radio::connected());
            put(&input, "aria-busy", &pending.to_string());
        }
        if let Some(name) = first(&item, ".add-station-name") {
            name.set_text_content(station["name"].as_str());
        }
        if let Some(meta) = first(&item, ".add-station-meta") {
            meta.set_text_content(Some(&plural(ids.len(), "song")));
        }
        append(&list, &item);
    }
    show("addToStationFilterNote", filters);
    show("addToStationSaveNote", list.child_element_count() > 0);
}
pub fn add_to_station(track_id: &str) {
    if owned().is_empty() {
        new_list(track_id);
        return;
    }
    let Some(track) = lookup(track_id) else {
        return;
    };
    STATE.with_borrow_mut(|st| {
        st.adding = track_id.into();
        st.membership = None;
    });
    text("addToStationTrack", &format!("“{}”", title(&track)));
    text("addToStationStatus", "");
    membership_rows();
    router::open(ADD);
    let list = id("addToStationList");
    focus(
        &first(&list, "input:not(:checked):enabled")
            .or_else(|| first(&list, "input:enabled"))
            .unwrap_or_else(|| id("addToStationNew")),
    );
}

fn reverse(mut change: Change) {
    change.add = !change.add;
    membership(change, true);
}

fn membership(change: Change, undo: bool) {
    if !STATE.with_borrow_mut(|st| st.saving.insert(change.station.clone())) {
        return;
    }
    let Some(station) = owned()
        .into_iter()
        .find(|v| v["station_id"] == change.station)
    else {
        STATE.with_borrow_mut(|st| {
            st.saving.remove(&change.station);
        });
        return;
    };
    STATE.with_borrow_mut(|st| st.membership = None);
    text("addToStationStatus", "Saving…");
    spawn_local(async move {
        let key = if change.add {
            "add_track_id"
        } else {
            "remove_track_id"
        };
        let result = patch(&change.station, json!({(key):change.track})).await;
        STATE.with_borrow_mut(|st| {
            st.saving.remove(&change.station);
        });
        let open = is_open(ADD) && STATE.with_borrow(|st| st.adding == change.track);
        if open {
            membership_rows();
            focus_first(
                &id("addToStationList"),
                &format!(r#"[data-station-id="{}"]"#, change.station),
            );
        }
        let name = s(&station["name"]);
        let title = lookup(&change.track)
            .as_ref()
            .map(title)
            .unwrap_or_else(|| "this song".into());
        let ok = result.is_ok();
        let message = match result {
            Err(e) => problem(&e),
            Ok(_) if change.add => format!("Added “{title}” to “{name}”."),
            Ok(_) => format!("Removed “{title}” from “{name}”."),
        };
        if open {
            text("addToStationStatus", &message);
            if ok && !undo {
                STATE.with_borrow_mut(|st| st.membership = Some(change));
                append(
                    &id("addToStationStatus"),
                    &button("Undo", "button-quiet sheet-status-action", "undo-add"),
                );
            }
        } else if ok && !undo {
            notify_action(&message, "Undo", move || reverse(change));
        } else {
            notify(&message);
        }
    });
}

pub(super) fn listen(sid: &str) {
    radio::open(sid);
    if active() {
        router::navigate("/");
    }
}

fn station_click(e: Event) {
    let Some(control) = target(&e, "[data-lib]") else {
        return;
    };
    let Some(tile) = target(&e, "[data-station-id]") else {
        return;
    };
    let sid = prop(&tile, "data-station-id");
    match prop(&control, "data-lib").as_str() {
        "open-radio" => router::navigate("/"),
        "listen" => {
            let mouse = e.unchecked_ref::<MouseEvent>();
            if mouse.button() != 0
                || mouse.ctrl_key()
                || mouse.alt_key()
                || mouse.meta_key()
                || mouse.shift_key()
            {
                return;
            }
            e.prevent_default();
            if radio::connected() {
                listen(&sid);
            }
        }
        "edit" => edit_station(&sid),
        "station-menu" => {
            if let Some(station) = owned().iter().find(|v| v["station_id"] == sid) {
                cards::menu(
                    &control,
                    s(&station["name"]),
                    &[summary(station)],
                    &[
                        ("share", "Copy listen-only link".into()),
                        ("delete", "Delete station".into()),
                    ],
                    None,
                );
            }
        }
        "undo-delete" => {
            STATE.with_borrow_mut(|st| {
                st.pending.remove(&sid);
            });
            repaint();
            focus_first(
                &id("savedStationList"),
                &format!(r#"[data-station-id="{sid}"] [data-control=edit]"#),
            );
            notify("Station restored.");
        }
        "retry-delete" => {
            delete(&sid);
            commit();
        }
        _ => {}
    }
}

fn chooser_click(e: Event) {
    if STATE.with_borrow(|st| st.busy) {
        return;
    }
    let track = STATE.with_borrow(|st| st.choice.clone());
    if let Some(choice) = target(&e, "[data-station-kind]") {
        match prop(&choice, "data-station-kind").as_str() {
            "temporary" => start_temporary(&track),
            "list" => {
                router::close(CHOOSER);
                new_list(&track);
            }
            "filter" => {
                router::close(CHOOSER);
                editor::filter(false);
            }
            _ => {}
        }
    } else if let Some(control) = target(&e, "[data-lib]") {
        match prop(&control, "data-lib").as_str() {
            "destroy" => {
                if !control.has_attribute("data-armed") {
                    put(&control, "data-armed", "");
                    class(&control, "is-danger", true);
                    control.set_text_content(Some(&format!(
                        "{} for good?",
                        control.text_content().unwrap_or_default()
                    )));
                    return;
                }
                spawn_local(free_slot(control));
            }
            "retry-temp" => start_temporary(&track),
            _ => {}
        }
    }
}

pub(super) fn init() {
    click("newStation", |_| new_station());
    click("libraryJumpStations", |e| {
        e.prevent_default();
        expand(true);
    });
    click("stationsToggle", |_| {
        expand(prop(&id("stationsToggle"), "aria-expanded") != "true")
    });
    for name in ["newStationClose", "newStationCancel"] {
        click(name, |_| {
            if !STATE.with_borrow(|st| st.busy) {
                router::close(CHOOSER);
            }
        });
    }
    on(&id(CHOOSER), "cancel", |e| {
        if STATE.with_borrow(|st| st.busy) {
            e.prevent_default();
        }
    });
    click(CHOOSER, chooser_click);
    click("savedStationList", |e| {
        if target(&e, "[data-lib=retry-stations]").is_some() {
            spawn_local(radio::load_stations());
        } else {
            station_click(e);
        }
    });
    on(&document(), "click", |e| {
        if STATE.with_borrow(|st| !st.pending.is_empty())
            && target(&e, "[data-keep-notice]").is_none()
        {
            Timeout::new(0, commit).forget();
        }
    });
    for name in ["zak-before-route", "pagehide"] {
        on(&window(), name, |_| commit());
    }
    on(&document(), "visibilitychange", |_| {
        if document().hidden() {
            commit();
        }
    });
    on(&id("addToStationList"), "change", |e| {
        if let Some(input) = target(&e, "input") {
            let change = Change {
                station: prop(&input, "data-station-id"),
                track: STATE.with_borrow(|st| st.adding.clone()),
                add: input.unchecked_ref::<HtmlInputElement>().checked(),
            };
            flag(&input, "disabled", true);
            put(&input, "aria-busy", "true");
            membership(change, false);
        }
    });
    click("addToStationStatus", |e| {
        if target(&e, "[data-lib=undo-add]").is_some()
            && let Some(change) = STATE.with_borrow_mut(|st| st.membership.take())
        {
            reverse(change);
        }
    });
    click("addToStationNew", |_| {
        let track = STATE.with_borrow(|st| st.adding.clone());
        router::close(ADD);
        new_list(&track);
    });
    on(&id(ADD), "close", |_| {
        if let Some(change) = STATE.with_borrow_mut(|st| st.membership.take()) {
            let message = id("addToStationStatus")
                .first_child()
                .and_then(|n| n.text_content())
                .unwrap_or_default();
            notify_action(&message, "Undo", move || reverse(change));
        }
    });
}
