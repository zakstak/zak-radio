use super::*;
use crate::dom::toggle;
use crate::player::Owner;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::JsFuture;
use web_sys::{Element, HtmlInputElement};

fn disabled(name: &str, value: bool) {
    toggle(&id(name), "disabled", value);
}
fn input(name: &str) -> HtmlInputElement {
    id(name).unchecked_into()
}
fn songs(count: usize) -> String {
    if count == 1 {
        "1 song".into()
    } else {
        format!("{count} songs")
    }
}
pub(crate) fn fallback() {
    crate::covers::clear_stage();
    class(&id("cover"), "hidden", true);
    class(&id("emptyCover"), "hidden", false);
    class(&id("emptyCover"), "grid", true);
    let tint = crate::covers::sleeve::paint(&id("emptyCover"), &current_id());
    style(&document().document_element().unwrap(), "--art-tint", tint);
}
fn clamp() {
    let title = id("title");
    class(&title, "is-clamped", false);
    let line_height = window()
        .get_computed_style(&title)
        .ok()
        .flatten()
        .and_then(|s| s.get_property_value("line-height").ok())
        .and_then(|v| v.trim_end_matches("px").parse::<f64>().ok())
        .unwrap_or(36.);
    let long = title.get_bounding_client_rect().height() > 4.5 * line_height;
    let expanded = id("titleToggle").get_attribute("aria-expanded").as_deref() == Some("true");
    show("titleToggle", long);
    text(
        "titleToggle",
        if expanded {
            "Show less"
        } else {
            "Show full title"
        },
    );
    class(&title, "is-clamped", long && !expanded);
}
fn facts(track: &Value, facts: &Element) {
    let kb = number(&track["audio_bytes"]) / 1024.;
    let size = if kb < 1. {
        "<1 KB".into()
    } else if kb < 102.4 {
        format!("{kb:.0} KB")
    } else {
        format!("{:.1} MB", kb / 1024.)
    };
    let source = string(&track["source"]);
    let provider = match source {
        "musicgen" => "MusicGen".into(),
        "stable_audio" => "Stable Audio".into(),
        "aiva" => "AIVA".into(),
        _ => {
            let mut chars = source.chars();
            chars.next().map_or_else(String::new, |c| {
                format!("{}{}", c.to_uppercase(), chars.as_str())
            })
        }
    };
    facts.set_text_content(None);
    for (term, value) in [
        ("Artist", string(&track["artist"]).to_owned()),
        ("Collection", group(track)),
        ("Length", time(number(&track["duration"]))),
        ("Made with", provider),
        ("File size", size),
    ] {
        if value.is_empty() {
            continue;
        }
        let row = el("div", "", "");
        append(&row, &el("dt", "", term));
        append(&row, &el("dd", "tabular", &value));
        append(facts, &row);
    }
}
// The queue and station editor can inspect any song without changing Radio.
pub(crate) fn song_details(track: &Value, can_add: bool) {
    let name = title(track);
    text("queueDetailsTitle", &name);
    facts(track, &id("queueDetailsFacts"));
    let notes = string(&track["summary"]).trim();
    text("queueDetailsNotes", notes);
    show("queueDetailsNotes", !notes.is_empty());
    attr("queueDetailsDownload", "href", &media(track));
    show("queueDetailsDownload", !can_add);
    show("stationEditorAddSong", can_add);
    attr(
        "stationEditorAddSong",
        "data-track-id",
        string(&track["id"]),
    );

    // Give each opening its own nodes. Late responses cannot replace another song.
    let container = id("queueDetailsText");
    container.set_text_content(None);
    let copy = el("p", "prompt-copy", "Loading description…");
    let meta = el("details", "prompt-meta", "");
    toggle(&meta, "hidden", true);
    append(&container, &copy);
    append(&container, &meta);
    let path = format!("/api/track/{}?kind=", encode(string(&track["id"])));
    if track["has_lyrics"] == true {
        let lyrics = el("details", "prompt-meta", "");
        append(&lyrics, &el("summary", "", "Lyrics"));
        let lines = el("p", "prompt-copy", "Loading lyrics…");
        append(&lyrics, &lines);
        append(&container, &lyrics);
        let url = format!("{path}lyrics");
        spawn_local(async move {
            let result = api::get(&url).await;
            lines.set_text_content(Some(match &result {
                Ok(data) => string(&data["lyrics"]),
                Err(_) => "Couldn’t load lyrics. Reopen song details to try again.",
            }));
        });
    }
    spawn_local(async move {
        let Ok(data) = api::get(&format!("{path}prompt")).await else {
            copy.set_text_content(Some(
                "Couldn’t load the description. Reopen song details to try again.",
            ));
            return;
        };
        let fields = el("dl", "track-facts prompt-meta-list", "");
        let description = lyrics::describe(string(&data["prompt"]), &name, &fields);
        copy.set_text_content(Some(description.trim()));
        toggle(&copy, "hidden", description.trim().is_empty());
        if fields.child_element_count() > 0 {
            append(&meta, &el("summary", "", "Creation details"));
            append(&meta, &fields);
            toggle(&meta, "hidden", false);
        }
    });
    router::open("queueDetails");
    id("queueDetails").set_scroll_top(0);
    focus(&id("queueDetailsTitle"));
}

fn song(track: &Value) {
    let key = string(&track["id"]);
    let name = title(track);
    attr("radioView", "data-state", "ready");
    class(&id("coverSurface"), "skeleton", false);
    show("radioErrorActions", false);
    text("title", &name);
    class(&id("title"), "is-long", name.chars().count() > 36);
    class(
        &id("nowPlaying"),
        "has-long-title",
        name.chars().count() > 36,
    );
    attr("titleToggle", "aria-expanded", "false");
    clamp();
    text("source", string(&track["artist"]));
    show("source", !string(&track["artist"]).is_empty());
    text(
        "details",
        &[group(track), time(number(&track["duration"]))]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" · "),
    );
    attr("download", "href", &media(track));
    attr("download", "download", &format!("{name}.mp3"));
    let _ = id("download").remove_attribute("aria-disabled");
    if track["has_cover"] == true {
        class(&id("cover"), "hidden", false);
        class(&id("emptyCover"), "hidden", true);
        class(&id("emptyCover"), "grid", false);
        crate::covers::load(&id("cover"), &cover(track));
    } else {
        fallback();
    }
    facts(track, &id("trackFacts"));
    attr("radioView", "data-track-id", key);
    attr("radioView", "data-catalog", &catalog_revision());
    toggle(&id("radioView"), "data-seekable", seekable());
    attr(
        "radioView",
        "data-lyrics",
        if track["has_lyrics"] == true || track["has_synced_lyrics"] == true {
            "available"
        } else {
            "none"
        },
    );
    lyrics::load(track);
    layout();
}
pub(super) fn layout() {
    let desktop = window()
        .match_media("(min-width: 768px) and (min-height: 501px)")
        .ok()
        .flatten()
        .is_some_and(|m| m.matches());
    let list = id("radioQueue");
    if desktop {
        if list.parent_element() != Some(id("radioSecondary")) {
            let _ = id("radioSecondary").prepend_with_node_1(&list);
        }
    } else if list.previous_element_sibling() != Some(id("radioSide")) {
        let _ = id("radioSide").after_with_node_1(&list);
    }
    show("lyricsOpen", lyrics::available());
    show("lyricsQuickOpen", lyrics::available() && !desktop);
    clamp();
}
fn failed(code: u16) {
    let (message, note) = match code {
        404 => (
            "Station not available",
            "It may have ended, expired, or been deleted.",
        ),
        500..=599 => ("Zak Radio is having trouble", "Try again in a moment."),
        _ if !window().navigator().on_line() => (
            "You’re offline",
            "Radio reconnects when you’re back online.",
        ),
        _ => (
            "Can’t reach Zak Radio",
            "Check your connection and try again.",
        ),
    };
    attr("radioView", "data-state", "error");
    attr("radioView", "data-track-id", "");
    class(&id("coverSurface"), "skeleton", false);
    fallback();
    text("title", message);
    text("details", note);
    show("source", false);
    show("titleToggle", false);
    show("radioErrorActions", true);
    show("radioMainStation", selected() != "main");
    let _ = id("download").remove_attribute("href");
    attr("download", "aria-disabled", "true");
    if player::owner() == Owner::Radio {
        player::stop();
    }
}
pub(super) fn connection() {
    let (status, label, note) = if !window().navigator().on_line() {
        (
            "offline",
            "Offline",
            "Radio reconnects when you’re back online.",
        )
    } else if !connected() {
        (
            "lost",
            "Reconnecting…",
            "Station controls return when the connection is back.",
        )
    } else if read(|r| r.station.is_null() && r.failure.is_none()) {
        ("connecting", "Connecting…", "Connecting to the station.")
    } else if !stream::live() {
        (
            "degraded",
            "Connected",
            "Live updates paused. The station refreshes every few seconds instead.",
        )
    } else {
        (
            "connected",
            "Connected",
            "Station changes arrive as they happen.",
        )
    };
    attr("connection", "data-state", status);
    attr("connection", "title", note);
    text("connectionText", label);
    let listeners = read(|r| r.listeners);
    show("stationPresence", listeners.is_some());
    if let Some(n) = listeners {
        text(
            "presenceCount",
            &if n <= 1 {
                "Just you tuned in".into()
            } else {
                format!("{n} tuned in")
            },
        );
    }
}
pub(super) fn listener() {
    let s = station();
    let main = selected() == "main";
    let waiting = read(|r| r.intent == Intent::Waiting);
    let listening = hearing();
    let ready = !s.is_null() && !current_id().is_empty() && count() > 0;
    if (router::path() == "/" || listening)
        && let Some(track) = current()
    {
        let name = title(&track);
        let announcement = if live() {
            format!("Now playing {name}")
        } else if waiting {
            format!("Waiting · {name}")
        } else {
            format!("Paused · {name}")
        };
        text("nowPlayingAnnouncement", &announcement);
    }
    let (action, note) = if !ready {
        ("Listen live", "")
    } else if empty(&s) {
        ("Listen live", "No songs match this station")
    } else if listening {
        (
            "Stop listening",
            if connected() {
                "On this device only"
            } else {
                "Replaying this song until Zak Radio reconnects"
            },
        )
    } else if !connected() {
        ("Listen live", "Connection lost · Radio keeps trying")
    } else if live() {
        ("Listen live", "On this device only")
    } else if control() && !main && number(&s["position"]) < 0.5 {
        (
            "Start and listen",
            "Plays here and starts the station for all",
        )
    } else if control() {
        ("Resume and listen", "Plays here and resumes for everyone")
    } else if waiting {
        (
            "Stop waiting",
            "Waiting · plays here when its owner starts it",
        )
    } else {
        (
            "Listen when it starts",
            "Paused by its owner · only they can start it",
        )
    };
    text("playPauseLabel", action);
    text("listenNote", note);
    show("listenAlternatives", ready && !live() && !control());
    disabled(
        "playPause",
        !ready || empty(&s) || !connected() && !listening,
    );
    class(&id("playPause"), "is-playing", listening || waiting);
    class(&id("playPause"), "is-waiting", waiting);
    class(&id("playIcon"), "hidden", listening || waiting);
    class(&id("pauseIcon"), "hidden", !(listening || waiting));
    // Shared playback leaves the listener's intent unchanged. Someone who
    // was tuned in before a station pause will hear it when it resumes.
    let silent = !live() && read(|r| matches!(r.intent, Intent::Silent | Intent::Stopped));
    class(&id("stationControls"), "is-silent-resume", silent);
    text(
        "stationPauseLabel",
        if live() {
            "Pause station"
        } else if silent {
            "Resume without listening"
        } else {
            "Resume station"
        },
    );
    lyrics::sheet_controls();
}
fn controls(s: &Value, ready: bool) {
    let main = selected() == "main";
    let owned = control();
    let temporary = seekable();
    let (status, tone) = if !connected() {
        ("Reconnecting…", "waiting")
    } else if !ready {
        ("Connecting…", "waiting")
    } else if empty(s) {
        ("No songs match", "paused")
    } else if live() {
        ("Live", "live")
    } else {
        ("Paused", "paused")
    };
    text("stationStatus", status);
    text("liveStation", &label());
    attr(
        "stationSwitch",
        "aria-label",
        &format!("{status}: {}. Change station", label()),
    );
    attr("livePulse", "data-tone", tone);
    show("stationControls", owned && ready);
    show("stationListenOnly", ready && !owned);
    class(&id("stationControls"), "is-temporary", temporary);
    class(&id("stationControls"), "is-main", main);
    class(&id("stationControls"), "is-offline", !connected());
    text(
        "stationControlsTitle",
        if main {
            "For everyone"
        } else if temporary {
            "Your temporary station"
        } else {
            "Your station"
        },
    );
    text(
        "stationControlsNote",
        if !connected() {
            "Unavailable until Zak Radio reconnects"
        } else if main {
            "Affects everyone listening"
        } else {
            "Anyone on Zak Radio can listen · only you can change it"
        },
    );
    let block = !can_skip();
    attr(
        "stationPause",
        "data-action",
        if live() { "pause" } else { "resume" },
    );
    id("stationPauseIcon").set_inner_html(if live() {
        r#"<path d="M9 6v12M15 6v12"></path>"#
    } else {
        r#"<path d="m8 6 10 6-10 6z"></path>"#
    });
    disabled("stationPause", block);
    disabled("next", block);
    attr("next", "aria-disabled", &block.to_string());
    show("stationShareNearby", owned && !main);
    for name in ["temporaryTransport", "temporaryModes"] {
        show(name, temporary);
    }
    for name in ["prev", "back10", "forward10", "repeatOne", "random"] {
        disabled(name, !temporary || block);
    }
    attr(
        "repeatOne",
        "aria-pressed",
        &(s["repeat_one"] == true).to_string(),
    );
    attr(
        "random",
        "aria-pressed",
        &(s["shuffle"] == true).to_string(),
    );
    show("radioOwnerControls", ready && s["saved"] == true);
    show("radioProgramming", owned);
    show("radioSettingsReadOnly", !owned);
    for node in all("#stationRandomMode input") {
        let input = node.unchecked_into::<HtmlInputElement>();
        input.set_checked(s["random_mode"] == input.value());
        input.set_disabled(!owned || !connected());
    }
    let skip = s["skip_disliked"] == true;
    input("stationSkipDisliked").set_checked(skip);
    disabled("stationSkipDisliked", !owned || !connected());
    let mode = if s["random_mode"] == "true_random" {
        "Shuffle with repeats"
    } else {
        "No repeats"
    };
    text("radioSettingsOrder", mode);
    text("radioSettingsSkip", if skip { "On" } else { "Off" });
    text(
        "radioOwnerControlsSummary",
        &format!("{mode}{}", if skip { " · Skips disliked" } else { "" }),
    );
    text(
        "radioProgrammingNote",
        if connected() {
            "Changes affect everyone listening."
        } else {
            "You can change these again when Zak Radio reconnects."
        },
    );
}
fn reactions(track: &Value) {
    let personal = reaction(string(&track["id"]));
    for name in ["like", "dislike"] {
        let count = number(&track[format!("{name}_count")]) as usize;
        attr(name, "aria-pressed", &(personal == name).to_string());
        attr(
            name,
            "title",
            &format!(
                "{count} listener{} {name}d this song",
                if count == 1 { "" } else { "s" }
            ),
        );
        text(&format!("{name}Count"), &count.to_string());
    }
    let skips = number(&track["skip_count"]) as usize;
    text(
        "trackStats",
        &match skips {
            0 => "Never skipped early.".into(),
            1 => "Skipped early 1 time.".into(),
            _ => format!("Skipped early {skips} times."),
        },
    );
    show("trackStats", true);
}
pub(super) fn render() {
    let s = station();
    let current = current();
    let ready = current.is_some();
    connection();
    if let Some(track) = current {
        let stage = id("radioView");
        if stage.get_attribute("data-track-id").as_deref() != Some(string(&track["id"]))
            || stage.get_attribute("data-catalog").as_deref() != Some(&catalog_revision())
            || stage.has_attribute("data-seekable") != seekable()
        {
            song(&track);
        }
        reactions(&track);
    } else if let Some(status) = read(|r| r.failure).or(catalog_failed().then_some(0)) {
        failed(status);
    }
    for name in ["like", "dislike", "addCurrentToStation"] {
        disabled(name, !ready);
    }
    show("toggleDetails", ready);
    listener();
    controls(&s, ready);
    progress();
    queue(&s);
    if id("stationSheet").has_attribute("open") {
        picker();
    }
}
pub(super) fn progress() {
    let (at, duration) = position();
    if duration > 0. {
        player::progress(&id("stationProgress"), at, duration, seekable());
        if id("lyricsSheet").has_attribute("open") {
            player::progress(
                &id("lyricsSheetProgress").first_element_child().unwrap(),
                at,
                duration,
                seekable(),
            );
        }
    }
}
fn queue(s: &Value) {
    let temporary = s["saved"] == false;
    let editable = temporary && control();
    let ids = s[if temporary { "queue" } else { "up_next" }]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let list = id("radioQueueTracks");
    let summary = if s.is_null() {
        "Up next appears when the station is back.".into()
    } else if temporary && !ids.is_empty() {
        format!("{} queued", songs(ids.len()))
    } else if temporary && s["repeat_one"] == true {
        "Nothing queued, so this song repeats.".into()
    } else if temporary && s["shuffle"] == true {
        "Nothing queued, so songs from the whole library play at random.".into()
    } else if temporary {
        "Nothing queued, so the library plays in order, one collection at a time.".into()
    } else if empty(s) {
        "No songs match this station right now.".into()
    } else if s["random_mode"] == "true_random" {
        format!(
            "Shuffle with repeats · any of {} can play next",
            songs(number(&s["eligible"]) as usize)
        )
    } else if ids.is_empty() {
        "No repeats · reshuffling after this song".into()
    } else {
        format!(
            "No repeats · {} left before reshuffling",
            songs(number(&s["remaining"]) as usize)
        )
    };
    text("radioQueueSummary", &summary);
    if editable && ids.is_empty() {
        let link = el("a", "", " Open Library");
        attribute(&link, "href", "/library");
        attribute(&link, "data-route", "/library");
        append(&id("radioQueueSummary"), &link);
    }
    let shown = &ids[..if temporary {
        ids.len()
    } else {
        ids.len().min(8)
    }];
    let key = format!(
        "{}:{editable}:{}:{}",
        selected(),
        catalog_revision(),
        json!(shown)
    );
    if list.get_attribute("data-key").as_deref() == Some(&key) {
        return;
    }
    let focus_row = document()
        .active_element()
        .and_then(|e| e.closest("[data-queue-index]").ok().flatten())
        .and_then(|e| e.get_attribute("data-track-id"));
    attribute(&list, "data-key", &key);
    list.set_text_content(None);
    show("radioNext", false);
    show("radioQueueTracks", !shown.is_empty());
    for (index, key) in shown.iter().enumerate() {
        let Some(track) = track(string(key)) else {
            continue;
        };
        let title = title(&track);
        if index == 0 {
            let preview = id("radioNextArt");
            preview.set_text_content(None);
            append(&preview, &artwork(&track));
            text("radioNextTitle", &title);
            text("radioNextArtist", &byline(&track));
            show("radioNext", true);
        }
        let item = el("li", "queue-item", "");
        attribute(&item, "data-track-id", string(key));
        attribute(&item, "data-queue-index", &index.to_string());
        let art = el("span", "queue-art", "");
        append(&art, &artwork(&track));
        append(&item, &art);
        let copy = el("span", "queue-copy", "");
        append(&copy, &el("span", "queue-title", &title));
        append(&copy, &el("span", "queue-artist", &byline(&track)));
        append(&item, &copy);
        append(
            &item,
            &el(
                "span",
                "queue-duration tabular",
                &time(number(&track["duration"])),
            ),
        );
        if editable {
            let actions = el("div", "queue-actions", "");
            for (action, label, disabled) in [
                ("queue_play", "Play now", false),
                ("queue_move_up", "Move up", index == 0),
                ("queue_move_down", "Move down", index + 1 == ids.len()),
                ("queue_remove", "Remove from queue", false),
                ("details", "Song details", false),
            ] {
                let button = el("button", "button-quiet", label);
                attribute(&button, "aria-label", &format!("{label}: {title}"));
                attribute(&button, "data-queue-action", action);
                toggle(&button, "disabled", disabled);
                append(&actions, &button);
            }
            append(&item, &actions);
        }
        append(&list, &item);
    }
    if let Some(key) = focus_row {
        focus(
            &query(&format!("#radioQueueTracks [data-track-id='{key}'] button"))
                .unwrap_or_else(|| id("radioQueueTitle")),
        );
    }
}
fn station_option(key: &str, name: &str, meta: &str) -> Element {
    let option = el("button", "station-option", "");
    attribute(&option, "data-station-id", key);
    attribute(&option, "aria-current", &(selected() == key).to_string());
    let copy = el("span", "station-option-copy", "");
    append(&copy, &el("span", "station-option-name", name));
    append(&copy, &el("span", "station-option-meta", meta));
    append(&option, &copy);
    let check = el("span", "station-option-check", "");
    attribute(&check, "aria-hidden", "true");
    check.set_inner_html(
        r#"<svg viewBox="0 0 24 24"><path d="m5 12.5 4.5 4.5L19 7.5"></path></svg>"#,
    );
    append(&option, &check);
    option
}
pub(super) fn picker() {
    if !id("stationSheet").has_attribute("open") {
        return;
    }
    let dest = id("stationOptions");
    let focused = document()
        .active_element()
        .filter(|e| dest.contains(Some(e)))
        .and_then(|el| el.get_attribute("data-station-id"));
    dest.set_text_content(None);
    let main = el("div", "station-option-group", "");
    append(
        &main,
        &station_option(
            "main",
            "All songs",
            "Everyone’s station · anyone listening can pause or skip",
        ),
    );
    append(&dest, &main);
    let stations = stations();
    for (mine, heading) in [(true, "Your stations"), (false, "Other stations")] {
        let section = el("div", "station-option-group", "");
        append(
            &section,
            &el("p", "section-label station-option-label", heading),
        );
        for station in &stations {
            let key = string(&station["station_id"]);
            if key == "main" || token(key).is_empty() == mine {
                continue;
            }
            let access = if mine {
                "you can edit it"
            } else {
                "listen-only"
            };
            let selection = if station["source_type"] == "list" {
                format!(
                    "Hand-picked · {}",
                    songs(station["track_ids"].as_array().map_or(0, Vec::len))
                )
            } else {
                let filter = string(&station["filter_query"]);
                if filter.is_empty() {
                    format!("Filter · {}", string(&station["filter_mode"]))
                } else {
                    format!("Songs matching “{filter}”")
                }
            };
            append(
                &section,
                &station_option(
                    key,
                    string(&station["name"]),
                    &format!("{selection} · {access}"),
                ),
            );
        }
        if section.child_element_count() > 1 {
            append(&dest, &section);
        }
    }
    let is_main = selected() == "main";
    let temporary = station()["saved"] == false;
    let editable = control() && !is_main;
    if temporary {
        append(
            &dest,
            &station_option(
                &selected(),
                "Temporary station",
                if editable {
                    "Your station"
                } else {
                    "Listen-only"
                },
            ),
        );
    }
    if stations_failed() {
        append(&dest, &el("button", "button", "Try again"));
    }
    if let Some(key) = focused
        && let Some(target) = query(&format!("#stationOptions [data-station-id='{key}']"))
    {
        focus(&target);
    }
    show("editStation", editable && !temporary);
    show("shareStation", !is_main);
    show("endStation", editable && temporary);
    show("stationAccess", !is_main);
    text(
        "stationAccess",
        if !editable {
            "Listen-only · shared by its owner. Only its owner can pause, skip, or change it."
        } else if temporary {
            "Your temporary station ends after 24 hours without use. People with the link can listen but can’t change it."
        } else {
            "Anyone on Zak Radio can listen. Only you can change it. Editing access is saved in this browser or app."
        },
    );
}
fn share() {
    let url = format!(
        "{}/?station={}",
        window().location().origin().unwrap_or_default(),
        selected()
    );
    spawn_local(async move {
        let clipboard = window().navigator().clipboard();
        if !clipboard.is_undefined() && JsFuture::from(clipboard.write_text(&url)).await.is_ok() {
            notify(
                "Listen-only link copied. People with it can listen but can’t change the station.",
            );
        } else {
            router::open("stationSheet");
            picker();
            show("stationShareFallback", true);
            input("stationShareLink").set_value(&url);
            focus(&id("stationShareLink"));
            input("stationShareLink").select();
        }
    });
}
fn end() {
    if !id("endStation").has_attribute("data-confirm") {
        attr("endStation", "data-confirm", "");
        text("endStation", "End station for everyone?");
        return;
    }
    let key = selected();
    spawn_local(async move {
        if api::send(
            "DELETE",
            &format!("/api/stations/{key}"),
            json!({"owner_token":token(&key)}),
        )
        .await
        .is_err()
        {
            notify("Couldn’t end that station. Try again.");
            return;
        }
        own(&key, "");
        router::close("stationSheet");
        if key == selected() {
            tune("main");
        }
        notify("Temporary station ended.");
    });
}
fn setting(field: &'static str, value: Value) {
    let previous = station()[field].clone();
    let action = format!("set_station_{field}");
    let key = selected();
    spawn_local(async move {
        if command(json!({"action":action,(field):value}))
            .await
            .is_ok()
            && selected() == key
        {
            notify_action(
                "Playback settings changed for everyone listening.",
                "Undo",
                move || {
                    if selected() == key {
                        request(json!({"action":action,(field):previous}));
                    }
                },
            );
        } else {
            notify("Playback settings didn’t change.");
        }
    });
}
pub(super) fn init() {
    click("playPause", |_| super::toggle());
    click("radioNext", |_| {
        let title = id("radioQueueTitle");
        focus(&title);
        title.scroll_into_view();
    });
    click("stationPause", |_| shared());
    click("next", |_| skip());
    click("prev", |_| request(json!({"action":"prev"})));
    click("repeatOne", |_| {
        request(json!({"action":"set_repeat_one","repeat_one":station()["repeat_one"]!=true}))
    });
    click("random", |_| {
        request(json!({"action":"set_shuffle","shuffle":station()["shuffle"]!=true}))
    });
    for (name, position) in [("back10", -10), ("forward10", 10)] {
        click(name, move |_| {
            request(json!({"action":"relative_seek","position":position}))
        });
    }
    for name in ["like", "dislike"] {
        click(name, move |_| react(&current_id(), name));
    }
    click("addCurrentToStation", |_| {
        library::add_to_station(&current_id())
    });
    click("stationSwitch", |_| {
        show("stationShareFallback", false);
        toggle(&id("endStation"), "data-confirm", false);
        text("endStation", "End this temporary station");
        router::open("stationSheet");
        picker();
        spawn_local(load_stations());
    });
    click("stationSheetClose", |_| router::close("stationSheet"));
    click("createStation", |_| {
        router::close("stationSheet");
        library::new_station();
    });
    click("editStation", |_| {
        router::close("stationSheet");
        library::edit_station(&selected());
    });
    click("stationOptions", |e| {
        if let Some(button) = closest(&e, "button") {
            if let Some(key) = button.get_attribute("data-station-id") {
                router::close("stationSheet");
                if selected() != key {
                    tune(&key);
                }
            } else {
                spawn_local(load_stations());
            }
        }
    });
    click("endStation", |_| end());
    for name in ["shareStation", "stationShareNearby"] {
        click(name, |_| share());
    }
    click("stationShareClose", |_| show("stationShareFallback", false));
    click("radioRetry", |_| spawn_local(reload()));
    for name in ["listenMain", "radioMainStation"] {
        click(name, |_| {
            super::open("main");
        });
    }
    click("toggleDetails", |_| {
        append(&id("songDetailsSheetBody"), &id("promptPanel"));
        show("promptPanel", true);
        router::open("songDetailsSheet");
        focus(&id("promptTitle"));
    });
    click("promptClose", |_| router::close("songDetailsSheet"));
    on(&id("songDetailsSheet"), "close", |_| {
        show("promptPanel", false);
        append(&id("radioSide"), &id("promptPanel"));
    });
    on(&id("stationRandomMode"), "change", |e| {
        if let Some(field) = closest(&e, "input:checked") {
            setting(
                "random_mode",
                json!(field.unchecked_into::<HtmlInputElement>().value()),
            );
        }
    });
    on(&id("stationSkipDisliked"), "change", |_| {
        setting(
            "skip_disliked",
            json!(input("stationSkipDisliked").checked()),
        )
    });
    click("radioQueueTracks", |e| {
        let Some(row) = closest(&e, "[data-queue-index]") else {
            return;
        };
        let Some(action) = closest(&e, "button").and_then(|b| b.get_attribute("data-queue-action"))
        else {
            return;
        };
        let key = row.get_attribute("data-track-id").unwrap_or_default();
        let Some(t) = track(&key) else { return };
        if action == "details" {
            song_details(&t, false);
            return;
        }
        let Some(position) = row
            .get_attribute("data-queue-index")
            .and_then(|i| i.parse::<u32>().ok())
        else {
            return;
        };
        request(json!({"action":action,"track_id":key,"position":position}));
    });
    click("queueDetailsClose", |_| router::close("queueDetails"));
    click("titleToggle", |_| {
        let expanded = id("titleToggle").get_attribute("aria-expanded").as_deref() == Some("true");
        attr("titleToggle", "aria-expanded", &(!expanded).to_string());
        clamp();
    });
    on(&window(), "resize", |_| layout());
}
