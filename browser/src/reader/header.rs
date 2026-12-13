use super::*;

fn warning(note: &str) -> String {
    let lower = note.to_lowercase();
    if lower.contains("subscription wall") || lower.contains("paywall") {
        return "This site needs a subscription, so Reader couldn’t get the full text.".into();
    }
    if lower.contains("could not be fully extracted") || lower.contains("partially extracted") {
        return "Reader couldn’t get all of the text from this page.".into();
    }
    if lower.contains("narration was not generated") {
        return "Narration isn’t available for this item.".into();
    }
    if let Some((_, language)) = note.split_once(":")
        && lower.starts_with("language detected:")
        && let Some((text, voice)) = language.split_once("(voice is ")
    {
        return format!(
            "The text is in {}, but the narrator reads in {}, so it may sound wrong.",
            text.trim(),
            voice.trim().trim_end_matches(')')
        );
    }
    if let Some((number, _)) = lower.split_once(' ')
        && number.parse::<usize>().is_ok()
        && lower.ends_with("flattened into prose")
        && lower.contains(" table")
    {
        let noun = if number == "1" {
            "table is"
        } else {
            "tables are"
        };
        return format!("{number} {noun} read as plain text.");
    }
    if let Some(count) = lower
        .strip_prefix("page headers repeated on ")
        .and_then(|s| s.strip_suffix(" pages were removed"))
    {
        return format!("Page headers that repeated on {count} pages were left out.");
    }
    note.into()
}

fn date(raw: &str) -> String {
    let raw = raw.trim();
    if raw.len() != 10 || raw.as_bytes()[4] != b'-' || raw.as_bytes()[7] != b'-' {
        return String::new();
    }
    let date = Date::new(&raw.into());
    if !date.get_time().is_finite() {
        return String::new();
    }
    let options = js_sys::Object::new();
    for (key, value) in [
        ("year", "numeric"),
        ("month", "short"),
        ("day", "numeric"),
        ("timeZone", "UTC"),
    ] {
        let _ = js_sys::Reflect::set(&options, &key.into(), &value.into());
    }
    let locale = window()
        .navigator()
        .language()
        .unwrap_or_else(|| "en".into());
    date.to_locale_date_string(&locale, &options).into()
}

fn download(item: &Item) -> String {
    format!("/reader-source/{}/source", encode(&item.id))
}

fn original(item: &Item) -> Element {
    let link = el("a", "button", "");
    if let Some(url) = item.original() {
        put(&link, "href", &url.href());
        put(&link, "target", "_blank");
        put(&link, "rel", "noopener");
        put(&link, "data-reader-action", "open-original");
        link.set_text_content(Some("Open original page"));
    } else {
        put(&link, "href", &download(item));
        put(&link, "download", "");
        put(&link, "data-reader-action", "download-original");
        link.set_text_content(Some("Download original"));
    }
    link
}

fn notice(
    tone: &str,
    title: &str,
    description: &str,
    warnings: &[String],
    action: Option<Element>,
) {
    let row = el("div", &format!("reader-notice is-{tone}"), "");
    let body = el("div", "reader-notice-copy", "");
    add(&body, &el("strong", "", title));
    if !description.is_empty() {
        add(&body, &el("p", "", description));
    }
    if !warnings.is_empty() {
        let notes = el("ul", "", "");
        for w in warnings {
            add(&notes, &el("li", "", &warning(w)));
        }
        add(&body, &notes);
    }
    add(&row, &body);
    if let Some(action) = action {
        add(&row, &action);
    }
    add(&id("readerNotices"), &row);
}

fn notes(warnings: &[String]) {
    let panel = id("readerNotes");
    let key = warnings.join("\n");
    if panel.get_attribute("data-key").as_deref() == Some(key.as_str()) {
        return;
    }
    put(&panel, "data-key", &key);
    flag(&panel, "open", false);
    show("readerNotes", !warnings.is_empty());
    text(
        "readerNotesSummary",
        &format!("About this text · {}", plural(warnings.len(), "note")),
    );
    let list = id("readerNotesList");
    clear(&list);
    for w in warnings {
        add(&list, &el("li", "", &warning(w)));
    }
}

pub(super) fn notices() {
    let Some(session) = read(|r| r.visible().cloned()) else {
        return;
    };
    let item = &session.article.item;
    let panel = id("readerNotices");
    let focused = document()
        .active_element()
        .filter(|n| panel.contains(Some(n)))
        .and_then(|n| n.get_attribute("data-reader-action"));
    clear(&panel);
    let (error, save_error, images_error) =
        read(|r| (r.text_error, r.playback.failed(&item.id), r.images_error));
    if let Some(code) = error {
        let state = el("div", "error-state reader-text-error", "");
        put(&state, "role", "alert");
        let title = el("h3", "error-state-title", "The text didn’t load");
        put(&title, "tabindex", "-1");
        let actions = el("div", "state-actions", "");
        let retry = button("retry-text", "Try again");
        class(&retry, "is-primary", true);
        add(&actions, &retry);
        add(&actions, &original(item));
        add(&state, &title);
        add(&state, &el("p", "", message(code).1));
        add(&state, &actions);
        add(&panel, &state);
    } else {
        match item.status.as_str() {
            "failed" => {
                let description = if item.original().is_some() {
                    "You can still open the original page."
                } else {
                    "You can still download the original."
                };
                notice(
                    "danger",
                    &format!("Reader couldn’t read this {}.", item.noun()),
                    description,
                    &item.quality_warnings,
                    Some(original(item)),
                );
            }
            "processing" => {
                let ready = item.ready_segment_count.unwrap_or_default();
                let description = if ready == 0 {
                    "This page updates as parts become ready.".into()
                } else {
                    format!(
                        "The first {} {} ready. The rest will appear here as narration finishes.",
                        plural(ready, "part"),
                        if ready == 1 { "is" } else { "are" }
                    )
                };
                notice(
                    "info",
                    "Narration is still being prepared.",
                    &description,
                    &[],
                    None,
                );
            }
            "ready" if session.total() <= 0. && !session.article.segments.is_empty() => notice(
                "info",
                "This item has no narration.",
                "You can still read the text below.",
                &[],
                None,
            ),
            "ready" => {}
            _ => notice(
                "info",
                "Narration hasn’t started yet.",
                "This page updates automatically when it does.",
                &[],
                None,
            ),
        }
    }
    if let Some(error) = session.resume_error {
        let (title, label) = match error {
            ResumeError::Load => ("Your saved place couldn’t be loaded.", "Try again"),
            ResumeError::Conflict => (
                "Your place in this item changed in another tab or on another device.",
                "Load latest place",
            ),
        };
        notice(
            "warning",
            title,
            "Playback is paused so your last position isn’t overwritten.",
            &[],
            Some(button("retry-resume", label)),
        );
    }
    if save_error {
        notice(
            "warning",
            "Couldn’t save your listening progress.",
            "",
            &[],
            Some(button("retry-save", "Try again")),
        );
    }
    if images_error {
        notice(
            "info",
            "Images couldn’t be loaded.",
            "",
            &[],
            Some(button("retry-images", "Try again")),
        );
    }
    if let Some((old, new)) = session.duration_warning {
        let delta = if new < old { "shorter" } else { "longer" };
        let description = format!(
            "One part of the narration ran {delta} than expected ({} instead of {}).",
            time(new),
            time(old)
        );
        notice(
            "info",
            "The timeline was adjusted.",
            &description,
            &[],
            None,
        );
    }
    notes(if item.status == "ready" {
        &item.quality_warnings
    } else {
        &[]
    });
    if let Some(key) = focused
        && let Some(action) = find(&panel, &format!("[data-reader-action='{key}']"))
    {
        focus(&action);
    }
}

pub(super) fn more() {
    let Some(session) = read(|r| r.visible().cloned()) else {
        return;
    };
    let item = &session.article.item;
    let (hidden, finished) = read(|r| {
        (
            r.library.hidden.contains(&item.id),
            item.finished(r.library.progress(item)),
        )
    });
    show(
        "readerFinish",
        session.total() > 0. && item.status == "ready",
    );
    flag(&id("readerFinish"), "disabled", !session.can_play());
    text(
        "readerFinish",
        if finished || session.finished() {
            "Mark as not finished"
        } else {
            "Mark as finished"
        },
    );
    text(
        "readerHide",
        if hidden {
            "Show in Reader again"
        } else {
            "Hide from Reader"
        },
    );
    show("readerHiddenNote", hidden);
}

pub(super) fn progress() {
    let Some(session) = read(|r| r.visible().cloned()) else {
        return;
    };
    let total = session.total();
    let playable = total > 0. && read(|r| r.text_error.is_none());
    show("readerListening", playable);
    show("readerResume", playable);
    if !playable {
        return;
    }
    let position = session.absolute().clamp(0., total);
    let playing = playback::playing_selected();
    let ready = session.article.item.status == "ready";
    let label = if playing {
        "Pause".into()
    } else if position > 0. && position >= total - 0.5 {
        if ready {
            "Listen again".into()
        } else {
            "Replay available narration".into()
        }
    } else if position >= 1. {
        format!("Resume from {}", time(position))
    } else {
        "Play".into()
    };
    let changed = id("readerResumeLabel").text_content().as_deref() != Some(label.as_str());
    text("readerResumeLabel", &label);
    class(&id("readerResume"), "is-playing", playing);
    flag(&id("readerResume"), "disabled", !session.can_play());
    let (timeline, spoken) = if ready {
        let spoken = format!("{} of {}", time(position), time(total));
        (
            format!("{spoken} · {}%", (100. * position / total).round()),
            spoken,
        )
    } else {
        (
            format!("{} narrated so far · at {}", time(total), time(position)),
            format!("At {} · {} narrated so far", time(position), time(total)),
        )
    };
    text("readerItemTime", &timeline);
    attr("readerItemProgress", "max", &total.to_string());
    attr("readerItemProgress", "value", &position.to_string());
    attr("readerItemProgress", "aria-valuetext", &spoken);
    if changed {
        controls::fit();
    }
}

fn finish_loading() {
    class(&id("readerMain"), "is-loading", false);
    show("readerItemLoading", false);
    attr("skipToContent", "href", "#readerTitle");
    attr("readerText", "aria-busy", "false");
    flag(&id("readerText"), "inert", false);
}

pub(super) fn render(session: &Session) {
    finish_loading();
    let item = &session.article.item;
    let ready = item.status == "ready";
    let playable = session.total() > 0.;
    let failed = read(|r| r.text_error.is_some());
    class(&id("readerItemHead"), "is-error", false);
    class(&id("readerItemHead"), "is-quiet", !playable && !failed);
    class(&id("readerMain"), "has-no-narration", !playable);
    text("readerMeta", item.source());
    show("readerMeta", !item.source().is_empty());
    text("readerTitle", item.title());
    class(
        &id("readerTitle"),
        "is-long",
        item.title.chars().count() > 70,
    );
    let details = id("readerDetails");
    clear(&details);
    let (tone, label) = item.status_label();
    if !ready {
        let style = match tone {
            "failed" => "badge is-danger",
            "progress" => "badge is-accent",
            _ => "badge",
        };
        add(
            &details,
            &el(
                "span",
                style,
                if tone == "failed" {
                    "Needs attention"
                } else {
                    &label
                },
            ),
        );
    }
    let mut facts = vec![
        item.author.clone().unwrap_or_default(),
        date(item.published_at.as_deref().unwrap_or_default()),
    ];
    // The narration bar already gives elapsed and total time.
    if playable && (!ready || failed) {
        let suffix = if ready { "" } else { " narrated so far" };
        facts.push(format!("{}{suffix}", time(session.total())));
    }
    facts.retain(|s| !s.is_empty());
    if !facts.is_empty() {
        add(&details, &el("span", "tabular", &facts.join(" · ")));
    }
    show("readerDetails", details.child_element_count() > 0);
    show("readerActions", !failed);
    show(
        "readerTextOpen",
        !failed && !session.article.segments.is_empty(),
    );
    flag(&id("readerActionRate"), "disabled", !playable);
    if let Some(label) = id("readerActionRate").parent_element() {
        flag(&label, "hidden", !playable);
    }
    for name in ["readerOriginal", "readerOriginalItem"] {
        let original = item.original();
        show(name, original.is_some());
        if let Some(url) = original {
            attr(name, "href", &url.href());
        } else {
            flag(&id(name), "href", false);
        }
    }
    for name in ["readerSource", "readerSourceItem"] {
        attr(name, "href", &download(item));
        show(name, true);
    }
    show(
        "readerHint",
        !failed && (playable || ready) && get("zak-reader-tap-hint-seen") != "true",
    );
    progress();
    more();
    notices();
}

pub(super) fn loading(item: &str) {
    let panel = id("readerItemLoading");
    clear(&panel);
    let heading = el("h2", "reader-title", "Loading item…");
    heading.set_id("readerLoadingTitle");
    put(&heading, "tabindex", "-1");
    add(&panel, &heading);
    let skeleton = el("div", "reader-skeleton", "");
    put(&skeleton, "aria-hidden", "true");
    for width in [92, 100, 96, 64, 0, 100, 88, 97, 72] {
        let line = if width == 0 {
            el("span", "reader-skeleton-gap", "")
        } else {
            el("span", "skeleton reader-skeleton-line", "")
        };
        if width > 0 {
            put(&line, "style", &format!("width: {width}%"));
        }
        add(&skeleton, &line);
    }
    add(&panel, &skeleton);
    show("readerItemLoading", true);
    class(&id("readerMain"), "is-loading", true);
    let toc = read(|r| {
        r.library
            .items
            .iter()
            .any(|i| i.id == item && i.segment_count >= 8)
    });
    class(&id("readerMain"), "has-toc", toc);
    attr("skipToContent", "href", "#readerLoadingTitle");
    attr("readerText", "aria-busy", "true");
    flag(&id("readerText"), "inert", true);
    clear(&id("readerText"));
    notes(&[]);
    focus(&heading);
}

pub(super) fn error(code: u16) {
    finish_loading();
    let (title, detail) = message(code);
    class(&id("readerMain"), "has-no-narration", true);
    class(&id("readerMain"), "has-toc", false);
    class(&id("readerItemHead"), "is-error", true);
    class(&id("readerTitle"), "is-long", false);
    text("readerTitle", title);
    for name in [
        "readerMeta",
        "readerDetails",
        "readerActions",
        "readerHint",
        "readerToc",
        "readerListening",
        "readerHiddenNote",
    ] {
        show(name, false);
    }
    clear(&id("readerNotices"));
    let state = el("div", "empty-state", "");
    let actions = el("div", "state-actions", "");
    if code != 404 {
        let retry = button("retry-item", "Try again");
        class(&retry, "is-primary", true);
        add(&actions, &retry);
    }
    let link = el("a", "button", "Back to Reader");
    put(&link, "data-route", "/reader");
    put(&link, "href", "/reader");
    add(&actions, &link);
    add(&state, &el("p", "", detail));
    add(&state, &actions);
    add(&id("readerText"), &state);
    focus(&id("readerTitle"));
    router::chrome();
}
