//! One transcript moves between the page and the full-screen sheet. Time
//! lookup is independent of how the transcript is displayed.
use crate::{api, dom::*, icons, player, radio, router};
use serde::Deserialize;
use serde_json::Value;
use std::cell::RefCell;
use wasm_bindgen::{JsCast, UnwrapThrowExt};
use wasm_bindgen_futures::spawn_local;
use web_sys::{Element, HtmlElement, ScrollBehavior, ScrollToOptions};

#[derive(Default)]
struct Transcript {
    available: bool,
    cues: Vec<Cue>,
    active: Option<usize>,
    following: bool,
    generation: u32,
}
#[derive(Deserialize)]
struct Cue {
    start: f64,
    end: f64,
    text: String,
    #[serde(default)]
    secondary_text: String,
    #[serde(default)]
    quality_status: String,
}
thread_local! {static TEXT:RefCell<Transcript>=RefCell::default();}
pub fn available() -> bool {
    TEXT.with_borrow(|t| t.available)
}
fn synced() -> bool {
    TEXT.with_borrow(|t| !t.cues.is_empty())
}
fn in_sheet() -> bool {
    id("lyricsSheet").has_attribute("open")
}
fn matches(condition: &str) -> bool {
    window()
        .match_media(condition)
        .ok()
        .flatten()
        .is_some_and(|q| q.matches())
}
fn page_scroll() -> bool {
    !in_sheet() && matches("(pointer: coarse) and (max-width: 1023px)")
}
fn sections(raw: &str) {
    let container = id("lyrics");
    container.set_text_content(None);
    if raw.trim().is_empty() {
        text("lyrics", "This song has no lyrics.");
        return;
    }
    let flush = |lines: &mut Vec<&str>| {
        let stanza = lines.join("\n");
        if !stanza.trim().is_empty() {
            append(&container, &el("span", "lyrics-stanza", stanza.trim()));
        }
        lines.clear();
    };
    let mut lines = Vec::new();
    for line in raw.lines() {
        if let Some(section) = line
            .trim()
            .strip_prefix('[')
            .and_then(|s| s.strip_suffix(']'))
            && section.chars().count() <= 40
            && !section.contains(']')
        {
            flush(&mut lines);
            append(
                &container,
                &el("span", "lyrics-section-label", section.trim()),
            );
        } else {
            lines.push(line);
        }
    }
    flush(&mut lines);
}
pub(crate) fn describe(raw: &str, title: &str, details: &Element) -> String {
    details.set_text_content(None);
    let mut description = vec![];
    for line in raw.lines() {
        if let Some((field, value)) = line.split_once(':')
            && let Some(key) = [
                "Title",
                "Persona",
                "Seed",
                "Model",
                "Version",
                "Artist",
                "Weirdness",
                "Style influence",
            ]
            .iter()
            .find(|s| s.eq_ignore_ascii_case(field.trim()))
        {
            let value = value.trim();
            if value.is_empty() || *key == "Title" && value.eq_ignore_ascii_case(title) {
                continue;
            }
            let row = el("div", "", "");
            append(&row, &el("dt", "", key));
            append(&row, &el("dd", "", value));
            append(details, &row);
        } else {
            description.push(line);
        }
    }
    description.join("\n")
}
fn description(raw: &str, title: &str) {
    let details = id("promptMetaList");
    let raw = describe(raw, title, &details);
    text(
        "prompt",
        if raw.trim().is_empty() {
            "This song has no description."
        } else {
            raw.trim()
        },
    );
    toggle(&id("promptMeta"), "open", false);
    show("promptMeta", details.child_element_count() > 0);
}
fn quality(quality: &Value, warning: bool, uncertain: bool) {
    let mut notes = Vec::new();
    let mut legend = Vec::new();
    if warning {
        notes.push((
            "Auto-generated lyrics",
            "These lyrics were transcribed automatically, so words and timing may be off.",
        ));
    }
    if uncertain {
        notes.push((
            "Some lines uncertain",
            "Some lines were hard to make out and may have wrong words.",
        ));
        legend.push("A dot marks a line that may have wrong words.".into());
    }
    if quality["alternate_vocals_unresolved"] == true {
        notes.push((
            "Backing vocals may be wrong",
            "Backing vocals are shown in italics and may have wrong words.",
        ));
    } else if quality["alternate_vocals_detected"] == true {
        legend.push("Backing vocals are indented in italics.".into());
    }
    let coverage = (number(&quality["line_coverage"]) * 100.).round() as u32;
    if (1..100).contains(&coverage) {
        legend.push(format!(
            "{coverage}% of lines are timed. Other lines don’t highlight."
        ));
    }
    show("lyricsQuality", !notes.is_empty());
    show("lyricsQualityNotes", false);
    attr("lyricsQuality", "aria-expanded", "false");
    if let Some((label, _)) = notes.first() {
        text("lyricsQualityLabel", label);
        attr(
            "lyricsQuality",
            "data-quality",
            if warning { "automatic" } else { "uncertain" },
        );
        let list = id("lyricsQualityNotes");
        list.set_text_content(None);
        for (_, note) in notes {
            append(&list, &el("li", "", note));
        }
    }
    show("lyricsLegend", !legend.is_empty());
    let list = id("lyricsLegend");
    list.set_text_content(None);
    for note in legend {
        append(&list, &el("span", "lyrics-legend-item", &note));
    }
}
fn timed(cues: Vec<Cue>, summary: &Value) {
    let root = el("div", "synced-lyrics", "");
    let seekable = radio::seekable();
    let mut uncertain = false;
    for (index, cue) in cues.iter().enumerate() {
        let line = el(
            if seekable { "button" } else { "p" },
            "synced-lyric-cue",
            "",
        );
        attribute(&line, "data-lyric-cue", &index.to_string());
        let primary = el("span", "synced-lyric-primary", &cue.text);
        append(&line, &primary);
        if cue.quality_status == "warning" {
            uncertain = true;
            class(&line, "is-uncertain", true);
            let flag = el("span", "lyric-flag", "");
            append(&flag, &el("span", "sr-only", " (uncertain)"));
            append(&primary, &flag);
        }
        if !cue.secondary_text.is_empty() {
            let secondary = el("span", "synced-lyric-secondary", &cue.secondary_text);
            let _ = secondary.prepend_with_node_1(&el("span", "sr-only", "Backing vocal: "));
            append(&line, &secondary);
        }
        if seekable {
            attribute(&line, "type", "button");
            attribute(
                &line,
                "aria-label",
                &format!(
                    "{}, play from {}",
                    line.text_content().unwrap_or_default(),
                    time(cue.start)
                ),
            );
        }
        append(&root, &line);
    }
    quality(summary, summary["status"] == "warning", uncertain);
    id("lyrics").set_text_content(None);
    append(&id("lyrics"), &root);
    TEXT.with_borrow_mut(|t| {
        t.cues = cues;
        t.available = true;
    });
}
fn retry(dest: &str) {
    text(dest, "Couldn’t load the text. ");
    append(&id(dest), &el("button", "button text-retry", "Try again"));
}
pub fn load(track: &Value) {
    let key = string(&track["id"]).to_owned();
    let title = title(track);
    let timed_lyrics = track["has_synced_lyrics"] == true;
    let warning = track["lyrics_quality_status"] == "warning";
    let generation = TEXT.with_borrow_mut(|t| {
        *t = Transcript {
            generation: t.generation + 1,
            following: true,
            ..Default::default()
        };
        t.generation
    });
    for name in [
        "lyricsLegend",
        "lyricsFollow",
        "lyricsSyncStatus",
        "lyricsQuality",
        "lyricsQualityNotes",
        "lyricsFade",
        "lyricsMoreRow",
        "promptMeta",
    ] {
        show(name, false);
    }
    class(&id("lyricsViewport"), "has-synced-lyrics", false);
    class(&id("lyricsViewport"), "is-collapsed", true);
    attr("toggleLyrics", "aria-expanded", "false");
    text("toggleLyrics", "Show full lyrics");
    text("lyrics", "Loading…");
    text("prompt", "Loading…");
    let path = format!("/api/track/{}?kind=", encode(&key));
    spawn_local(async move {
        let current =
            || radio::current_id() == key && TEXT.with_borrow(|t| t.generation) == generation;
        let song = async {
            if timed_lyrics
                && let Ok(mut response) = api::get(&format!("{path}timed_lyrics")).await
                && let Ok(cues) =
                    serde_json::from_value::<Vec<Cue>>(response["timed_lyrics"]["cues"].take())
                && !cues.is_empty()
            {
                if current() {
                    timed(cues, &response["timed_lyrics"]["quality"]);
                }
            } else {
                let response = api::get(&format!("{path}lyrics")).await;
                if !current() {
                    return;
                }
                match response {
                    Ok(data) => {
                        let raw = string(&data["lyrics"]);
                        sections(raw);
                        quality(&Value::Null, warning, false);
                        TEXT.with_borrow_mut(|t| t.available = !raw.trim().is_empty());
                    }
                    Err(_) => retry("lyrics"),
                }
            }
            if current() {
                layout();
                radio::layout();
                player::render();
                update();
            }
        };
        let prompt = async {
            let response = api::get(&format!("{path}prompt")).await;
            if !current() {
                return;
            }
            match response {
                Ok(data) => description(string(&data["prompt"]), &title),
                Err(_) => retry("prompt"),
            }
        };
        futures::join!(song, prompt);
    });
}
fn layout() {
    let viewport = id("lyricsViewport");
    let synced = synced();
    class(&viewport, "has-synced-lyrics", synced);
    class(&viewport, "is-page-scroll", synced && page_scroll());
    class(&id("lyricsFollow"), "is-floating", synced && page_scroll());
    let expanded = id("toggleLyrics").get_attribute("aria-expanded").as_deref() == Some("true");
    let overflow =
        !synced && (expanded || id("lyrics").scroll_height() > viewport.client_height() + 1);
    show("lyricsMoreRow", overflow);
    show("lyricsFade", overflow && !expanded);
    if synced && !page_scroll() || in_sheet() {
        attr("lyricsViewport", "tabindex", "0");
        attr("lyricsViewport", "role", "region");
        attr("lyricsViewport", "aria-labelledby", "lyricsTitle");
    } else {
        for key in ["tabindex", "role", "aria-labelledby"] {
            let _ = viewport.remove_attribute(key);
        }
    }
}
fn scroll(current: &Element) {
    let behavior = if matches("(prefers-reduced-motion: reduce)") {
        ScrollBehavior::Auto
    } else {
        ScrollBehavior::Smooth
    };
    let options = ScrollToOptions::new();
    options.set_behavior(behavior);
    let viewport = id("lyricsViewport");
    if page_scroll() {
        let rect = viewport.get_bounding_client_rect();
        let height = window()
            .inner_height()
            .ok()
            .and_then(|v| v.as_f64())
            .unwrap_or(0.);
        if rect.top() > 144. || rect.bottom() < height - 144. {
            return;
        }
        let line = current.get_bounding_client_rect();
        if line.top() >= height * 0.2 && line.bottom() <= height * 0.7 {
            return;
        }
        options.set_top(line.top() - height * 0.35);
        window().scroll_by_with_scroll_to_options(&options);
    } else {
        let line = current.unchecked_ref::<HtmlElement>();
        options.set_top(f64::from(
            (line.offset_top() - (viewport.client_height() - line.offset_height()) / 2).max(0),
        ));
        viewport.scroll_to_with_scroll_to_options(&options);
    }
}
fn following(enabled: bool) {
    TEXT.with_borrow_mut(|t| {
        t.following = enabled;
        if enabled {
            t.active = None;
        }
    });
    update();
}
pub fn update() {
    if !synced() {
        return;
    }
    let at = radio::position().0;
    let (follow, changed, next) = TEXT.with_borrow_mut(|t| {
        let next = t
            .cues
            .partition_point(|c| c.start <= at)
            .checked_sub(1)
            .filter(|&i| at <= t.cues[i].end + 0.35);
        (
            t.following,
            std::mem::replace(&mut t.active, next) != next,
            next,
        )
    });
    show("lyricsSyncStatus", radio::live());
    text(
        "lyricsSyncStatus",
        if follow {
            "Following the song"
        } else {
            "Not following · you scrolled"
        },
    );
    show("lyricsFollow", !follow);
    if !changed {
        return;
    }
    if let Some(line) = query("#lyrics .is-current") {
        class(&line, "is-current", false);
        let _ = line.remove_attribute("aria-current");
    }
    if let Some(i) = next
        && let Some(line) = query(&format!("[data-lyric-cue='{i}']"))
    {
        class(&line, "is-current", true);
        attribute(&line, "aria-current", "true");
        if follow {
            scroll(&line);
        }
    }
}
pub fn sheet_controls() {
    if !in_sheet() {
        return;
    }
    let key = radio::current_id();
    let Some(track) = radio::track(&key) else {
        return;
    };
    text("lyricsSheetTitle", &title(&track));
    text(
        "lyricsSheetMeta",
        &format!("{} · {}", byline(&track), radio::label()),
    );
    player::paint_artwork(&id("lyricsSheetArt"), &key, &cover(&track), None);
    let action = id("playPauseLabel").text_content().unwrap_or_default();
    attr("lyricsSheetToggle", "aria-label", &action);
    id("lyricsSheetToggle").set_inner_html(if action.starts_with("Stop") {
        icons::STOP
    } else {
        icons::PLAY
    });
    toggle(
        &id("lyricsSheetToggle"),
        "disabled",
        id("playPause").has_attribute("disabled"),
    );
    show("lyricsSheetShared", radio::control() && radio::connected());
    text(
        "lyricsSheetPause",
        if radio::live() {
            "Pause for everyone"
        } else {
            "Resume for everyone"
        },
    );
    text(
        "lyricsSheetScope",
        &id("stationControlsNote").text_content().unwrap_or_default(),
    );
    for button in all("#lyricsSheetReactions button") {
        let kind = button.get_attribute("data-reaction").unwrap_or_default();
        attribute(
            &button,
            "aria-pressed",
            &(radio::reaction(&key) == kind).to_string(),
        );
        button
            .last_element_child()
            .unwrap_throw()
            .set_text_content(Some(&number(&track[format!("{kind}_count")]).to_string()));
    }
}
fn place(target: &str) {
    let parent = id(target);
    for name in [
        "lyricsContext",
        "lyricsFrame",
        "lyricsMoreRow",
        "lyricsFollow",
    ] {
        append(&parent, &id(name));
    }
}
pub fn open() {
    place("lyricsSheetSlot");
    router::open("lyricsSheet");
    layout();
    following(true);
    sheet_controls();
    focus(&id("lyricsSheetClose"));
}
pub fn init() {
    id("lyricsSheetProgress").set_inner_html(include_str!("lyrics-progress.html"));
    id("lyricsSheetReactions").set_inner_html(include_str!("reactions.html"));
    for name in ["lyricsQuickOpen", "lyricsOpen"] {
        click(name, |_| open());
    }
    click("lyricsSheetClose", |_| router::close("lyricsSheet"));
    on(&id("lyricsSheet"), "close", |_| {
        place("transcript");
        layout();
        following(true);
    });
    click("lyricsSheetToggle", |_| radio::toggle());
    click("lyricsSheetPause", |_| radio::shared());
    click("lyricsSheetSkip", |_| radio::skip());
    click("lyricsSheetReactions", |e| {
        if let Some(kind) =
            closest(&e, "[data-reaction]").and_then(|b| b.get_attribute("data-reaction"))
        {
            radio::react(&radio::current_id(), &kind);
        }
    });
    click("lyricsQuality", |_| {
        let open = id("lyricsQualityNotes").has_attribute("hidden");
        show("lyricsQualityNotes", open);
        attr("lyricsQuality", "aria-expanded", &open.to_string());
    });
    click("toggleLyrics", |_| {
        let expanded = id("toggleLyrics").get_attribute("aria-expanded").as_deref() != Some("true");
        class(&id("lyricsViewport"), "is-collapsed", !expanded);
        attr("toggleLyrics", "aria-expanded", &expanded.to_string());
        text(
            "toggleLyrics",
            if expanded {
                "Show less"
            } else {
                "Show full lyrics"
            },
        );
        layout();
    });
    click("lyricsFollow", |_| {
        following(true);
        focus(&id("lyricsViewport"));
    });
    for event in ["wheel", "touchmove"] {
        on(&id("lyricsViewport"), event, |_| {
            if synced() {
                following(false);
            }
        });
    }
    on(&id("lyricsViewport"), "keydown", |e| {
        if matches!(
            e.unchecked_ref::<web_sys::KeyboardEvent>().key().as_str(),
            "ArrowUp" | "ArrowDown" | "PageUp" | "PageDown" | "Home" | "End"
        ) {
            following(false);
        }
    });
    click("lyrics", |e| {
        if let Some(index) = closest(&e, "button[data-lyric-cue]")
            .and_then(|line| line.get_attribute("data-lyric-cue"))
            .and_then(|i| i.parse::<usize>().ok())
            && let Some(at) = TEXT.with_borrow(|t| t.cues.get(index).map(|c| c.start))
        {
            radio::seek(at);
        }
    });
    for name in ["lyrics", "prompt"] {
        click(name, |e| {
            if closest(&e, ".text-retry").is_some()
                && let Some(track) = radio::track(&radio::current_id())
            {
                load(&track);
            }
        });
    }
    on(&window(), "resize", |_| layout());
    on(&player::audio(), "timeupdate", |_| {
        if radio::hearing() {
            update();
        }
    });
}
