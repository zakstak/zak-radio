//! The two station types keep different editable data. Only explicit lists
//! send track IDs. Filter stations keep live words and a server-side filter.
use super::*;
const DIALOG: &str = "stationEditorDialog";
const NAME: &str = "stationEditorName";
const SEARCH: &str = "stationEditorSearch";
const QUERY: &str = "stationEditorQuery";
const MODE: &str = "stationEditorMode";
const ERROR: &str = "stationEditorError";
const DISCARD: &str = "stationEditorDiscard";

enum Source {
    List {
        members: Vec<String>,
        limit: usize,
    },
    Filter {
        shown: Vec<String>,
        query: String,
        note: String,
    },
}

struct Editor {
    source: Source,
    station_id: String,
    initial: Value,
    saving: bool,
    attempt: Option<(String, String)>,
    opener: Option<Element>,
}
thread_local! { static EDITOR:RefCell<Option<Editor>>=const{RefCell::new(None)}; }

impl Editor {
    fn body(&self) -> Value {
        let random = first(&id("stationEditorRandom"), "input:checked")
            .map(|input| prop(&input, "value"))
            .unwrap_or_else(|| "deck".into());
        let mut body = json!({"name":input(NAME).value().trim(),"skip_disliked":input("stationEditorSkip").checked(),"random_mode":random});
        match &self.source {
            Source::List { members, .. } => body["track_ids"] = json!(members),
            Source::Filter { .. } => {
                body["filter_query"] = json!(input(QUERY).value().trim());
                body["filter_mode"] = json!(select(MODE).value());
            }
        }
        body
    }
    fn dirty(&self) -> bool {
        self.initial != self.body()
    }
}

fn list_name(members: &[String]) -> String {
    members
        .first()
        .and_then(|t| radio::track(t))
        .map(|t| title(&t))
        .filter(|title| title != "Untitled")
        .map(|title| format!("{title} and more").chars().take(80).collect())
        .unwrap_or_else(|| "Hand-picked mix".into())
}

fn default_name(query: &str, mode: &str) -> String {
    let words = query.replace(['"', '“', '”'], "");
    let words = words.trim();
    if words.is_empty() {
        return if mode == "all" {
            "Library mix".into()
        } else {
            label(mode).into()
        };
    }
    let name = if mode == "all" {
        let mut chars = words.chars();
        let first = chars.next().unwrap_or_default().to_uppercase();
        format!("{first}{} radio", chars.as_str())
    } else {
        format!("{}: {words}", label(mode))
    };
    name.chars().take(80).collect()
}

fn editor_mode(is_list: bool) {
    text(
        "stationEditorKind",
        if is_list {
            "Hand-picked station"
        } else {
            "Filter station"
        },
    );
    text(
        "stationEditorTitle",
        if is_list {
            "New hand-picked station"
        } else {
            "New filter station"
        },
    );
    show("stationEditorList", is_list);
    show("stationEditorFilter", !is_list);
}

fn open(source: Source, station: Option<&Value>, query: &str, mode: &str) {
    if EDITOR.with_borrow(|e| e.as_ref().is_some_and(|e| e.saving)) {
        return;
    }
    // The editor can be opened directly from Radio, before the first Library visit.
    LIBRARY.with_borrow_mut(Library::sync);
    let editing = station.is_some();
    let station = station.unwrap_or(&Value::Null);
    let name = if editing {
        s(&station["name"]).to_owned()
    } else {
        match &source {
            Source::List { members, .. } => list_name(members),
            Source::Filter { .. } => default_name(query, mode),
        }
    };
    let mut editor = Editor {
        source,
        station_id: s(&station["station_id"]).to_owned(),
        initial: Value::Null,
        attempt: None,
        saving: false,
        opener: document().active_element(),
    };
    editor_mode(matches!(&editor.source, Source::List { .. }));
    show("stationEditorKind", editing);
    select_view(matches!(&editor.source, Source::List { members, .. } if !members.is_empty()));
    if editing {
        text("stationEditorTitle", &format!("Edit “{name}”"));
    }
    input(NAME).set_value(&name);
    input(SEARCH).set_value("");
    input(QUERY).set_value(query);
    select(MODE).set_value(if mode.is_empty() { "all" } else { mode });
    input("stationEditorSkip").set_checked(station["skip_disliked"] == true);
    for radio in all(&id("stationEditorRandom"), "input") {
        let radio = radio.unchecked_into::<HtmlInputElement>();
        radio.set_checked(radio.value() == station["random_mode"].as_str().unwrap_or("deck"));
    }
    text(
        "stationEditorSave",
        if editing {
            "Save changes"
        } else {
            "Create station"
        },
    );
    text("stationEditorStatus", "");
    text("stationEditorAccessStatus", "");
    for name in [
        ERROR,
        DISCARD,
        "stationEditorLinkFallback",
        "stationEditorNotice",
    ] {
        show(name, false);
    }
    show("stationEditorAccess", editing);
    flag(&id("stationEditorAccess"), "open", false);
    input("stationEditorLinkField").set_value("");
    editor.initial = editor.body();
    EDITOR.set(Some(editor));
    busy(false);
    render();
    router::open(DIALOG);
    id(DIALOG).set_scroll_top(0);
    if matches("(pointer: coarse)") {
        focus(&id("stationEditorTitle"));
    } else {
        focus(&id(NAME));
        if !editing {
            input(NAME).select();
        }
    }
}

pub fn new_list(track_id: &str) {
    let members = if track_id.is_empty() {
        vec![]
    } else {
        vec![track_id.into()]
    };
    open(Source::List { members, limit: 8 }, None, "", "all");
}

pub fn edit_station(station_id: &str) {
    let Some(station) = stations::owned()
        .into_iter()
        .find(|station| station["station_id"] == station_id)
    else {
        notify("Listen-only · only its owner can edit this station.");
        return;
    };
    let query = s(&station["filter_query"]);
    let mode = s(&station["filter_mode"]);
    let source = if station["source_type"] == "list" {
        Source::List {
            members: array(&station["track_ids"])
                .iter()
                .map(|v| s(v).to_owned())
                .collect(),
            limit: 8,
        }
    } else {
        Source::Filter {
            shown: vec![],
            query: query.into(),
            note: String::new(),
        }
    };
    open(source, Some(&station), query, mode);
}

pub(super) fn filter(save_shown: bool) {
    let (query, filter, mut shown) = LIBRARY.with_borrow(|lib| {
        if !active() || lib.browsing_downloads() {
            return (String::new(), "all".into(), Vec::new());
        }
        let search = lib.page.query.trim();
        let query = if search.is_empty() {
            lib.page.group.clone()
        } else {
            search.into()
        };
        let ids = lib
            .results
            .hits
            .iter()
            .map(|(i, _)| lib.entries[*i].id().to_owned())
            .collect();
        (query, lib.page.filter.clone(), ids)
    });
    if filter == "mine" && save_shown {
        open(
            Source::List {
                members: shown,
                limit: 8,
            },
            None,
            "",
            "all",
        );
        return;
    }
    let mode = if filter == "mine" { "all" } else { &filter };
    let mut note = String::new();
    if filter == "mine" {
        note = "Filter stations can’t use Your likes, which are kept in this browser.".into();
        if !shown.is_empty() && shown.len() <= 400 {
            note.push_str(" You can keep the songs you liked as a hand-picked station instead.");
        }
    } else if save_shown {
        let matches = LIBRARY.with_borrow(|lib| {
            Results::find(
                &lib.entries,
                &Browse {
                    query: query.clone(),
                    filter: mode.into(),
                    ..Default::default()
                },
            )
            .hits
            .len()
        });
        if matches != shown.len() {
            note = format!(
                "A station of “{query}” would play {}. The current view shows {}.",
                plural(matches, "song"),
                plural(shown.len(), "song")
            );
        }
    }
    if shown.len() > 400 {
        shown.clear();
    }
    open(
        Source::Filter {
            shown,
            query: query.clone(),
            note,
        },
        None,
        &query,
        mode,
    );
}

fn catalog_status() -> String {
    if radio::catalog_failed() {
        "Couldn’t load the library.".into()
    } else {
        "Loading songs…".into()
    }
}

fn filter_preview(lib: &Library, query: &str, shown: &[String], note: &str) {
    let words = input(QUERY).value();
    let p = Browse {
        query: words.clone(),
        filter: select(MODE).value(),
        ..Default::default()
    };
    let mut results = Results::find(&lib.entries, &p);
    if input("stationEditorSkip").checked() {
        results
            .hits
            .retain(|(i, _)| lib.entries[*i].track["disliked"] != true);
    }
    results
        .hits
        .sort_by_key(|(i, m)| std::cmp::Reverse((m.score, lib.entries[*i].date)));
    let n = results.hits.len();
    let message = if lib.entries.is_empty() {
        catalog_status()
    } else if n == 0 {
        "No songs match these words. Try different words or include more songs.".into()
    } else {
        format!(
            "{} {} right now. Songs added later join when they match.",
            plural(n, "song"),
            if n == 1 { "matches" } else { "match" }
        )
    };
    text("stationEditorMatches", &message);
    class(&id("stationEditorMatches"), "is-warning", n == 0);
    let preview = id("stationEditorPreview");
    clear(&preview);
    for (i, _) in results.hits.into_iter().take(4) {
        let entry = &lib.entries[i];
        append(
            &preview,
            &song(entry.id(), Some(entry), SongAction::FilterMatch, None),
        );
    }
    if n > 4 {
        append(
            &preview,
            &el(
                "li",
                "editor-preview-more",
                &format!("and {}", plural(n - 4, "more song")),
            ),
        );
    }
    show("stationEditorPreview", n > 0);
    let notice = if words.trim() == query && !note.is_empty() {
        note
    } else if n == 0 && !shown.is_empty() {
        "You can keep the songs you were looking at instead, as a hand-picked station."
    } else {
        ""
    };
    text("stationEditorNoticeText", notice);
    show("stationEditorNotice", !notice.is_empty());
    show("stationEditorUseShown", !shown.is_empty());
    text(
        "stationEditorUseShown",
        &format!(
            "Make a hand-picked station of the {} shown",
            plural(shown.len(), "song")
        ),
    );
}

enum SongAction {
    Add,
    Remove,
    FilterMatch,
}

fn song(
    track_id: &str,
    entry: Option<&Entry>,
    action: SongAction,
    excerpt: Option<&Results>,
) -> Element {
    let item = el("li", "", "");
    put(&item, "data-track-id", track_id);
    let row = el("div", "editor-song", "");
    let title = entry.map_or("Song no longer in the library", |e| e.title.as_str());
    if let Some(entry) = entry {
        let art = art(&entry.track, "editor-song-art");
        let preview = button("", "editor-song-preview", "preview");
        put(&preview, "data-preview-track", &media(&entry.track));
        put(&preview, "data-title", title);
        append(&art, &preview);
        append(&row, &art);

        let copy = button("", "editor-song-copy", "details");
        put(&copy, "aria-haspopup", "dialog");
        append(&copy, &el("strong", "", title));
        let meta = format!(
            "{} · {}",
            byline(&entry.track),
            time(number(&entry.track["duration"]))
        );
        append(&copy, &el("span", "tabular", &meta));
        append(&copy, &el("span", "editor-details-link", "Song details"));
        append(&row, &copy);
    } else {
        append(&row, &el("span", "editor-missing", title));
    }
    let change = match action {
        SongAction::Add => Some(("Add", "button", "add")),
        SongAction::Remove => Some(("Remove", "button-quiet", "remove")),
        SongAction::FilterMatch => None,
    };
    if let Some((label, style, action)) = change {
        let control = button(label, style, action);
        put(&control, "aria-label", &format!("{label} {title}"));
        append(&row, &control);
    }
    append(&item, &row);
    if let (Some(entry), Some(results)) = (entry, excerpt) {
        cards::editor_excerpt(&item, entry, results);
    }
    item
}

fn select_view(selected: bool) {
    attr(
        "stationEditorBrowse",
        "aria-pressed",
        &(!selected).to_string(),
    );
    attr(
        "stationEditorSelected",
        "aria-pressed",
        &selected.to_string(),
    );
    show("stationEditorCatalog", !selected);
    show("stationEditorMembers", selected);
}

fn list_preview(lib: &Library, members: &[String], limit: usize) {
    text("stationEditorSongCount", &format!("({})", members.len()));
    let selected = id("stationEditorMembers");
    let list = id("stationEditorResults");
    clear(&list);
    clear(&selected);
    if !selected.has_attribute("hidden") {
        if members.is_empty() {
            append(
                &selected,
                &el(
                    "li",
                    "editor-empty",
                    "No songs selected. Choose Browse songs to add one.",
                ),
            );
        }
        for key in members {
            append(
                &selected,
                &song(key, lib.track(key), SongAction::Remove, None),
            );
        }
        return;
    }
    let raw = input(SEARCH).value();
    let p = Browse {
        query: raw.clone(),
        ..Default::default()
    };
    let mut results = Results::find(&lib.entries, &p);
    results.sort(&lib.entries, "match");
    let n = results.hits.len();
    if n == 0 {
        let message = if lib.entries.is_empty() {
            catalog_status()
        } else {
            format!("No songs match “{raw}”.")
        };
        append(&list, &el("li", "editor-empty", &message));
        return;
    }
    let mut label = if n > limit {
        format!("Showing {limit} of {}", results.count())
    } else {
        results.count()
    };
    if members.is_empty() {
        label.push_str(" · Add at least one song");
    }
    append(&list, &el("li", "editor-results-count field-hint", &label));
    for &(i, hit) in results.hits.iter().take(limit) {
        let entry = &lib.entries[i];
        append(
            &list,
            &song(
                entry.id(),
                Some(entry),
                if members.iter().any(|key| key == entry.id()) {
                    SongAction::Remove
                } else {
                    SongAction::Add
                },
                (hit.fields & 48 != 0).then_some(&results),
            ),
        );
    }
    if n > limit {
        let item = el("li", "editor-results-more", "");
        append(
            &item,
            &button(
                &format!("Show more ({} remaining)", n - limit),
                "button",
                "more",
            ),
        );
        append(&list, &item);
    }
}

pub(super) fn render() {
    EDITOR.with_borrow(|e| {
        let Some(editor) = e else {
            return;
        };
        LIBRARY.with_borrow(|lib| match &editor.source {
            Source::Filter { shown, query, note } => filter_preview(lib, query, shown, note),
            Source::List { members, limit } => list_preview(lib, members, *limit),
        });
    });
    cards::sync_playback();
}

fn song_click(e: Event) {
    let Some(control) = target(&e, "[data-lib]") else {
        return;
    };
    let action = prop(&control, "data-lib");
    let key = target(&e, "[data-track-id]")
        .map(|n| prop(&n, "data-track-id"))
        .unwrap_or_default();
    if action == "preview" {
        if let Some(track) = radio::track(&key) {
            select_preview(track, true);
        }
        return;
    }
    if action == "details" {
        if let Some(track) = radio::track(&key) {
            let can_add = EDITOR.with_borrow(|state| {
                matches!(state, Some(Editor { source: Source::List { members, .. }, saving: false, .. }) if !members.contains(&key))
            });
            radio::song_details(&track, can_add);
        }
        return;
    }
    if control.id() == "stationEditorAddSong" {
        router::close("queueDetails");
    }
    let in_selection = target(&e, "#stationEditorMembers").is_some();
    let changed = EDITOR.with_borrow_mut(|state| {
        let Some(Editor {
            source: Source::List { members, limit },
            saving: false,
            ..
        }) = state
        else {
            return None;
        };
        match action.as_str() {
            "more" => {
                let previous = *limit;
                *limit += 16;
                Some(previous)
            }
            "add" if !members.contains(&key) => {
                members.push(key.clone());
                if input(NAME).value() == "Hand-picked mix" {
                    input(NAME).set_value(&list_name(members));
                }
                Some(0)
            }
            "remove" => {
                let i = members.iter().position(|id| id == &key)?;
                members.remove(i);
                Some(i.min(members.len().saturating_sub(1)))
            }
            _ => None,
        }
    });
    let Some(focus_index) = changed else { return };
    render();
    show(ERROR, false);
    let _ = id(SEARCH).remove_attribute("aria-invalid");
    match action.as_str() {
        "more" => {
            if let Some(node) = all(&id("stationEditorResults"), "[data-track-id]").get(focus_index)
            {
                node.scroll_into_view_with_bool(true);
                focus_first(node, "button");
            }
        }
        "remove" | "add" => {
            let title = radio::track(&key)
                .as_ref()
                .map(title)
                .unwrap_or_else(|| "this song".into());
            let verb = if action == "remove" {
                "Removed"
            } else {
                "Added"
            };
            text("stationEditorStatus", &format!("{verb} “{title}”."));
            if in_selection {
                focus(
                    all(&id("stationEditorMembers"), "[data-lib=remove]")
                        .get(focus_index)
                        .unwrap_or(&id("stationEditorBrowse")),
                );
            } else {
                focus_first(
                    &id("stationEditorResults"),
                    &format!(r#"[data-track-id="{key}"] :is([data-lib=add],[data-lib=remove])"#),
                );
            }
        }
        _ => {}
    }
}

fn fail(message: &str, field: &str) {
    text(ERROR, message);
    show(ERROR, true);
    if field.is_empty() {
        append(&id(ERROR), &button("Try again", "button", "retry"));
        focus_first(&id(ERROR), "button");
    } else {
        put(&id(field), "aria-invalid", "true");
        id(field).scroll_into_view_with_bool(true);
        focus(&id(field));
    }
}
fn busy(value: bool) {
    attr("stationEditor", "aria-busy", &value.to_string());
    for node in all(&id("stationEditor"), "button,input,select") {
        flag(&node, "disabled", value);
    }
    text("stationEditorStatus", if value { "Saving…" } else { "" });
}
fn finish() {
    let previous = EDITOR.take().and_then(|e| e.opener);
    input("stationEditorLinkField").set_value("");
    router::close(DIALOG);
    if let Some(previous) = previous
        && previous.is_connected()
    {
        focus(&previous);
    } else if active() {
        focus(&id("newStation"));
    }
}
fn cancel() {
    let (saving, dirty) = EDITOR.with_borrow(|st| {
        st.as_ref()
            .map_or((false, false), |e| (e.saving, e.dirty()))
    });
    if saving {
        return;
    }
    if !dirty {
        finish();
        return;
    }
    let ask = id(DISCARD).has_attribute("hidden");
    show(DISCARD, ask);
    if ask {
        id(DISCARD).scroll_into_view();
        focus(&id("stationEditorKeep"));
    } else {
        focus(&id(NAME));
    }
}

async fn save() {
    let Some((mut body, initial, mut sid, is_list)) = EDITOR.with_borrow(|st| {
        st.as_ref().filter(|e| !e.saving).map(|e| {
            (
                e.body(),
                e.initial.clone(),
                e.station_id.clone(),
                matches!(e.source, Source::List { .. }),
            )
        })
    }) else {
        return;
    };
    show(ERROR, false);
    if s(&body["name"]).is_empty() {
        fail("Give the station a name.", NAME);
        return;
    }
    if is_list && array(&body["track_ids"]).is_empty() {
        select_view(false);
        render();
        fail("Add at least one song.", SEARCH);
        return;
    }
    if !is_list
        && id("stationEditorMatches")
            .class_list()
            .contains("is-warning")
    {
        fail(
            "No songs match these words yet. Change the search words or what to include.",
            QUERY,
        );
        return;
    }
    EDITOR.with_borrow_mut(|st| {
        if let Some(e) = st {
            e.saving = true;
        }
    });
    busy(true);
    let created = sid.is_empty();
    let name = s(&body["name"]).to_string();
    let result = if created {
        // Retrying after a lost response must return the original station.
        let (key, token, retry) = EDITOR.with_borrow_mut(|st| {
            let e = st.as_mut().expect("open editor");
            let retry = e.attempt.is_some();
            let (key, token) = e.attempt.get_or_insert_with(|| (random(16), random(24)));
            (key.clone(), token.clone(), retry)
        });
        let mut request = body.clone();
        request["source_type"] = json!(if is_list { "list" } else { "filter" });
        request["idempotency_key"] = key.into();
        request["owner_token"] = token.into();
        match api::send("POST", "/api/stations", request).await {
            Ok(result) => {
                sid = s(&result["station_id"]).into();
                radio::own(&sid, s(&result["owner_token"]));
                EDITOR.with_borrow_mut(|st| {
                    if let Some(e) = st {
                        e.station_id = sid.clone();
                    }
                });
                if retry {
                    stations::patch(&sid, body.take()).await
                } else {
                    radio::load_stations().await;
                    Ok(())
                }
            }
            Err(e) => Err(e),
        }
    } else {
        stations::patch(&sid, body).await
    };
    busy(false);
    if let Err(error) = result {
        EDITOR.with_borrow_mut(|st| {
            if let Some(e) = st {
                e.saving = false;
            }
        });
        if error.limit > 0 {
            fail(
                &format!(
                    "The limit of {} stations has been reached. End or delete a station to make room.",
                    error.limit
                ),
                "",
            );
        } else {
            fail(&problem(&error), "");
        }
        return;
    }
    finish();
    if active() {
        stations::expand(true);
        if let Some(tile) = first(
            &id("savedStationList"),
            &format!(r#"[data-station-id="{sid}"]"#),
        ) {
            focus(&tile);
            class(&tile, "is-highlighted", true);
            tile.scroll_into_view();
            Timeout::new(1800, move || class(&tile, "is-highlighted", false)).forget();
        }
    }
    if created {
        notify_action(&format!("Created “{name}”."), "Listen", move || {
            stations::listen(&sid)
        });
    } else {
        notify_action(&format!("Saved “{name}”."), "Undo", move || {
            spawn_local(async move {
                let old = s(&initial["name"]).to_owned();
                match stations::patch(&sid, initial).await {
                    Ok(()) => notify(&format!("Restored “{old}”.")),
                    Err(error) => notify(&problem(&error)),
                }
            })
        });
    }
}

async fn share(private: bool) {
    let Some(sid) = EDITOR.with_borrow(|state| state.as_ref().map(|e| e.station_id.clone())) else {
        return;
    };
    let token = radio::token(&sid);
    if sid.is_empty() || (private && token.is_empty()) {
        fail("This device can’t edit this station anymore.", "");
        return;
    }
    show("stationEditorLinkFallback", false);
    let (label, url, message) = if private {
        (
            "Private edit link (keep it to yourself)",
            format!("{}/library#edit={sid}.{token}", origin()),
            "Private edit link copied. Open it on your other device to edit the station there. Keep it to yourself. Anyone with it can change or delete the station.",
        )
    } else {
        (
            "Listen-only link",
            format!("{}/?station={sid}", origin()),
            "Listen-only link copied. People with it can listen but can’t change the station.",
        )
    };
    let copied = copy(&url).await;
    if !EDITOR.with_borrow(|st| st.as_ref().is_some_and(|e| e.station_id == sid)) {
        return;
    }
    if copied {
        text("stationEditorAccessStatus", message);
    } else {
        text("stationEditorLinkLabel", label);
        input("stationEditorLinkField").set_value(&url);
        show("stationEditorLinkFallback", true);
        focus(&id("stationEditorLinkField"));
        input("stationEditorLinkField").select();
    }
}

pub(super) fn init() {
    click("librarySaveFilter", |_| filter(true));
    for name in ["stationEditorClose", "stationEditorCancel"] {
        click(name, |_| cancel());
    }
    on(&id(DIALOG), "cancel", |e| {
        e.prevent_default();
        cancel();
    });
    on(&id(DIALOG), "close", |_| {
        if EDITOR.with_borrow(|st| st.as_ref().is_some_and(Editor::dirty)) {
            router::open(DIALOG);
            show(DISCARD, true);
            focus(&id("stationEditorKeep"));
        }
    });
    click("stationEditorDiscardConfirm", |_| finish());
    click("stationEditorKeep", |_| {
        show(DISCARD, false);
        focus(&id(NAME));
    });
    click("stationEditorShare", |_| spawn_local(share(false)));
    click("stationEditorTransfer", |_| spawn_local(share(true)));
    click("stationEditorUseShown", |_| {
        EDITOR.with_borrow_mut(|state| {
            if let Some(editor) = state
                && let Source::Filter { shown, .. } = &editor.source
            {
                editor.source = Source::List {
                    members: shown.clone(),
                    limit: 8,
                };
            }
        });
        editor_mode(true);
        select_view(true);
        render();
        show(ERROR, false);
        focus(&id("stationEditorTitle"));
    });
    for name in [QUERY, SEARCH, NAME] {
        on(&id(name), "input", move |_| {
            show(ERROR, false);
            let _ = id(name).remove_attribute("aria-invalid");
            if name == SEARCH {
                EDITOR.with_borrow_mut(|st| {
                    if let Some(Editor {
                        source: Source::List { limit, .. },
                        ..
                    }) = st
                    {
                        *limit = 8;
                    }
                });
            }
            if name != NAME {
                render();
            }
        });
        if name != NAME {
            on(&id(name), "keydown", move |e| {
                if e.unchecked_ref::<KeyboardEvent>().key() == "Enter" {
                    e.prevent_default();
                    if name == SEARCH
                        && let Some(details) =
                            first(&id("stationEditorResults"), "[data-lib=details]")
                    {
                        details.scroll_into_view_with_bool(false);
                        focus(&details);
                    }
                }
            });
        }
    }
    for name in [MODE, "stationEditorSkip"] {
        on(&id(name), "change", |_| render());
    }
    for (name, selected) in [
        ("stationEditorBrowse", false),
        ("stationEditorSelected", true),
    ] {
        click(name, move |_| {
            select_view(selected);
            render();
            id(DIALOG).set_scroll_top(0);
        });
    }
    on(&id("queueDetails"), "close", |_| {
        // A live update can replace the button the browser would refocus.
        if !is_open(DIALOG)
            || is_open("queueDetails")
            || id(DIALOG).matches(":focus-within").unwrap_or(false)
        {
            return;
        }
        let key = prop(&id("queueDetails"), "data-track-id");
        let list = if id("stationEditorList").has_attribute("hidden") {
            "stationEditorPreview"
        } else {
            "stationEditorList"
        };
        let selector = format!(r#"[data-track-id="{key}"] [data-lib=details]"#);
        focus(&first(&id(list), &selector).unwrap_or_else(|| id("stationEditorTitle")));
    });
    click("stationEditorAddSong", song_click);
    click("stationEditorList", song_click);
    click("stationEditorPreview", song_click);
    click(ERROR, |e| {
        if target(&e, "[data-lib=retry]").is_some() {
            spawn_local(save());
        }
    });
    on(&id("stationEditor"), "submit", |e| {
        e.prevent_default();
        spawn_local(save());
    });
}
