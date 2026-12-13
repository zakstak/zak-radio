use super::*;
use crate::dom::query;
use crate::player::Owner;

const PLAY: &str = r#"<svg class="playback-icon" data-icon="play" viewBox="0 0 24 24" aria-hidden="true"><path d="M8.5 6.2v11.6a.8.8 0 0 0 1.2.7l9.3-5.8a.8.8 0 0 0 0-1.4L9.7 5.5a.8.8 0 0 0-1.2.7z"/></svg>"#;
const PAUSE: &str = r#"<svg class="playback-icon" data-icon="pause" viewBox="0 0 24 24" aria-hidden="true"><rect x="6.5" y="5.5" width="4" height="13" rx="1.2"/><rect x="13.5" y="5.5" width="4" height="13" rx="1.2"/></svg>"#;
const MORE: &str = r#"<svg class="library-dots" viewBox="0 0 24 24" aria-hidden="true"><circle cx="5" cy="12" r="1.8"/><circle cx="12" cy="12" r="1.8"/><circle cx="19" cy="12" r="1.8"/></svg>"#;

fn add_text(parent: &Element, value: &str) {
    let _ = parent.append_with_str_1(value);
}

// Folded bytes do not necessarily correspond one-to-one with source bytes.
// Keep original character boundaries so highlights never split UTF-8.
fn highlight(parent: &Element, source: &str, results: &Results, window: usize) {
    if results.query.terms.is_empty() {
        add_text(parent, source);
        return;
    }
    let mut folded = String::new();
    let mut offsets = Vec::new();
    for (i, c) in source.char_indices() {
        folded.push_str(&search::fold(c.encode_utf8(&mut [0; 4])));
        offsets.resize(folded.len(), i);
    }
    offsets.push(source.len());
    let mut ranges = vec![];
    let terms = &results.query.terms;
    let phrase = terms.join(" ");
    if terms.len() > 1 && folded.contains(&phrase) {
        ranges.extend(folded.match_indices(&phrase).map(|(i, s)| (i, i + s.len())));
    } else {
        let stop = [
            "a", "an", "and", "at", "by", "for", "in", "of", "on", "or", "the", "to", "with",
        ];
        let skip = terms.iter().any(|w| !stop.contains(&w.as_str()));
        for term in terms {
            if skip && stop.contains(&term.as_str()) {
                continue;
            }
            let before = ranges.len();
            for word in search::words(&folded) {
                let i = word.as_ptr() as usize - folded.as_ptr() as usize;
                if search::canonical(word) == term.as_str() {
                    ranges.push((i, i + word.len()));
                } else if word.starts_with(term) {
                    ranges.push((i, i + term.len()));
                }
            }
            if ranges.len() == before && term.chars().count() >= 3 {
                ranges.extend(folded.match_indices(term).map(|(i, t)| (i, i + t.len())));
            }
            if ranges.len() == before && results.fuzzy {
                for word in
                    search::words(&folded).filter(|w| search::close(term, &search::canonical(w)))
                {
                    let i = word.as_ptr() as usize - folded.as_ptr() as usize;
                    ranges.push((i, i + word.len()));
                }
            }
        }
    }
    ranges.sort_unstable();
    let mut merged: Vec<(usize, usize)> = vec![];
    for (lo, hi) in ranges {
        let start = offsets[lo];
        let mut end = offsets[hi];
        if end == start {
            end = source[start..]
                .char_indices()
                .nth(1)
                .map_or(source.len(), |(i, _)| start + i);
        }
        if let Some(last) = merged.last_mut()
            && (start <= last.1 || source[last.1..start].trim().is_empty())
        {
            last.1 = last.1.max(end);
        } else {
            merged.push((start, end));
        }
    }
    let (mut pos, mut end) = (0, source.len());
    if window > 0 {
        let anchor = merged.first().map_or(0, |r| r.0);
        pos = source[..anchor]
            .char_indices()
            .rev()
            .nth(window / 3)
            .map_or(0, |(i, _)| i);
        end = source[pos..]
            .char_indices()
            .nth(window)
            .map_or(end, |(i, _)| pos + i);
    }
    if pos > 0 {
        add_text(parent, "…");
    }
    for (start, stop) in merged {
        if start >= end {
            break;
        }
        let stop = stop.min(end);
        add_text(parent, &source[pos..start]);
        append(parent, &el("mark", "", &source[start..stop]));
        pos = stop;
    }
    add_text(parent, &source[pos..end]);
    if end < source.len() {
        add_text(parent, "…");
    }
}

fn excerpt<'a>(entry: &'a Entry, results: &Results) -> Option<(&'static str, &'a str)> {
    let track = &entry.track;
    let skip = ["title", "artist", "source", "created_at"].map(|k| s(&track[k]).trim());
    let mut best = None;
    let mut score = 0;
    for key in ["summary", "search_text"] {
        for line in s(&track[key]).lines().map(str::trim) {
            if line.is_empty()
                || skip.contains(&line)
                || (line.starts_with('[') && line.ends_with(']'))
            {
                continue;
            }
            if let Some((prefix, _)) = line.split_once(':')
                && matches!(
                    prefix.trim().to_lowercase().as_str(),
                    "title" | "persona" | "seed" | "artist" | "model" | "style"
                )
            {
                continue;
            }
            let field = search::Field::new(line);
            let count = results
                .query
                .terms
                .iter()
                .filter(|w| field.weight(w, results.fuzzy) > 0)
                .count();
            if count > score {
                let label = if key == "summary" {
                    "Notes"
                } else if line.matches(',').count() >= 2
                    && !line.trim_end_matches(['"', '”']).ends_with(['.', '!', '?'])
                {
                    "Description"
                } else {
                    "Lyrics"
                };
                best = Some((label, line));
                if count == results.query.terms.len() {
                    return best;
                }
                score = count;
            }
        }
    }
    best
}

fn detail(parent: &Element, results: &Results, label: &str, line: &str, limit: usize, style: &str) {
    let container = el("p", style, "");
    append(&container, &el("span", "track-card-excerpt-label", label));
    let words = el("span", "track-card-excerpt-text", "");
    highlight(&words, line, results, limit);
    append(&container, &words);
    append(parent, &container);
}

pub(super) fn editor_excerpt(parent: &Element, entry: &Entry, results: &Results) {
    if let Some((kind, line)) = excerpt(entry, results) {
        detail(parent, results, kind, line, 60, "editor-song-excerpt");
    }
}

pub(super) fn more(label: &str, style: &str, action: &str) -> Element {
    let more = button("", style, action);
    more.set_inner_html(MORE);
    put(&more, "data-control", "more");
    put(&more, "aria-label", &format!("More actions for {label}"));
    put(&more, "aria-expanded", "false");
    put(&more, "aria-haspopup", "menu");
    put(&more, "aria-controls", "libraryTrackMenu");
    more
}

fn card(lib: &Library, entry: &Entry, hit: Match, index: usize, shelf: bool) -> Element {
    let track = &entry.track;
    let list = lib.page.view == "list";
    let heading_id = format!("library-track-{}{index}", if shelf { "shelf-" } else { "" });
    let card = el(
        "article",
        if list {
            "track-card is-list"
        } else {
            "track-card"
        },
        "",
    );
    put(&card, "data-track-id", entry.id());
    put(&card, "data-source", &media(track));
    put(&card, "data-title", &entry.title);
    put(&card, "aria-labelledby", &heading_id);
    let art = art(track, "track-card-art");
    let body = el("div", "track-card-body", "");
    let heading = el("p", "track-card-title", "");
    heading.set_id(&heading_id);
    put(&heading, "title", &entry.title);
    highlight(&heading, &entry.title, &lib.results, 0);
    append(&body, &heading);
    if track["liked"] == true && !shelf && !matches!(lib.page.filter.as_str(), "liked" | "mine") {
        let badge = el("span", "track-card-liked-badge", "");
        put(&badge, "aria-hidden", "true");
        badge.set_inner_html(r#"<svg viewBox="0 0 24 24"><path d="M12 20s-7-4.4-7-10a4 4 0 0 1 7-2.6A4 4 0 0 1 19 10c0 5.6-7 10-7 10z"/></svg>"#);
        append(&art, &badge);
        let note = el("span", "sr-only", "Liked by listeners");
        note.set_id(&format!("{heading_id}-liked"));
        put(&card, "aria-describedby", &note.id());
        append(&body, &note);
    }
    let meta = el("p", "track-card-meta tabular", "");
    if downloads::matching(track).is_some() {
        put(&card, "data-downloaded", "");
        let badge = el("span", "track-card-downloaded", "");
        put(&badge, "title", "Downloaded");
        badge.set_inner_html(r#"<svg viewBox="0 0 20 20" aria-hidden="true"><circle cx="10" cy="10" r="9"/><path d="M6 10l3 3 5-6"/></svg><span class="sr-only">Downloaded</span>"#);
        append(&meta, &badge);
    }
    let artist = el("span", "track-card-artist", "");
    let artist_name = track["artist"]
        .as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or("Zak");
    if hit.fields & 2 != 0 {
        highlight(&artist, artist_name, &lib.results, 0);
    } else {
        add_text(&artist, artist_name);
    }
    let with_group = !entry.group.is_empty() && entry.group != lib.page.group;
    if list && with_group && hit.fields & 4 == 0 {
        add_text(&artist, &format!(" · {}", entry.group));
    }
    let duration = el(
        "span",
        "track-card-duration tabular",
        &time(number(&track["duration"])),
    );
    append(&meta, &artist);
    if !list {
        append(&meta, &el("span", "track-card-sep", "·"));
        append(&meta, &duration);
    }
    append(&body, &meta);
    if hit.fields & 4 != 0 && !entry.group.is_empty() {
        detail(
            &body,
            &lib.results,
            "Collection",
            &entry.group,
            0,
            "track-card-excerpt track-card-match",
        );
    } else if !list && with_group {
        if shelf {
            append(&body, &el("span", "track-card-collection", &entry.group));
        } else {
            let group = button(&entry.group, "track-card-group", "group");
            put(&group, "data-group", &entry.group);
            put(&group, "data-control", "group");
            put(
                &group,
                "aria-label",
                &format!("{}, show this collection", entry.group),
            );
            append(&body, &group);
        }
    }
    if hit.fields & 8 != 0 {
        detail(
            &body,
            &lib.results,
            "Made with",
            s(&track["source"]),
            0,
            "track-card-excerpt track-card-match",
        );
    }
    if hit.fields & 48 != 0
        && let Some((kind, line)) = excerpt(entry, &lib.results)
    {
        detail(
            &body,
            &lib.results,
            kind,
            line,
            if list { 56 } else { 48 },
            "track-card-excerpt",
        );
    }
    let preview = button("", "icon-button track-card-preview", "preview");
    class(&preview, "track-card-play", !list);
    preview.set_inner_html(&format!("{PLAY}{PAUSE}"));
    put(&preview, "data-control", "preview");
    put(&preview, "aria-label", &format!("Preview {}", entry.title));
    let more = more(&entry.title, "icon-button track-card-more", "menu");
    if shelf {
        put(&preview, "tabindex", if index == 0 { "0" } else { "-1" });
        put(&preview, "aria-describedby", "shelfKeyboardHint");
        put(&more, "tabindex", "-1");
    }
    append(&card, &art);
    append(&card, &body);
    if list {
        append(&card, &duration);
        let actions = el("div", "track-card-actions", "");
        append(&actions, &preview);
        append(&actions, &more);
        append(&card, &actions);
    } else {
        append(&art, &preview);
        append(&card, &more);
    }
    card
}

fn shelf(key: &str, title: &str, items: impl Iterator<Item = Element>) {
    let shelf = el("section", &format!("shelf is-{key}"), "");
    let header = el("div", "shelf-head", "");
    let heading = el("h3", "shelf-title", title);
    heading.set_id(&format!("shelf-{key}"));
    put(&shelf, "aria-labelledby", &heading.id());
    let row = el("ul", "shelf-row", "");
    row.set_id(&format!("shelf-row-{key}"));
    put(&row, "role", "list");
    put(&row, "aria-labelledby", &heading.id());
    for card in items {
        let item = el("li", "shelf-item", "");
        append(&item, &card);
        append(&row, &item);
    }
    let tools = el("div", "shelf-tools", "");
    for (action, name, path) in [
        ("previous", "Scroll back", "m14.5 6-6 6 6 6"),
        ("next", "Scroll forward", "m9.5 6 6 6-6 6"),
    ] {
        let step = button("", "icon-button shelf-step", action);
        put(&step, "tabindex", "-1");
        put(&step, "aria-label", &format!("{name}: {title}"));
        put(&step, "aria-controls", &row.id());
        step.set_inner_html(&format!(
            r#"<svg viewBox="0 0 24 24" aria-hidden="true"><path d="{path}"/></svg>"#
        ));
        append(&tools, &step);
    }
    if key == "liked" {
        let see = button("See all", "button-quiet shelf-see-all", "liked");
        put(&see, "data-shelf", key);
        put(&see, "aria-label", &format!("See all: {title}"));
        append(&tools, &see);
    }
    append(&header, &heading);
    append(&header, &tools);
    append(&shelf, &header);
    append(&shelf, &row);
    append(&id("libraryShelves"), &shelf);
}

fn shelves(lib: &Library, visible: bool) {
    let node = id("libraryShelves");
    if visible {
        populate_shelves(lib, &node);
    }
    let has_shelves = visible && node.child_element_count() > 0;
    show("libraryShelves", has_shelves);
    show("libraryJumpAll", has_shelves);
}

fn populate_shelves(lib: &Library, node: &Element) {
    let liked: Vec<_> = lib
        .entries
        .iter()
        .filter(|e| e.track["liked"] == true)
        .take(12)
        .collect();
    let key = format!(
        "{}|{}",
        lib.revision,
        liked
            .iter()
            .map(|entry| entry.id())
            .collect::<Vec<_>>()
            .join(",")
    );
    if prop(node, "data-key") == key {
        return;
    }
    let previous = document()
        .active_element()
        .filter(|e| node.contains(Some(e)))
        .map(|e| {
            let track = e
                .closest("[data-track-id]")
                .ok()
                .flatten()
                .map(|card| prop(&card, "data-track-id"));
            (track, prop(&e, "data-group"))
        });
    put(node, "data-key", &key);
    clear(node);
    if !liked.is_empty() {
        shelf(
            "liked",
            label("liked"),
            liked
                .into_iter()
                .enumerate()
                .map(|(i, e)| card(lib, e, Match::default(), i, true)),
        );
    }
    let mut groups: Vec<(&str, &Entry, usize)> = vec![];
    let mut index = HashMap::new();
    for entry in &lib.entries {
        if entry.group.is_empty() {
            continue;
        }
        let i = *index.entry(&entry.group).or_insert_with(|| {
            groups.push((&entry.group, entry, 0));
            groups.len() - 1
        });
        if entry.track["has_cover"] == true && groups[i].1.track["has_cover"] != true {
            groups[i].1 = entry;
        }
        groups[i].2 += 1;
    }
    if groups.len() > 1 {
        shelf(
            "collections",
            "Collections",
            groups
                .into_iter()
                .enumerate()
                .map(|(i, (group, entry, n))| {
                    let button = button("", "shelf-card is-collection", "group");
                    put(&button, "tabindex", if i == 0 { "0" } else { "-1" });
                    put(&button, "data-group", group);
                    append(&button, &art(&entry.track, "shelf-card-art"));
                    append(
                        &button,
                        &el("span", "sr-only shelf-card-verb", "Show collection "),
                    );
                    append(&button, &el("span", "shelf-card-title", group));
                    append(
                        &button,
                        &el("span", "shelf-card-meta tabular", &plural(n, "song")),
                    );
                    button
                }),
        );
    }
    if let Some((track, group)) = previous {
        let target = if let Some(track) = track {
            all(node, "[data-track-id]")
                .into_iter()
                .find(|e| prop(e, "data-track-id") == track)
                .and_then(|e| first(&e, ".track-card-preview"))
        } else {
            all(node, "[data-group]")
                .into_iter()
                .find(|e| prop(e, "data-group") == group)
        };
        if let Some(target) = target
            && let Ok(Some(row)) = target.closest(".shelf-row")
        {
            for stop in all(&row, "[tabindex='0']") {
                put(&stop, "tabindex", "-1");
            }
            put(&target, "tabindex", "0");
            focus(&target);
        }
    }
}

fn shelf_edges() {
    for row in all(&id("libraryShelves"), ".shelf-row") {
        let start = row.scroll_left() > 2;
        let end = row.scroll_left() < row.scroll_width() - row.client_width() - 2;
        put(&row, "data-start", &start.to_string());
        put(&row, "data-end", &end.to_string());
        if let Some(parent) = row.parent_element() {
            for (button, enabled) in all(&parent, ".shelf-step").iter().zip([start, end]) {
                flag(button, "disabled", !enabled);
            }
        }
    }
}

fn empty(lib: &Library, searching: bool, scoped: bool) -> Element {
    let (heading, message) = if searching {
        (
            format!("No songs match “{}”", lib.page.query.trim()),
            if scoped {
                "Nothing matches with the current filter. Show every song to search the whole library."
            } else {
                "Check the spelling or try fewer words. Search covers titles, artists, lyrics, and song descriptions."
            },
        )
    } else {
        match lib.page.filter.as_str() {
            "liked" => (
                "No liked songs yet".into(),
                "Like songs while they play on Radio, and they’ll collect here.",
            ),
            "mine" => (
                "You haven’t liked any songs here yet".into(),
                "Songs you like on Radio or in the player collect here. Likes are kept in this browser or app.",
            ),
            "downloaded" if lib.downloaded.is_empty() => (
                "No downloads yet".into(),
                "Choose Download in a song’s menu or in the player to listen offline on this device.",
            ),
            _ => (
                "Nothing here yet".into(),
                "No songs fit this filter right now. Try another filter or show every song.",
            ),
        }
    };
    let state = el("div", "empty-state library-state", "");
    append(&state, &el("strong", "", &heading));
    append(&state, &el("p", "", message));
    let actions = el("div", "state-actions", "");
    if searching {
        append(
            &actions,
            &button("Clear search", "button is-primary", "clear"),
        );
    }
    if scoped {
        append(&actions, &button("Show every song", "button", "all"));
    }
    append(&state, &actions);
    state
}

fn loading(grid: &Element) {
    let failed = radio::catalog_failed();
    text("libraryCount", if failed { "" } else { "Loading songs…" });
    put(grid, "aria-busy", &(!failed).to_string());
    if failed {
        let box_ = el("div", "error-state library-state", "");
        append(&box_, &el("strong", "", "Songs didn’t load"));
        append(
            &box_,
            &el("p", "", "Check your connection, then try again."),
        );
        append(&box_, &button("Try again", "button", "retry"));
        append(grid, &box_);
    } else {
        for _ in 0..8 {
            let tile = el("article", "track-card is-skeleton", "");
            put(&tile, "aria-hidden", "true");
            append(&tile, &el("div", "track-card-art skeleton", ""));
            let body = el("div", "track-card-body", "");
            for _ in 0..2 {
                append(&body, &el("span", "skeleton library-skeleton-line", ""));
            }
            append(&tile, &body);
            append(grid, &tile);
        }
    }
}

pub(super) fn render(lib: &Library) {
    let p = &lib.page;
    let results = &lib.results;
    let searching = !results.query.terms.is_empty();
    let scoped = p.filter != "all" || !p.artist.is_empty() || !p.group.is_empty();
    let grid = id("libraryTracks");
    let inputs = input("librarySearch");
    if inputs.value() != p.query {
        inputs.set_value(&p.query);
    }
    for item in all(&id("libraryView"), "[data-library-filter]") {
        let filter = prop(&item, "data-library-filter");
        let selected = filter == p.filter && (filter != "all" || !scoped);
        put(&item, "aria-pressed", &selected.to_string());
    }
    for item in all(&id("libraryView"), "[data-library-view]") {
        put(
            &item,
            "aria-pressed",
            &(prop(&item, "data-library-view") == p.view).to_string(),
        );
    }
    let group = id("libraryGroupFilter");
    clear(&group);
    let filter = if p.artist.is_empty() {
        p.group.clone()
    } else {
        format!("Artist: {}", p.artist)
    };
    show("libraryGroupFilter", !filter.is_empty());
    if !filter.is_empty() {
        let chip = button("", "filter-chip library-group-chip", "remove-group");
        put(&chip, "data-active", "true");
        put(&chip, "aria-label", &format!("Remove filter: {filter}"));
        chip.set_inner_html(
            r#"<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M7 7l10 10M17 7 7 17"/></svg>"#,
        );
        let _ = chip.prepend_with_node_1(&el("span", "", &filter));
        append(&group, &chip);
    }
    let sort = select("librarySort");
    if let Some(first) = first(&sort, "option[value=match]") {
        flag(&first, "hidden", !searching);
        flag(&first, "disabled", !searching);
    }
    sort.set_value(if p.sort == "match" && !searching {
        "newest"
    } else {
        &p.sort
    });
    let order = first(&sort, "option:checked")
        .and_then(|n| n.text_content())
        .unwrap_or_default();
    let heading = p.heading(searching);
    text("libraryTitle", &heading);
    let narrowed = scoped || searching;
    shelves(
        lib,
        !narrowed && p.view != "list" && !lib.entries.is_empty(),
    );
    class(&grid, "is-list", p.view == "list");
    let total = results.hits.len();
    show(
        "librarySaveFilter",
        total != 0 && narrowed && p.artist.is_empty() && !lib.browsing_downloads(),
    );
    let previous = document().active_element().and_then(|e| {
        if !grid.contains(Some(&e)) {
            return None;
        }
        let card = e.closest("[data-track-id]").ok().flatten()?;
        Some((prop(&card, "data-track-id"), prop(&e, "data-control")))
    });
    clear(&grid);
    if p.filter == "downloaded" && downloads::storage() != downloads::Storage::Ready {
        let loading = downloads::storage() == downloads::Storage::Loading;
        put(&grid, "aria-busy", &loading.to_string());
        show("libraryCount", false);
        let message = if loading {
            "Loading downloads…"
        } else {
            "Downloads need access to storage on this device. Allow site storage and reopen Zak Radio."
        };
        append(&grid, &el("p", "empty-state library-state", message));
        return;
    }
    if lib.songs().is_empty() && p.filter != "downloaded" {
        loading(&grid);
        return;
    }
    put(&grid, "aria-busy", "false");
    text("libraryCount", &format!("{} · {order}", results.count()));
    show("libraryCount", total > 0);
    if total == 0 {
        append(&grid, &empty(lib, searching, scoped));
    } else {
        let fragment = document().create_document_fragment();
        for (i, &(index, hit)) in results.hits.iter().take(lib.limit).enumerate() {
            let _ = fragment.append_child(&card(lib, &lib.songs()[index], hit, i, false));
        }
        let _ = grid.append_child(&fragment);
        if total > lib.limit {
            let count = plural((total - lib.limit).min(PAGE), "more song");
            append(
                &grid,
                &button(&format!("Show {count}"), "button library-load-more", "load"),
            );
        }
    }
    if let Some((track, control)) = previous {
        focus_first(
            &grid,
            &format!(r#"[data-track-id="{track}"] [data-control="{control}"]"#),
        );
    }
    Timeout::new(0, layout).forget();
}

pub(super) fn sync_playback() {
    if !active() && !is_open("stationEditorDialog") {
        return;
    }
    let playing = !player::audio().paused();
    for card in all(&id("libraryView"), ".track-card[data-track-id]") {
        let selected = player::has_source(Owner::Library, &prop(&card, "data-source"));
        class(&card, "is-current", selected);
        class(&card, "is-playing", selected && playing);
        if let Some(preview) = first(&card, ".track-card-preview") {
            let label = if selected && playing {
                "Pause"
            } else {
                "Preview"
            };
            put(
                &preview,
                "aria-label",
                &format!("{label} {}", prop(&card, "data-title")),
            );
        }
    }
    for preview in all(&id("stationEditor"), "[data-preview-track]") {
        let selected =
            playing && player::has_source(Owner::Library, &prop(&preview, "data-preview-track"));
        if prop(&preview, "aria-pressed") != selected.to_string() {
            preview.set_inner_html(if selected { PAUSE } else { PLAY });
            put(&preview, "aria-pressed", &selected.to_string());
            let verb = if selected { "Pause" } else { "Preview" };
            put(
                &preview,
                "aria-label",
                &format!("{verb} {}", prop(&preview, "data-title")),
            );
        }
    }
    connectivity();
}

pub(super) fn connectivity() {
    let offline = !radio::connected();
    show("libraryReconnect", offline);
    for control in all(
        &id("libraryView"),
        "#newStation,#librarySaveFilter,[data-control=preview],[data-needs-server],[data-control=listen]",
    ) {
        let local = prop(&control, "data-control") == "preview"
            && control
                .closest("[data-track-id]")
                .ok()
                .flatten()
                .is_some_and(|n| {
                    n.has_attribute("data-downloaded") || n.class_list().contains("is-current")
                });
        let disabled = offline && !local;
        flag(&control, "disabled", disabled);
        if control.tag_name() == "A" {
            put(&control, "aria-disabled", &disabled.to_string());
        }
    }
}

thread_local! {static TRIGGER:RefCell<Option<Element>>=const{ RefCell::new(None) };}

pub(super) fn menu_open() -> bool {
    TRIGGER.with_borrow(Option::is_some)
}

pub(super) fn close_menu(restore: bool) {
    let Some(trigger) = TRIGGER.take() else {
        return;
    };
    let menu = id("libraryTrackMenu");
    let _ = menu.unchecked_ref::<HtmlElement>().hide_popover();
    class(&menu, "is-open", false);
    put(&trigger, "aria-expanded", "false");
    if restore && trigger.is_connected() {
        focus(&trigger);
    }
    // A catalogue or station event may have arrived while the menu had focus.
    Timeout::new(0, super::refresh).forget();
}

pub(super) fn menu(
    trigger: &Element,
    name: &str,
    details: &[String],
    actions: &[(&str, String)],
    track: Option<&Value>,
) {
    let same = TRIGGER.with_borrow(|t| t.as_ref() == Some(trigger));
    close_menu(false);
    if same {
        return;
    }
    let menu = id("libraryTrackMenu");
    clear(&menu);
    put(&menu, "aria-label", &format!("Actions for {name}"));
    let header = el("div", "library-menu-head", "");
    append(&header, &el("strong", "", name));
    for line in details.iter().filter(|s| !s.is_empty()) {
        append(&header, &el("span", "tabular", line));
    }
    append(&menu, &header);
    let dataset = if let Some(track) = track {
        s(&track["id"]).to_owned()
    } else {
        prop(trigger, "data-station")
    };
    for (action, label) in actions {
        let item = button(label, "", action);
        put(&item, "role", "menuitem");
        put(&item, "data-id", &dataset);
        if *action == "delete" {
            class(&item, "is-danger", true);
            put(&item, "data-keep-notice", "");
        }
        if matches!(
            *action,
            "add" | "play_next" | "add_to_queue" | "temporary" | "delete"
        ) {
            put(&item, "data-needs-server", "");
            flag(&item, "disabled", !radio::connected());
        }
        append(&menu, &item);
    }
    if let Some(track) = track {
        let download = button("", "library-menu-download", "download");
        put(&download, "role", "menuitem");
        let label = el("span", "", "");
        put(&label, "data-download-label", "");
        append(&download, &label);
        append(
            &download,
            &el(
                "span",
                "library-menu-size tabular",
                &file_size(number(&track["audio_bytes"])),
            ),
        );
        downloads::bind(&download, track);
        append(&menu, &download);
        let saved = downloads::matching(track);
        if saved.is_some() || radio::connected() {
            let link = el("a", "", "Save MP3");
            put(
                &link,
                "href",
                &saved.map_or_else(|| media(track), |s| s.audio.clone()),
            );
            put(&link, "download", &format!("{name}.mp3"));
            put(&link, "role", "menuitem");
            put(&link, "data-lib", "export");
            append(&menu, &link);
        }
    }
    TRIGGER.set(Some(trigger.clone()));
    put(trigger, "aria-expanded", "true");
    if menu.unchecked_ref::<HtmlElement>().show_popover().is_err() {
        class(&menu, "is-open", true);
    }
    let rect = trigger.get_bounding_client_rect();
    let width = window()
        .inner_width()
        .ok()
        .and_then(|v| v.as_f64())
        .unwrap_or(600.);
    let height = window()
        .inner_height()
        .ok()
        .and_then(|v| v.as_f64())
        .unwrap_or(600.);
    let box_ = menu.get_bounding_client_rect();
    let left = (rect.right() - box_.width())
        .max(8.)
        .min((width - box_.width() - 8.).max(8.));
    let top = if rect.bottom() + box_.height() + 90. > height && rect.top() > box_.height() + 14. {
        rect.top() - box_.height() - 6.
    } else {
        rect.bottom() + 6.
    };
    style(
        &menu,
        "left",
        &format!("{}px", left + window().scroll_x().unwrap_or_default()),
    );
    style(
        &menu,
        "top",
        &format!("{}px", top + window().scroll_y().unwrap_or_default()),
    );
    focus_first(&menu, "button:not(:disabled),a");
}

fn song_menu(trigger: &Element, track: &Value) {
    let artist = s(&track["artist"]);
    let group = group(track);
    let mut actions = vec![("details", "Song details".into())];
    if !artist.is_empty() {
        actions.push(("artist", format!("More by {artist}")));
    }
    if radio::track(s(&track["id"])).is_some_and(|t| t["audio_sha256"] == track["audio_sha256"]) {
        let station = radio::station();
        let queue = stations::queue_target(&station);
        if queue {
            actions.extend([
                ("play_next", "Play next".into()),
                ("add_to_queue", "Add to queue".into()),
            ]);
        }
        actions.push(("add", "Add to station".into()));
        if !queue && !station.is_null() {
            actions.push(("temporary", "Start a temporary station".into()));
        }
    }
    if !group.is_empty() && LIBRARY.with_borrow(|lib| lib.page.group != group) {
        actions.push(("collection", format!("More from {group}")));
    }
    let mut facts = vec![];
    if !group.is_empty() {
        facts.push(group);
    }
    let date = js_sys::Date::parse(s(&track["created_at"]));
    if date.is_finite() {
        let date = js_sys::Date::new(&date.into());
        let month = [
            "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
        ][date.get_utc_month() as usize];
        facts.push(format!("Added {month} {}", date.get_utc_full_year()));
    }
    let plays = number(&track["play_count"]) as usize;
    if plays > 0 {
        facts.push(plural(plays, "play"));
    }
    let skips = number(&track["skip_count"]) as usize;
    if skips > 0 {
        facts.push(format!("Skipped early {}", plural(skips, "time")));
    }
    let details = [
        format!(
            "{} · {}",
            if artist.is_empty() { "Zak" } else { artist },
            time(number(&track["duration"]))
        ),
        facts.join(" · "),
    ];
    menu(trigger, &title(track), &details, &actions, Some(track));
}

fn queue(action: String, track: String) {
    spawn_local(async move {
        let Some(t) = lookup(&track) else {
            return;
        };
        let title = title(&t);
        match radio::command(json!({"action":action,"track_id":track})).await {
            Ok(_) => notify(&if action == "play_next" {
                format!("“{title}” will play next.")
            } else {
                format!("Added “{title}” to the queue.")
            }),
            Err(error) => notify_action(
                &format!("“{title}” wasn’t queued. {}", problem(&error)),
                "Try again",
                move || queue(action, track),
            ),
        }
    });
}

fn filters(e: Event) {
    if let Some(chip) = target(&e, "[data-library-filter]") {
        let key = prop(&chip, "data-library-filter");
        update(true, |p| {
            if key == "all" {
                p.group.clear();
                p.artist.clear();
            }
            p.filter = if key == p.filter { "all".into() } else { key };
        });
        reveal(false);
    } else if let Some(view) = target(&e, "[data-library-view]") {
        let layout = prop(&view, "data-library-view");
        set(VIEW_KEY, &layout);
        update(false, |p| p.view = layout);
    } else if let Some(control) = target(&e, "[data-lib]") {
        if prop(&control, "aria-disabled") == "true" {
            e.prevent_default();
            return;
        }
        let action = prop(&control, "data-lib");
        let in_menu = id("libraryTrackMenu").contains(Some(&control));
        let track = if in_menu {
            close_menu(true);
            prop(&control, "data-id")
        } else {
            target(&e, "[data-track-id]")
                .map(|n| prop(&n, "data-track-id"))
                .unwrap_or_default()
        };
        match action.as_str() {
            "clear" => {
                update(true, |p| p.query.clear());
                focus(&id("librarySearch"));
            }
            "all" | "remove-group" | "liked" | "group" | "collection" | "artist" => {
                let track = lookup(&track);
                update(true, |p| {
                    p.group.clear();
                    p.artist.clear();
                    match action.as_str() {
                        "all" => p.filter = "all".into(),
                        "liked" => p.filter = "liked".into(),
                        "group" => p.group = prop(&control, "data-group"),
                        "collection" => {
                            if let Some(t) = &track {
                                p.group = group(t);
                            }
                        }
                        "artist" => {
                            if let Some(t) = &track {
                                p.query.clear();
                                p.artist = s(&t["artist"]).into();
                                p.filter = "all".into();
                            }
                        }
                        _ => {}
                    }
                });
                reveal(false);
                focus(&id("libraryTitle"));
            }
            "preview" => preview(&track),
            "menu" => {
                if let Some(t) = lookup(&track) {
                    song_menu(&control, &t);
                }
            }
            "details" => {
                if let Some(t) = lookup(&track) {
                    radio::song_details(&t, false);
                }
            }
            "add" => add_to_station(&track),
            "temporary" => stations::start_temporary(&track),
            "play_next" | "add_to_queue" => queue(action, track),
            "delete" => stations::delete(&track),
            "share" => stations::share(&track),
            "retry" => spawn_local(radio::reload()),
            "next" | "previous" => {
                let row = id(&prop(&control, "aria-controls"));
                let sign = if action == "next" { 1. } else { -1. };
                let options = web_sys::ScrollToOptions::new();
                options.set_left(sign * (0.8 * row.client_width() as f64).max(160.));
                if !matches("(prefers-reduced-motion: reduce)") {
                    options.set_behavior(web_sys::ScrollBehavior::Smooth);
                }
                row.scroll_by_with_scroll_to_options(&options);
            }
            "load" => {
                let index = LIBRARY.with_borrow_mut(|l| {
                    l.limit += PAGE;
                    l.limit - PAGE
                });
                super::render();
                if let Some(item) = all(&id("libraryTracks"), ".track-card-preview").get(index) {
                    focus(item);
                }
            }
            _ => {}
        }
    } else if let Some(title) = target(&e, ".track-card-title.is-clampable") {
        expand_title(&title);
    }
}

fn expand_title(title: &Element) {
    let expanded = !title.class_list().contains("is-expanded");
    class(title, "is-expanded", expanded);
    put(title, "aria-expanded", &expanded.to_string());
}
fn keydown(e: Event) {
    if !active() || e.default_prevented() || query("dialog[open]").is_some() {
        return;
    }
    let key = e.unchecked_ref::<KeyboardEvent>();
    let name = key.key();
    if let Some(title) = target(&e, ".track-card-title.is-clampable")
        && matches!(name.as_str(), "Enter" | " ")
    {
        e.prevent_default();
        expand_title(&title);
        return;
    }
    let row = target(&e, ".shelf-row");
    let menu = target(&e, "#libraryTrackMenu");
    if row.is_some() || menu.is_some() {
        let shelf = row.is_some();
        let Some(scope) = row.or(menu) else {
            return;
        };
        let controls = all(
            &scope,
            if shelf {
                ".track-card-preview,.shelf-card"
            } else {
                "button:not(:disabled),a"
            },
        );
        let n = controls.len();
        if n == 0 {
            return;
        }
        let current = controls
            .iter()
            .position(|elem| Some(elem) == document().active_element().as_ref())
            .unwrap_or_default();
        let index = match (shelf, name.as_str()) {
            (true, "ArrowRight") => (current + 1).min(n - 1),
            (true, "ArrowLeft") => current.saturating_sub(1),
            (true, "ArrowDown") | (true, "F10") if name == "ArrowDown" || key.shift_key() => {
                if let Some(card) = target(&e, ".track-card")
                    && let Some(more) = first(&card, ".track-card-more")
                {
                    e.prevent_default();
                    more.unchecked_ref::<HtmlElement>().click();
                }
                return;
            }
            (false, "ArrowDown") => (current + 1) % n,
            (false, "ArrowUp") => (current + n - 1) % n,
            (false, "Escape") => {
                e.prevent_default();
                close_menu(true);
                return;
            }
            (false, "Tab")
                if (key.shift_key() && current == 0) || (!key.shift_key() && current + 1 == n) =>
            {
                close_menu(true);
                return;
            }
            (_, "Home") => 0,
            (_, "End") => n - 1,
            _ => return,
        };
        e.prevent_default();
        if shelf {
            put(&controls[current], "tabindex", "-1");
            put(&controls[index], "tabindex", "0");
        }
        focus(&controls[index]);
        let opts = web_sys::ScrollIntoViewOptions::new();
        opts.set_inline(web_sys::ScrollLogicalPosition::Nearest);
        opts.set_block(web_sys::ScrollLogicalPosition::Nearest);
        controls[index].scroll_into_view_with_scroll_into_view_options(&opts);
        return;
    }
    if name == "Escape"
        && target(&e, "#librarySearch").is_some()
        && !input("librarySearch").value().is_empty()
    {
        e.prevent_default();
        update(true, |p| p.query.clear());
    } else if target(
        &e,
        "input,select,textarea,a,button,summary,[contenteditable]",
    )
    .is_none()
    {
        if name == "/" {
            e.prevent_default();
            focus(&id("librarySearch"));
        }
        if name == " "
            && !key.alt_key()
            && !key.ctrl_key()
            && !key.shift_key()
            && !key.meta_key()
            && player::owner() == Owner::Library
        {
            e.prevent_default();
            preview(&preview_id());
        }
    }
}

fn pinned() -> f64 {
    let Some(rail) = query(".app-rail") else {
        return 0.;
    };
    let position = window()
        .get_computed_style(&rail)
        .ok()
        .flatten()
        .and_then(|s| s.get_property_value("position").ok())
        .unwrap_or_default();
    if matches!(position.as_str(), "fixed" | "sticky") {
        rail.get_bounding_client_rect().height()
    } else {
        0.
    }
}
fn reveal(jump: bool) {
    let Some(node) = query(if jump {
        ".library-results-head"
    } else {
        ".library-filters"
    }) else {
        return;
    };
    let top = node.get_bounding_client_rect().top();
    let offset = pinned()
        + query(".library-tools").map_or(0., |t| t.get_bounding_client_rect().height())
        + 12.;
    if jump
        || top < offset
        || top
            > window()
                .inner_height()
                .ok()
                .and_then(|n| n.as_f64())
                .unwrap_or(600.)
                - 160.
    {
        window().scroll_by_with_x_and_y(0., top - offset);
    }
}
fn stick() {
    if active()
        && matches(COMPACT)
        && let Some(bar) = query(".library-tools")
    {
        let edge = pinned()
            + if bar.class_list().contains("is-stuck") {
                16.
            } else {
                1.
            };
        class(
            &bar,
            "is-stuck",
            window().scroll_y().unwrap_or_default() > 0.
                && bar.get_bounding_client_rect().top() <= edge,
        );
    }
}
fn layout() {
    if !active() {
        return;
    }
    style(
        &id("libraryView"),
        "--library-sticky-top",
        &format!("{}px", pinned()),
    );
    stick();
    shelf_edges();
    let titles = all(&id("libraryTracks"), ".track-card-title:not(.is-expanded)");
    let clamped: Vec<_> = titles
        .iter()
        .map(|n| n.scroll_height() > n.client_height() + 1)
        .collect();
    for (node, clamped) in titles.into_iter().zip(clamped) {
        class(&node, "is-clampable", clamped);
        for (key, value) in [
            ("role", "button"),
            ("tabindex", "0"),
            ("aria-expanded", "false"),
        ] {
            if clamped {
                put(&node, key, value);
            } else {
                let _ = node.remove_attribute(key);
            }
        }
    }
}

pub(super) fn init() {
    let banner = el(
        "p",
        "library-reconnect",
        "Reconnecting… You can play downloaded songs while you’re offline.",
    );
    banner.set_id("libraryReconnect");
    put(&banner, "role", "status");
    flag(&banner, "hidden", true);
    if let Some(intro) = query(".library-intro") {
        let _ = intro.after_with_node_1(&banner);
    }
    click("libraryView", filters);
    click("libraryJumpAll", |e| {
        e.prevent_default();
        reveal(true);
        focus(&id("libraryTitle"));
    });
    on(&id("libraryTrackMenu"), "toggle", |_| {
        if !id("libraryTrackMenu")
            .matches(":popover-open")
            .unwrap_or(false)
        {
            close_menu(false);
        }
    });
    on(&document(), "pointerdown", |e| {
        if menu_open() && target(&e, "#libraryTrackMenu,[data-control=more]").is_none() {
            close_menu(false);
        }
    });
    on(&document(), "keydown", keydown);
    on(&window(), "zak-before-route", |_| close_menu(false));
    on(&window(), "scroll", |_| stick());
    // Keep the search controls below the header when offline setup changes its height.
    let resize = wasm_bindgen::closure::Closure::<dyn FnMut()>::new(layout);
    if let Some(rail) = query(".app-rail")
        && let Ok(observer) = web_sys::ResizeObserver::new(resize.as_ref().unchecked_ref())
    {
        observer.observe(&rail);
        resize.forget();
    }
    let mut width = window().inner_width().ok();
    on(&window(), "resize", move |_| {
        let new_width = window().inner_width().ok();
        if new_width != width {
            close_menu(false);
            width = new_width;
        }
        layout();
    });
    on(&window(), "storage", |_| {
        if active() {
            super::render();
        }
    });
    // Scroll does not bubble. Capture on the permanent parent so that a
    // refreshed shelf can be dropped together with all of its controls.
    let scroll = wasm_bindgen::closure::Closure::<dyn Fn()>::new(shelf_edges);
    if id("libraryShelves")
        .add_event_listener_with_callback_and_bool("scroll", scroll.as_ref().unchecked_ref(), true)
        .is_ok()
    {
        scroll.forget();
    }
    on(&id("librarySearch"), "input", |_| {
        let query = input("librarySearch").value();
        let url = LIBRARY.with_borrow_mut(|l| {
            l.announcement = None;
            l.page.query = query;
            l.limit = PAGE;
            l.debounce = Some(Timeout::new(140, super::render));
            l.page.url()
        });
        router::replace(&url);
    });
    on(&id("librarySearch"), "focus", |_| {
        if matches(COMPACT)
            && let Some(bar) = query(".library-tools")
        {
            let delta = bar.get_bounding_client_rect().top() - pinned();
            if delta > 1. {
                window().scroll_by_with_x_and_y(0., delta);
            }
        }
    });
    on(&id("librarySort"), "change", |_| {
        let sort = select("librarySort").value();
        update(false, |p| {
            p.sort = if sort == "newest" && Query::new(&p.query).terms.is_empty() {
                "match".into()
            } else {
                sort
            };
            set(SORT_KEY, &p.sort);
        });
        reveal(false);
    });
    for event in ["play", "pause", "emptied", "ended"] {
        on(&player::audio(), event, |_| sync_playback());
    }
}
