use super::*;
use web_sys::{ScrollBehavior, ScrollToOptions};

pub(super) use super::header::{error, loading, more, notices, progress};

fn clear_title() {
    let title = id("readerTitle");
    for name in ["data-index", "data-segment", "aria-current"] {
        flag(&title, name, false);
    }
    class(&title, "is-current", false);
}

fn opening(text: &str) -> String {
    let mut words = text.split_whitespace();
    let first = words.by_ref().take(6).collect::<Vec<_>>().join(" ");
    let remaining = if words.next().is_some() { "…" } else { "" };
    format!(
        "{}{remaining}",
        first.trim_end_matches([',', ';', ':', '.', '!', '?'])
    )
}

fn segment_block(segment: &Segment, min_depth: usize, session: &Session, pos: usize) -> Element {
    let heading = segment.kind == "heading";
    let quote = segment.kind == "quote";
    let tag = if heading {
        if segment.depth() > min_depth {
            "h4"
        } else {
            "h3"
        }
    } else if quote {
        "blockquote"
    } else {
        "p"
    };
    let block = el("div", "reader-block", "");
    class(&block, "is-heading", heading);
    put(&block, "data-pos", &pos.to_string());
    let node = el(tag, "reader-segment", &segment.text);
    node.set_id(&format!("reader-segment-{}", segment.segment_index));
    put(&node, "data-index", &segment.segment_index.to_string());
    put(&node, "data-segment", "true");
    class(&node, "is-heading", heading);
    class(&node, "is-quote", quote);
    if segment.playable() && session.can_play() {
        class(&node, "is-playable", true);
        let start = if heading {
            segment.text.chars().take(80).collect()
        } else {
            opening(&segment.text)
        };
        let label = format!("Play from “{start}”");
        let play = el("button", "segment-play", "");
        put(&play, "type", "button");
        put(&play, "tabindex", "-1");
        put(&play, "aria-label", &label);
        put(&play, "title", &label);
        play.set_inner_html(PLAY);
        add(&block, &play);
    } else if !segment.playable() {
        class(&node, "is-pending", true);
        put(&node, "aria-disabled", "true");
        let pending = el("button", "reader-pending-label", "");
        put(&pending, "type", "button");
        put(&pending, "aria-disabled", "true");
        pending.set_inner_html(if session.article.item.status == "failed" { "<span>No narration</span>" }
            else { r#"<svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="12" cy="12" r="8"></circle><path d="M12 7v5l3 2"></path></svg><span>Not narrated yet</span>"# });
        add(&block, &pending);
    } else {
        class(&node, "is-waiting", true);
    }
    add(&block, &node);
    block
}

fn render_text(session: &Session) {
    let parent = id("readerText");
    clear(&parent);
    clear_title();
    if read(|r| r.text_error.is_some()) {
        return;
    }
    let article = &session.article;
    if article.segments.is_empty() {
        if article.item.status == "failed" {
            return;
        }
        let state = el("div", "empty-state", "");
        let (title, details) = if article.item.status == "ready" {
            (
                "This item has no readable text.",
                "Download the original to read it in another app.",
            )
        } else {
            (
                "The text isn’t ready yet.",
                "It appears here as soon as Reader has processed it. This page updates automatically.",
            )
        };
        add(&state, &el("strong", "", title));
        add(&state, &el("p", "", details));
        add(&parent, &state);
        return;
    }
    let min_depth = article
        .headings
        .iter()
        .map(|&i| article.segments[i].depth())
        .min()
        .unwrap_or(1);
    let fragment = document().create_document_fragment();
    for (pos, segment) in article.segments.iter().enumerate() {
        if pos == 0 && article.title_heading {
            attr("readerTitle", "data-segment", "true");
            attr(
                "readerTitle",
                "data-index",
                &segment.segment_index.to_string(),
            );
        } else {
            let block = segment_block(segment, min_depth, session, pos);
            let _ = fragment.append_child(&block);
        }
    }
    let _ = parent.append_child(&fragment);
    let preferred = current_segment()
        .and_then(|s| play_button(&s))
        .or_else(|| find(&parent, ".segment-play"));
    if let Some(node) = preferred {
        focus_stop(&node);
    }
    mark();
}

fn figure(image: &Image) -> Element {
    let figure = el("figure", "reader-figure", "");
    let img = el("img", "", "");
    put(&img, "loading", "lazy");
    let label = if image.alt.is_empty() {
        &image.figure
    } else {
        &image.alt
    };
    put(
        &img,
        "alt",
        if label.is_empty() {
            "Reader image"
        } else {
            label
        },
    );
    put(&img, "src", &image.src);
    add(&figure, &img);
    add(&figure, &el("figcaption", "", label));
    figure
}

// Insert only the images after their request completes. Rebuilding all the
// paragraphs would drop the listener's selection, focus and scroll position.
pub(super) fn images() {
    let parent = id("readerText");
    for node in all(&parent, ".reader-figure,.reader-images-heading") {
        node.remove();
    }
    read(|r| {
        let Some(session) = r.visible() else { return };
        if r.text_error.is_some() || session.article.segments.is_empty() || r.images.is_empty() {
            return;
        }
        let mut figures = HashMap::<String, Vec<usize>>::new();
        for (index, image) in r.images.iter().enumerate() {
            figures
                .entry(image.figure.trim().to_lowercase())
                .or_default()
                .push(index);
        }
        let mut used = vec![false; r.images.len()];
        for (pos, segment) in session
            .article
            .segments
            .iter()
            .enumerate()
            .filter(|(_, s)| s.kind == "heading")
        {
            let Some(matches) = figures.remove(&segment.text.trim().to_lowercase()) else {
                continue;
            };
            let reference = if pos == 0 && session.article.title_heading {
                parent.first_child()
            } else {
                find(&parent, &format!("[data-pos='{pos}']")).and_then(|e| e.next_sibling())
            };
            for index in matches {
                let _ = parent.insert_before(&figure(&r.images[index]), reference.as_ref());
                used[index] = true;
            }
        }
        if !figures.is_empty() {
            add(&parent, &el("h3", "reader-images-heading", "Images"));
            for (index, image) in r.images.iter().enumerate() {
                if !used[index] {
                    add(&parent, &figure(image));
                }
            }
        }
    });
    notices();
}

fn render_toc(session: &Session) {
    let article = &session.article;
    let count = article.headings.len();
    let enabled = count >= 2 && read(|r| r.text_error.is_none());
    let list = id("readerTocList");
    clear(&list);
    class(&id("readerMain"), "has-toc", enabled);
    show("readerToc", enabled);
    show("readerTocOpen", enabled);
    if !enabled {
        if id("readerTocSheet").has_attribute("open") {
            router::close("readerTocSheet");
        }
        return;
    }
    text("readerTocCount", &plural(count, "section"));
    let depth = article
        .headings
        .iter()
        .map(|&i| article.segments[i].depth())
        .min()
        .unwrap_or(1);
    for &pos in &article.headings {
        let segment = &article.segments[pos];
        let row = el(
            "li",
            &format!("reader-toc-item depth-{}", (segment.depth() - depth).min(2)),
            "",
        );
        let link = el("button", "reader-toc-link", "");
        put(&link, "type", "button");
        put(&link, "data-toc-index", &segment.segment_index.to_string());
        add(&link, &el("span", "reader-toc-text", &segment.text));
        add(&row, &link);
        if session.can_play()
            && let Some(index) = article.playable_from(pos)
        {
            let stamp = time(session.offset(pos));
            let play = el("button", "reader-toc-play", "");
            put(&play, "type", "button");
            put(
                &play,
                "aria-label",
                &format!("Play “{}” from {stamp}", segment.text),
            );
            put(&play, "title", &format!("Play from {stamp}"));
            put(&play, "data-toc-play", &segment.segment_index.to_string());
            put(&play, "data-pos", &index.to_string());
            let icon = el("span", "", "");
            icon.set_inner_html(PLAY);
            add(&play, &icon);
            add(&play, &el("span", "tabular", &stamp));
            add(&row, &play);
        }
        add(&list, &row);
    }
}

pub(super) fn render(background: bool) {
    if router::path() != "/reader" {
        return;
    }
    let Some(session) = read(|r| r.visible().cloned()) else {
        return;
    };
    let focused = document().active_element();
    let previous = focused.as_ref().and_then(|n| {
        n.closest("[data-pos]")
            .ok()
            .flatten()?
            .get_attribute("data-pos")
    });
    let action = focused.as_ref().and_then(|n| {
        ["data-reader-action", "data-toc-play", "data-toc-index"]
            .into_iter()
            .find_map(|key| n.get_attribute(key).map(|v| (key, v)))
    });
    let y = window().scroll_y().unwrap_or_default();
    header::render(&session);
    render_text(&session);
    render_toc(&session);
    if read(|r| !r.images.is_empty()) {
        images();
    }
    highlight(false);
    controls::fit();
    router::chrome();
    if background {
        if let Some((key, value)) = action {
            if let Some(action) = document()
                .query_selector(&format!("[{key}='{value}']"))
                .ok()
                .flatten()
            {
                focus(&action);
            }
        } else if let Some(pos) = previous
            && let Some(node) = find(
                &id("readerText"),
                &format!("[data-pos='{pos}'] .segment-play"),
            )
        {
            focus_stop(&node);
            focus(&node);
        }
        window().scroll_to_with_x_and_y(0., y);
    } else if read(|r| r.text_error.is_some()) {
        if let Some(heading) = find(&id("readerNotices"), ".error-state-title") {
            focus(&heading);
        }
    } else if playback::playing_selected() {
        focus_current();
    } else {
        focus(&id("readerTitle"));
    }
}

fn play_button(segment: &Element) -> Option<Element> {
    find(
        &segment.closest(".reader-block").ok().flatten()?,
        ".segment-play",
    )
}

fn focus_stop(node: &Element) {
    if let Some(old) = find(&id("readerText"), ".segment-play[tabindex='0']") {
        put(&old, "tabindex", "-1");
        flag(&old, "aria-describedby", false);
    }
    put(node, "tabindex", "0");
    put(node, "aria-describedby", "readerHint");
}

pub(super) fn current_segment() -> Option<Element> {
    let index = read(|r| {
        r.visible()?
            .segment()
            .filter(|s| s.playable())
            .map(|s| s.segment_index)
    })?;
    find(
        &id("readerMain"),
        &format!("[data-segment][data-index='{index}']"),
    )
}

pub(super) fn mark() {
    let parent = id("readerText");
    if let Some(old) = find(&parent, ".reader-resume-mark") {
        old.remove();
    }
    if let Some(old) = find(&parent, ".is-resume-point") {
        class(&old, "is-resume-point", false);
    }
    let Some(time) = read(|r| {
        r.resume_mark
            .then(|| r.visible().map(|s| time(s.absolute())))
            .flatten()
    }) else {
        return;
    };
    if let Some(block) = current_segment().and_then(|n| n.closest(".reader-block").ok().flatten()) {
        class(&block, "is-resume-point", true);
        let mark = el("p", "reader-resume-mark", "");
        add(&mark, &el("span", "", "You stopped here"));
        add(&mark, &el("span", "tabular", &time));
        let _ = block.prepend_with_node_1(&mark);
    }
}

pub(super) fn announce(title: &str, force: bool) {
    if title.is_empty() || router::path() != "/reader" {
        return;
    }
    if !force && read(|r| r.last_heading == title || !r.viewing_active()) {
        return;
    }
    change(|r| r.last_heading = title.into());
    let prefix = if force { "Section" } else { "Now reading" };
    text("readerItemStatus", &format!("{prefix}: {title}"));
}

pub(super) fn highlight(scroll: bool) {
    if router::path() != "/reader"
        || read(|r| r.requested.is_empty() || scroll && !r.viewing_active())
    {
        return;
    }
    for root in ["readerMain", "readerTocList"] {
        for old in all(
            &id(root),
            "[data-segment].is-current,[data-toc-index].is-current",
        ) {
            class(&old, "is-current", false);
            flag(&old, "aria-current", false);
        }
    }
    if let Some(node) = current_segment() {
        class(&node, "is-current", true);
        put(&node, "aria-current", "true");
        if scroll && read(|r| r.following) {
            scroll_to(&node, false);
        }
    }
    if let Some((index, title)) = read(|r| {
        r.visible()?
            .heading()
            .map(|h| (h.segment_index, h.text.clone()))
    }) {
        if let Some(link) = find(&id("readerTocList"), &format!("[data-toc-index='{index}']")) {
            class(&link, "is-current", true);
            put(&link, "aria-current", "true");
        }
        if playback::playing_selected() {
            announce(&title, false);
        }
    }
}

pub(super) fn band() -> (f64, f64) {
    let rail = crate::dom::query(".app-rail");
    let top = rail.as_ref().map_or(0., |node| {
        let fixed = window()
            .get_computed_style(node)
            .ok()
            .flatten()
            .and_then(|style| style.get_property_value("position").ok())
            .is_some_and(|p| p != "static");
        if fixed {
            node.get_bounding_client_rect().bottom().max(0.)
        } else {
            0.
        }
    });
    let height = window()
        .inner_height()
        .ok()
        .and_then(|h| h.as_f64())
        .unwrap_or(768.);
    let cover = document()
        .document_element()
        .and_then(|root| window().get_computed_style(&root).ok().flatten())
        .map_or(0., |style| {
            ["--bottom-chrome", "--notice-space"]
                .iter()
                .map(|s| {
                    style
                        .get_property_value(s)
                        .unwrap_or_default()
                        .trim()
                        .trim_end_matches("px")
                        .parse::<f64>()
                        .unwrap_or_default()
                })
                .sum()
        });
    (top, height - cover)
}

fn scroll_to(node: &Element, start: bool) {
    let rect = node.get_bounding_client_rect();
    let (top, bottom) = band();
    if !start && rect.top() >= top + 16. && rect.bottom() <= bottom - 16. {
        return;
    }
    let room = bottom - top;
    let margin = if start || rect.height() > room * 0.6 {
        16.
    } else {
        ((room - rect.height()) / 3.).max(16.)
    };
    let options = ScrollToOptions::new();
    options.set_top((window().scroll_y().unwrap_or_default() + rect.top() - top - margin).max(0.));
    if !window()
        .match_media("(prefers-reduced-motion: reduce)")
        .ok()
        .flatten()
        .is_some_and(|m| m.matches())
    {
        options.set_behavior(ScrollBehavior::Smooth);
    }
    window().scroll_to_with_scroll_to_options(&options);
}

fn focus_segment(segment: &Element) {
    if let Some(button) = play_button(segment) {
        focus_stop(&button);
        focus(&button);
    } else {
        put(segment, "tabindex", "-1");
        focus(segment);
    }
}

pub(super) fn focus_current() {
    if let Some(segment) = current_segment() {
        scroll_to(&segment, false);
        focus_segment(&segment);
    }
}

fn on_text_click(event: Event) {
    let Some(block) = target(&event, ".reader-block") else {
        return;
    };
    if find(&block, ".is-pending").is_some() {
        notify("This paragraph is not narrated yet. It becomes available when narration is ready.");
        return;
    }
    if target(&event, ".segment-play").is_none()
        && (target(&event, ".reader-segment.is-playable").is_none()
            || window()
                .get_selection()
                .ok()
                .flatten()
                .is_some_and(|s| !s.is_collapsed()))
    {
        return;
    }
    if let Some(pos) = block.get_attribute("data-pos").and_then(|v| v.parse().ok()) {
        if let Some(button) = find(&block, ".segment-play") {
            focus_stop(&button);
        }
        playback::start_at(pos);
    }
}

fn on_text_key(event: Event) {
    let Some(button) = target(&event, ".segment-play") else {
        return;
    };
    let event = event.unchecked_into::<KeyboardEvent>();
    if event.ctrl_key() || event.alt_key() || event.meta_key() {
        return;
    }
    let buttons = all(&id("readerText"), ".segment-play");
    let Some(index) = buttons.iter().position(|b| *b == button) else {
        return;
    };
    let next = match event.key().as_str() {
        "ArrowDown" | "ArrowRight" => (index + 1).min(buttons.len() - 1),
        "ArrowUp" | "ArrowLeft" => index.saturating_sub(1),
        "Home" => 0,
        "End" => buttons.len() - 1,
        _ => return,
    };
    event.prevent_default();
    focus_stop(&buttons[next]);
    focus(&buttons[next]);
    if let Ok(Some(block)) = buttons[next].closest(".reader-block") {
        scroll_to(&block, false);
    }
}

fn on_toc(event: Event) {
    let Some(button) = target(&event, "[data-toc-index],[data-toc-play]") else {
        return;
    };
    let sheet = id("readerTocSheet").has_attribute("open");
    if sheet {
        router::close("readerTocSheet");
    }
    if let Some(index) = button.get_attribute("data-toc-index") {
        if let Some(segment) = document().get_element_by_id(&format!("reader-segment-{index}")) {
            playback::detach();
            scroll_to(&segment, true);
            focus_segment(&segment);
        }
    } else if let Some(pos) = button
        .get_attribute("data-pos")
        .and_then(|v| v.parse().ok())
    {
        playback::start_at(pos);
        if sheet || !controls::desktop() {
            focus_current();
        }
        if let Some(label) = button
            .previous_element_sibling()
            .and_then(|n| n.text_content())
        {
            announce(&label, true);
        }
    }
}

pub(super) fn init() {
    on(&id("readerText"), "click", on_text_click);
    on(&id("readerText"), "keydown", on_text_key);
    on(&id("readerTocList"), "click", on_toc);
    // Image errors do not bubble, so use a single capture listener.
    let errors = wasm_bindgen::closure::Closure::<dyn FnMut(Event)>::new(|event: Event| {
        let Some(figure) = target(&event, ".reader-figure") else {
            return;
        };
        let warning = el("div", "reader-figure-error", "");
        add(&warning, &el("span", "", "This image couldn’t be loaded."));
        add(&warning, &button("retry-image", "Try again"));
        clear(&figure);
        add(&figure, &warning);
    });
    let _ = id("readerText").add_event_listener_with_callback_and_bool(
        "error",
        errors.as_ref().unchecked_ref(),
        true,
    );
    errors.forget();
    on(&id("readerMain"), "click", |event| {
        if let Some(button) = target(&event, "[data-reader-action]") {
            match button.get_attribute("data-reader-action").as_deref() {
                Some("retry-resume" | "retry-image" | "retry-images") => refresh(),
                Some("retry-text" | "retry-item") => {
                    load(read(|r| r.requested.clone()), false, false)
                }
                Some("retry-save") => playback::retry(),
                _ => {}
            }
        }
    });
}
