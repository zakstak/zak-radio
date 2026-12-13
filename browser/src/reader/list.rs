use super::*;

const FILTERS: [(&str, &str); 6] = [
    ("all", "All items"),
    ("ready", "Ready to listen"),
    ("not-ready", "Not ready"),
    ("attention", "Needs attention"),
    ("finished", "Finished"),
    ("hidden", "Hidden"),
];
const SORT: [&str; 4] = ["newest", "recent", "title", "duration"];
const HIDDEN: &str = "zak-reader-hidden";
const CONTINUE: &str = "zak-reader-continue-count";

#[derive(Default)]
pub(super) struct Library {
    pub items: Vec<Item>,
    pub hidden: HashSet<String>,
    pub progress: HashMap<String, Progress>,
    filter: &'static str,
    sort: &'static str,
    generation: u64,
    loading: bool,
    error: Option<u16>,
    fetched: Option<f64>,
    announcement: Option<Timeout>,
    pending_search: Option<Timeout>,
}

impl Library {
    pub fn cancel(&mut self) {
        self.generation += 1;
        self.loading = false;
    }

    pub fn progress(&self, item: &Item) -> Progress {
        item.progress(self.progress.get(&item.id))
    }

    pub fn remember(&mut self, session: &Session) {
        let position = if session.absolute() >= session.total() {
            session.article.item.total_duration
        } else {
            session.absolute()
        };
        self.progress.insert(
            session.id().into(),
            Progress {
                position,
                at: Date::now() / 1000.,
            },
        );
    }

    pub fn update_item(&mut self, item: &Item) {
        if let Some(old) = self.items.iter_mut().find(|i| i.id == item.id) {
            *old = Item {
                listened_at: old.listened_at,
                listened_seconds: old.listened_seconds,
                ..item.clone()
            };
        }
    }

    fn matches(&self, item: &Item, words: &[&str]) -> bool {
        if self.hidden.contains(&item.id) != (self.filter == "hidden") {
            return false;
        }
        let matches = match self.filter {
            "ready" => item.status == "ready",
            "not-ready" => !matches!(item.status.as_str(), "ready" | "failed"),
            "attention" => item.status == "failed",
            "finished" => item.finished(self.progress(item)),
            _ => true,
        };
        if !matches || words.is_empty() {
            return matches;
        }
        let site = item.original().map(|u| u.hostname()).unwrap_or_default();
        let search = fold(
            &[
                &item.title,
                item.author.as_deref().unwrap_or_default(),
                &site,
                item.source(),
                &item.status_label().1,
            ]
            .join(" "),
        );
        words.iter().all(|word| search.contains(word))
    }

    fn filtered(&self, query: &str) -> Vec<&Item> {
        let words = query.split_whitespace().collect::<Vec<_>>();
        let mut items: Vec<_> = self
            .items
            .iter()
            .filter(|i| self.matches(i, &words))
            .collect();
        let newest = |a: &&Item, b: &&Item| b.uploaded_at.total_cmp(&a.uploaded_at);
        match self.sort {
            "title" => {
                let options = js_sys::Object::new();
                let _ = js_sys::Reflect::set(&options, &"numeric".into(), &true.into());
                let _ = js_sys::Reflect::set(&options, &"sensitivity".into(), &"base".into());
                let compare =
                    js_sys::Intl::Collator::new(&js_sys::Array::new(), &options).compare();
                items.sort_by(|a, b| {
                    let n = compare
                        .call2(
                            &wasm_bindgen::JsValue::UNDEFINED,
                            &a.title.as_str().into(),
                            &b.title.as_str().into(),
                        )
                        .ok()
                        .and_then(|v| v.as_f64())
                        .unwrap_or_default();
                    n.total_cmp(&0.)
                });
            }
            "duration" => items.sort_by(|a, b| b.total_duration.total_cmp(&a.total_duration)),
            "recent" => items.sort_by(|a, b| {
                self.progress(b)
                    .at
                    .total_cmp(&self.progress(a).at)
                    .then_with(|| newest(a, b))
            }),
            _ => items.sort_by(newest),
        }
        items
    }

    fn render(&self) {
        let raw = search().value();
        let query = fold(&raw);
        let items = self.filtered(&query);
        let mut continuing = vec![];
        if query.is_empty() && self.filter == "all" {
            continuing.extend(
                items
                    .iter()
                    .copied()
                    .filter(|i| i.started(self.progress(i))),
            );
            continuing.sort_by(|a, b| self.progress(b).at.total_cmp(&self.progress(a).at));
            continuing.truncate(3);
        }
        let count = items.len();
        let more = count - continuing.len();
        let total = self
            .items
            .iter()
            .filter(|i| !self.hidden.contains(&i.id))
            .count();
        let label = if !continuing.is_empty() && more > 0 {
            plural(more, "more item")
        } else if self.filter == "hidden" {
            plural(count, "hidden item")
        } else if count < total {
            format!("{count} of {}", plural(total, "item"))
        } else {
            plural(total, "item")
        };
        let sort = find(&id("readerSort"), "option:checked")
            .and_then(|o| o.text_content())
            .unwrap_or_default();
        text("readerCount", &label);
        add(
            &id("readerCount"),
            &el("span", "list-sort-note", &format!(" · {sort}")),
        );
        show("readerCount", count > 0);
        let title = if !query.is_empty() && self.filter == "all" {
            "Matching items"
        } else {
            FILTERS
                .iter()
                .find(|(k, _)| *k == self.filter)
                .map_or("All items", |x| x.1)
        };
        text("readerAllTitle", title);
        show("readerContinue", !continuing.is_empty());
        if self.fetched.is_some() {
            set(CONTINUE, &continuing.len().to_string());
        }
        let primary = id("readerItems");
        let recent = id("readerContinueItems");
        clear(&primary);
        clear(&recent);
        for item in &continuing {
            add(&recent, &self.card(item, true));
        }
        let cards = document().create_document_fragment();
        for item in items {
            if !continuing.iter().any(|i| item.id == i.id) {
                let _ = cards.append_child(&self.card(item, false));
            }
        }
        let _ = primary.append_child(&cards);
        if count == 0 {
            add(&primary, &self.empty(raw.trim()));
        } else if more == 0 {
            add(
                &primary,
                &el(
                    "li",
                    "reader-list-state reader-list-note",
                    "Everything else is in Continue listening above.",
                ),
            );
        }
    }

    fn card(&self, item: &Item, resume: bool) -> Element {
        let progress = self.progress(item);
        let row = el("li", if resume { "reader-continue-item" } else { "" }, "");
        let link = el("a", "reader-card", "");
        class(&link, "is-continue", resume);
        let href = item_href(&item.id);
        put(&link, "href", &href);
        put(&link, "data-item-id", &item.id);
        put(&link, "data-list", if resume { "continue" } else { "all" });
        let book = el("span", "reader-book", "");
        put(&book, "aria-hidden", "true");
        player::paint_artwork(&book, &href, "", Some(item.title()));
        add(&link, &book);
        add(&link, &el("h4", "reader-card-title", item.title()));
        let reveal = el("span", "reader-card-title-reveal", item.title());
        put(&reveal, "aria-hidden", "true");
        add(&link, &reveal);
        let mut facts = vec![item.source().to_owned(), item.byline()];
        if item.total_duration > 0. {
            let tail = if item.status == "ready" {
                ""
            } else {
                " narrated so far"
            };
            facts.push(format!("{}{tail}", time(item.total_duration)));
        }
        facts.retain(|s| !s.is_empty());
        add(
            &link,
            &el("span", "reader-card-meta tabular", &facts.join(" · ")),
        );
        if item.started(progress) {
            let line = el("span", "reader-card-progress tabular", "");
            let meter = el("span", "reader-meter", "");
            put(&meter, "aria-hidden", "true");
            let bar = el("span", "", "");
            let percent = (100. * progress.position / item.total_duration).clamp(0., 100.);
            put(&bar, "style", &format!("width: {percent:.1}%"));
            add(&meter, &bar);
            add(&line, &meter);
            add(
                &line,
                &el(
                    "span",
                    "tabular",
                    &format!(
                        "{} of {}",
                        time(progress.position),
                        time(item.total_duration)
                    ),
                ),
            );
            add(&link, &line);
        }
        let foot = el("span", "reader-card-foot", "");
        let (tone, status) = match (self.hidden.contains(&item.id), item.finished(progress)) {
            (true, true) => ("hidden", "Finished · hidden".to_owned()),
            (true, false) => ("hidden", "Hidden".to_owned()),
            (false, true) => ("finished", "Finished".to_owned()),
            _ => item.status_label(),
        };
        add(
            &foot,
            &el("span", &format!("reader-status is-{tone}"), &status),
        );
        add(&link, &foot);
        add(&row, &link);
        if resume {
            let play = el("button", "button reader-card-resume", "");
            put(&play, "type", "button");
            put(
                &play,
                "aria-label",
                &format!("Resume “{}” from {}", item.title(), time(progress.position)),
            );
            put(&play, "data-item-id", &item.id);
            put(&play, "data-list", "resume");
            play.set_inner_html(PLAY);
            let _ = play.append_with_str_1("Resume");
            add(&row, &play);
        } else {
            let action = el("span", "reader-card-action", "Open");
            let icon = el("span", "", "");
            icon.set_inner_html(r#"<svg viewBox="0 0 24 24" aria-hidden="true"><path d="m9.5 6 6 6-6 6"></path></svg>"#);
            add(&action, &icon);
            add(&foot, &action);
        }
        row
    }

    fn empty(&self, query: &str) -> Element {
        let row = el("li", "reader-list-state", "");
        let state = el("div", "empty-state", "");
        add(&row, &state);
        if self.items.is_empty() {
            add(&state, &el("strong", "", "Nothing in Reader yet."));
            add(
                &state,
                &el(
                    "p",
                    "",
                    "Articles and documents saved to Reader appear here, ready to read and listen to.",
                ),
            );
            return row;
        }
        let title = if !query.is_empty() {
            format!("Nothing matches “{query}”.")
        } else if self.filter == "finished" {
            "No finished items yet".into()
        } else {
            "Nothing to show here.".into()
        };
        let hint = match self.filter {
            _ if !query.is_empty() => "Check the spelling, or search by title, author, or site.",
            "ready" => "No items are ready to listen to yet.",
            "finished" => "Items you listen to the end appear here.",
            "hidden" => "Nothing is hidden.",
            "not-ready" => "Nothing is waiting for narration.",
            "attention" => "Every item was read without problems.",
            _ => "Every item is hidden. Show hidden items to see them.",
        };
        add(&state, &el("strong", "", &title));
        add(&state, &el("p", "", hint));
        let actions = el("div", "state-actions", "");
        if !query.is_empty() {
            add(&actions, &button("clear-search", "Clear search"));
        }
        if self.filter != "all" {
            add(&actions, &button("show-all", "Show all items"));
        } else if query.is_empty() && !self.hidden.is_empty() {
            add(&actions, &button("show-hidden", "Show hidden items"));
        }
        add(&state, &actions);
        row
    }
}

fn search() -> HtmlInputElement {
    id("readerSearch").unchecked_into()
}
fn sort() -> HtmlSelectElement {
    id("readerSort").unchecked_into()
}

fn filters() {
    let (current, hidden) = read(|r| (r.library.filter, r.library.hidden.is_empty()));
    for node in all(&id("readerHero"), "[data-reader-filter]") {
        let key = node.get_attribute("data-reader-filter").unwrap_or_default();
        put(
            &node,
            "aria-pressed",
            if key == current { "true" } else { "false" },
        );
        flag(
            &node,
            "hidden",
            key == "hidden" && hidden && current != "hidden",
        );
    }
}

pub(super) fn path(q: &UrlSearchParams) -> String {
    let query: String = q.to_string().into();
    if query.is_empty() {
        "/reader".into()
    } else {
        format!("/reader?{query}")
    }
}

pub(super) fn sync(query: &UrlSearchParams) {
    let filter = query.get("filter").unwrap_or_default();
    let order = query.get("sort").unwrap_or_default();
    search().set_value(
        &query
            .get("q")
            .unwrap_or_default()
            .chars()
            .take(160)
            .collect::<String>(),
    );
    let order = SORT.into_iter().find(|k| *k == order).unwrap_or("newest");
    sort().set_value(order);
    change(|r| {
        r.library.filter = FILTERS
            .into_iter()
            .find(|(k, _)| *k == filter)
            .map_or("all", |x| x.0);
        r.library.sort = order;
        r.library.pending_search.take();
    });
    filters();
}

fn write(push: bool) {
    if !window()
        .location()
        .pathname()
        .unwrap_or_default()
        .starts_with("/reader")
    {
        return;
    }
    let q = params();
    let old = path(&q);
    let search = search()
        .value()
        .trim()
        .chars()
        .take(160)
        .collect::<String>();
    let (filter, order) = read(|r| (r.library.filter, r.library.sort));
    for (name, value, default) in [
        ("q", search.as_str(), ""),
        ("filter", filter, "all"),
        ("sort", order, "newest"),
    ] {
        if value == default {
            q.delete(name);
        } else {
            q.set(name, value);
        }
    }
    let new = path(&q);
    if old != new {
        if push {
            router::push(&new);
        } else {
            router::replace(&new);
        }
    }
}

pub(super) fn flush_search() {
    if change(|r| r.library.pending_search.take().is_some()) {
        write(!params().has("q") && !search().value().trim().is_empty());
    }
}

fn filter(value: &str) {
    if let Some((filter, _)) = FILTERS.into_iter().find(|(k, _)| *k == value) {
        change(|r| r.library.filter = filter);
        render();
        write(true);
        announce();
    }
}

fn announce() {
    change(|r| {
        r.library.announcement = Some(Timeout::new(700, || {
            let count = id("readerCount");
            if count.has_attribute("hidden") {
                text("readerListStatus", "No items match.");
            } else {
                let label = count
                    .first_child()
                    .and_then(|n| n.text_content())
                    .unwrap_or_default();
                text("readerListStatus", &format!("Showing {label}."));
            }
        }))
    });
}

pub(super) fn hide(item: &str, hidden: bool) {
    change(|r| {
        if hidden {
            r.library.hidden.insert(item.into());
        } else {
            r.library.hidden.remove(item);
        }
        if let Ok(ids) = serde_json::to_string(&r.library.hidden) {
            set(HIDDEN, &ids);
        }
    });
    article::more();
    render();
}

fn reveal(card: &Element) {
    if let Some(title) = find(card, ".reader-card-title") {
        class(
            card,
            "is-title-truncated",
            title.scroll_height() > title.client_height() + 1,
        );
    }
}

pub(super) fn init() {
    change(|r| r.library.hidden = serde_json::from_str(&get(HIDDEN)).unwrap_or_default());
    let hero = id("readerHero");
    for event in ["focusin", "pointerover"] {
        on(&hero, event, |event| {
            if let Some(card) = target(&event, ".reader-card") {
                reveal(&card);
            }
        });
    }
    on(&window(), "resize", |_| {
        for card in all(&id("readerHero"), ".reader-card:is(:hover, :focus)") {
            reveal(&card);
        }
    });
    on(&search(), "input", |_| {
        render();
        announce();
        change(|r| r.library.pending_search = Some(Timeout::new(350, flush_search)));
    });
    on(&sort(), "change", |_| {
        let value = sort().value();
        change(|r| r.library.sort = SORT.into_iter().find(|k| *k == value).unwrap_or("newest"));
        render();
        write(true);
    });
    on(&hero, "click", |e| {
        if !plain_click(&e) {
            return;
        }
        if let Some(item) = target(&e, "[data-item-id]") {
            e.prevent_default();
            if let Some(key) = item.get_attribute("data-item-id") {
                select_item(
                    &key,
                    item.get_attribute("data-list").as_deref() == Some("resume"),
                );
            }
        } else if let Some(node) = target(&e, "[data-reader-filter]") {
            filter(&node.get_attribute("data-reader-filter").unwrap_or_default());
        } else if let Some(node) = target(&e, "[data-reader-action]") {
            match node.get_attribute("data-reader-action").as_deref() {
                Some("clear-search") => {
                    search().set_value("");
                    render();
                    write(false);
                    focus(&search());
                }
                Some("show-hidden" | "show-all") => {
                    let value = if node.get_attribute("data-reader-action").as_deref()
                        == Some("show-hidden")
                    {
                        "hidden"
                    } else {
                        "all"
                    };
                    filter(value);
                    if let Some(node) =
                        find(&id("readerHero"), "[data-reader-filter][aria-pressed=true]")
                    {
                        focus(&node);
                    }
                }
                Some("retry-list") => load(true),
                _ => {}
            }
        }
    });
    click("readerLibraryBack", |event| {
        if plain_click(&event) {
            event.prevent_default();
            select_item("", false);
        }
    });
}

pub(super) fn restore(item: &str) {
    let card = all(&id("readerHero"), "[data-item-id]")
        .into_iter()
        .find(|node| node.get_attribute("data-item-id").as_deref() == Some(item));
    let y = read(|r| r.list_scroll);
    let card = card.unwrap_or_else(|| id("readerLibraryTitle"));
    focus(&card);
    if let Ok(Some(row)) = card.closest(".reader-continue-item") {
        let container = id("readerContinueItems");
        container.set_scroll_left(
            container.scroll_left()
                + (row.get_bounding_client_rect().left()
                    - container.get_bounding_client_rect().left()) as i32,
        );
    }
    window().scroll_to_with_x_and_y(0., y);
}

pub(super) fn render() {
    if router::path() != "/reader" || !read(|r| r.requested.is_empty()) {
        return;
    }
    filters();
    let focused = document().active_element().and_then(|n| {
        Some((
            n.get_attribute("data-list")?,
            n.get_attribute("data-item-id")?,
        ))
    });
    read(|r| {
        let library = &r.library;
        if library.error.is_none() && (library.fetched.is_some() || !library.items.is_empty()) {
            library.render();
        }
    });
    if let Some((list, item)) = focused
        && let Some(card) = all(&id("readerHero"), "[data-item-id]")
            .into_iter()
            .find(|n| {
                n.get_attribute("data-list").as_deref() == Some(&list)
                    && n.get_attribute("data-item-id").as_deref() == Some(&item)
            })
    {
        focus(&card);
    }
}

fn skeleton() {
    let count = if search().value().is_empty() && read(|r| r.library.filter == "all") {
        get(CONTINUE).parse::<usize>().unwrap_or(1).min(3)
    } else {
        0
    };
    show("readerContinue", count > 0);
    text("readerCount", "Loading…");
    show("readerCount", true);
    for (name, count) in [("readerItems", 4), ("readerContinueItems", count)] {
        let parent = id(name);
        clear(&parent);
        for _ in 0..count {
            let li = el("li", "", "");
            put(&li, "aria-hidden", "true");
            let card = el("div", "reader-card is-skeleton", "");
            for kind in ["title", "line", "short"] {
                add(
                    &card,
                    &el("span", &format!("skeleton reader-skeleton-{kind}"), ""),
                );
            }
            add(&li, &card);
            add(&parent, &li);
        }
    }
}

fn error(code: u16) {
    let (title, detail) = message(code);
    text("readerListStatus", &format!("{title}. {detail}"));
    show("readerContinue", false);
    show("readerCount", false);
    let row = el("li", "reader-list-state", "");
    let state = el("div", "error-state", "");
    let actions = el("div", "state-actions", "");
    let retry = button("retry-list", "Try again");
    class(&retry, "is-primary", true);
    add(&actions, &retry);
    add(&state, &el("h3", "error-state-title", title));
    add(&state, &el("p", "", detail));
    add(&state, &actions);
    add(&row, &state);
    let list = id("readerItems");
    clear(&list);
    add(&list, &row);
}

pub(super) fn load(force: bool) {
    let Some((generation, initial)) = change(|r| {
        let state = &mut r.library;
        if state.loading || (!force && state.fetched.is_some_and(|t| Date::now() - t < 15_000.)) {
            return None;
        }
        state.generation += 1;
        state.loading = true;
        state.error = None;
        if state.fetched.is_none() {
            state.items.clear();
        }
        Some((state.generation, state.fetched.is_none()))
    }) else {
        return;
    };
    attr("readerItems", "aria-busy", "true");
    if initial {
        skeleton();
    }
    spawn_local(async move {
        let current = || read(|r| generation == r.library.generation);
        let mut seen = HashSet::new();
        // Show the first page immediately, then double the batch before
        // redrawing. Rendering the full list after every page is quadratic.
        let mut next_render = 1;
        let result = pages("/api/reader/items", "items", current, |batch: &[Item]| {
            if !initial || batch.is_empty() {
                return;
            }
            let count = change(|r| {
                r.library
                    .items
                    .extend(batch.iter().filter(|i| seen.insert(i.id.clone())).cloned());
                r.library.items.len()
            });
            if count >= next_render {
                render();
                next_render = count * 2;
            }
        })
        .await;
        if !current() {
            return;
        }
        attr("readerItems", "aria-busy", "false");
        change(|r| r.library.loading = false);
        match result {
            Ok(mut items) => {
                seen.clear();
                items.retain(|i| seen.insert(i.id.clone()));
                change(|r| {
                    r.library.items = items;
                    r.library.fetched = Some(Date::now());
                });
                render();
                if force {
                    focus(&id("readerLibraryTitle"));
                }
            }
            Err(code) if initial => {
                change(|r| r.library.error = Some(code));
                error(code);
            }
            Err(_) => {}
        }
    });
}
