use super::*;
use web_sys::{HtmlElement, ScrollIntoViewOptions, ScrollLogicalPosition};

const DESKTOP: &str = "(min-width: 768px) and (min-height: 501px)";
const PREFS: &str = "zak-reader-text";
const CHOICES: [(&str, &str, &[&str]); 3] = [
    (
        "readerTextSize",
        "size",
        &["default", "small", "large", "larger"],
    ),
    (
        "readerTextSpacing",
        "spacing",
        &["default", "compact", "airy"],
    ),
    ("readerTextTheme", "theme", &["dark", "sepia", "light"]),
];

pub(super) fn desktop() -> bool {
    window()
        .match_media(DESKTOP)
        .ok()
        .flatten()
        .is_some_and(|media| media.matches())
}

pub fn open_contents() {
    if id("readerToc").has_attribute("hidden") {
        return;
    }
    let desktop = desktop();
    if !desktop {
        add(&id("readerTocSheetBody"), &id("readerTocNav"));
        router::open("readerTocSheet");
    }
    let list = id("readerTocList");
    if let Some(link) =
        find(&list, ".reader-toc-link.is-current").or_else(|| find(&list, ".reader-toc-link"))
    {
        let options = ScrollIntoViewOptions::new();
        options.set_block(if desktop {
            ScrollLogicalPosition::Nearest
        } else {
            ScrollLogicalPosition::Center
        });
        link.scroll_into_view_with_scroll_into_view_options(&options);
        focus(&link);
    }
}

fn close_contents() {
    router::close("readerTocSheet");
    if router::path() == "/reader" && !id("readerTocOpen").has_attribute("hidden") {
        focus(&id("readerTocOpen"));
    }
}

fn toc() {
    flag(&id("readerToc"), "open", desktop());
    if let Ok(Some(media)) = window().match_media(DESKTOP) {
        on(&media, "change", |_| {
            flag(&id("readerToc"), "open", desktop());
            if desktop() && id("readerTocSheet").has_attribute("open") {
                close_contents();
            }
        });
    }
    click("readerTocOpen", |_| open_contents());
    click("readerTocSheetClose", |_| close_contents());
    on(&id("readerTocSheet"), "close", |_| {
        add(&id("readerToc"), &id("readerTocNav"))
    });
    click("readerTocSheet", |event| {
        let sheet = id("readerTocSheet");
        if event.target().as_ref() != Some(sheet.as_ref()) {
            return;
        }
        let rect = sheet.get_bounding_client_rect();
        let mouse = event.unchecked_into::<MouseEvent>();
        let (x, y) = (mouse.client_x() as f64, mouse.client_y() as f64);
        if x < rect.left() || x > rect.right() || y < rect.top() || y > rect.bottom() {
            close_contents();
        }
    });
}

fn text_preferences(change: Option<&HtmlInputElement>) {
    let mut prefs =
        serde_json::from_str::<HashMap<String, String>>(&get(PREFS)).unwrap_or_default();
    let main = id("readerMain");
    let panel = id("readerTextMenu");
    for (name, key, choices) in CHOICES {
        let value = change
            .filter(|input| input.name() == name)
            .map(HtmlInputElement::value)
            .or_else(|| prefs.get(key).cloned())
            .filter(|v| choices.contains(&v.as_str()))
            .unwrap_or_else(|| choices[0].into());
        put(&main, &format!("data-text-{key}"), &value);
        for node in all(&panel, &format!("input[name={name}]")) {
            let input = node.unchecked_into::<HtmlInputElement>();
            input.set_checked(input.value() == value);
        }
        prefs.insert(key.to_owned(), value);
    }
    if change.is_some()
        && let Ok(json) = serde_json::to_string(&prefs)
    {
        set(PREFS, &json);
    }
}

fn preferences() {
    text_preferences(None);
    on(&id("readerTextMenu"), "change", |event| {
        let Some(node) = target(&event, "input[type=radio]") else {
            return;
        };
        let (top, _) = article::band();
        let anchor = article::current_segment().or_else(|| {
            all(&id("readerText"), ".reader-segment")
                .into_iter()
                .find(|e| e.get_bounding_client_rect().bottom() > top)
        });
        let before = anchor.as_ref().map(|n| n.get_bounding_client_rect().top());
        text_preferences(Some(node.unchecked_ref()));
        // The page theme can change how much width the controls have.
        fit();
        if let Some((node, y)) = anchor.zip(before) {
            window().scroll_by_with_x_and_y(0., node.get_bounding_client_rect().top() - y);
        }
    });
}

fn visible(node: &Element) -> bool {
    let rect = node.get_bounding_client_rect();
    rect.width() > 0. && rect.height() > 0.
}

fn one_row(nodes: &[Element], resume: bool) -> bool {
    let mut rects = nodes
        .iter()
        .filter(|n| (resume || n.id() != "readerResume") && visible(n))
        .map(|n| n.get_bounding_client_rect());
    let Some(first) = rects.next() else {
        return true;
    };
    rects.all(|r| r.top() < first.bottom())
}

// Reserve the resume button’s own row only when the compact controls
// cannot fit beside it. Then give labels and source links back as space allows.
pub(super) fn fit() {
    let row = id("readerActions");
    if !visible(&row) {
        return;
    }
    let steps = ["is-sources-in-more", "is-text-icon", "is-contents-icon"];
    let controls = all(&row, ":scope > :not([popover])");
    class(&row, "is-resume-row", false);
    for name in steps {
        class(&row, name, true);
    }
    class(&row, "is-resume-row", !one_row(&controls, true));
    for name in steps {
        class(&row, name, false);
    }
    for name in steps {
        if one_row(&controls, false) {
            break;
        }
        class(&row, name, true);
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Menu {
    More,
    Text,
}

impl Menu {
    fn opener(self) -> &'static str {
        match self {
            Self::More => "readerMore",
            Self::Text => "readerTextOpen",
        }
    }

    fn panel(self) -> HtmlElement {
        id(match self {
            Self::More => "readerMoreMenu",
            Self::Text => "readerTextMenu",
        })
        .unchecked_into()
    }

    fn open(self) -> bool {
        let panel = self.panel();
        panel.matches(":popover-open").unwrap_or(false) || panel.class_list().contains("is-open")
    }

    fn controls(self) -> Vec<Element> {
        all(&self.panel(), "button:not(:disabled),a[href],input:checked")
            .into_iter()
            .filter(visible)
            .collect()
    }

    fn close(self, restore: bool) {
        let panel = self.panel();
        if panel.matches(":popover-open").unwrap_or(false) {
            let _ = panel.hide_popover();
        }
        class(&panel, "is-open", false);
        attr(self.opener(), "aria-expanded", "false");
        if restore {
            let trigger = id(self.opener());
            let rect = trigger.get_bounding_client_rect();
            let (top, bottom) = article::band();
            if (rect.top() < top || rect.bottom() > bottom) && article::current_segment().is_some()
            {
                article::focus_current();
            } else {
                focus(&trigger);
            }
        }
    }

    fn toggle(self) {
        if self.open() {
            self.close(true);
            return;
        }
        if self == Self::More {
            article::more();
        }
        let panel = self.panel();
        attr(self.opener(), "aria-expanded", "true");
        if panel.show_popover().is_ok() {
            let trigger = id(self.opener()).get_bounding_client_rect();
            let rect = panel.get_bounding_client_rect();
            let width = document()
                .document_element()
                .map_or(320., |root| root.client_width() as f64);
            let (_, bottom) = article::band();
            let left = if self == Self::More {
                trigger.right() - rect.width()
            } else {
                trigger.left()
            };
            let left = left.min(width - rect.width() - 8.).max(8.).round();
            let top = if trigger.bottom() + rect.height() + 14. > bottom {
                (trigger.top() - rect.height() - 6.).max(8.)
            } else {
                trigger.bottom() + 6.
            }
            .round();
            crate::dom::style(&panel, "left", &format!("{left}px"));
            crate::dom::style(&panel, "top", &format!("{top}px"));
        } else {
            class(&panel, "is-open", true);
        }
        if let Some(first) = self.controls().first() {
            focus(first);
        }
    }

    fn key(self, event: KeyboardEvent) {
        if event.key() == "Escape" {
            event.prevent_default();
            self.close(true);
            return;
        }
        let actions = self.controls();
        let Some(index) = actions
            .iter()
            .position(|node| Some(node) == document().active_element().as_ref())
        else {
            return;
        };
        let len = actions.len();
        let next = match event.key().as_str() {
            "ArrowDown" if self == Self::More => (index + 1) % len,
            "ArrowUp" if self == Self::More => (index + len - 1) % len,
            "Tab"
                if (event.shift_key() && index == 0)
                    || (!event.shift_key() && index == len - 1) =>
            {
                let panel = self.panel();
                let controls = crate::dom::all("button:not(:disabled), a[href], input:not(:disabled), select:not(:disabled), summary, [tabindex='0']")
                    .into_iter().filter(|n| !panel.contains(Some(n)) && visible(n) && n.get_attribute("tabindex").as_deref() != Some("-1")).collect::<Vec<_>>();
                if let Some(i) = controls.iter().position(|n| n.id() == self.opener()) {
                    let j = if event.shift_key() {
                        i.checked_sub(1)
                    } else {
                        Some(i + 1)
                    };
                    if let Some(node) = j.and_then(|j| controls.get(j)) {
                        event.prevent_default();
                        focus(node);
                        self.close(false);
                    }
                }
                return;
            }
            _ => return,
        };
        event.prevent_default();
        focus(&actions[next]);
    }

    fn bind(self) {
        let panel = self.panel();
        click(self.opener(), move |_| self.toggle());
        on(&panel, "toggle", move |_| {
            if !self.open() {
                attr(self.opener(), "aria-expanded", "false");
            }
        });
        on(&panel, "keydown", move |event| {
            self.key(event.unchecked_into())
        });
        for target in [id(self.opener()), panel.into()] {
            on(&target, "focusout", move |event| {
                if !self.open() {
                    return;
                }
                let next = event
                    .unchecked_ref::<web_sys::FocusEvent>()
                    .related_target()
                    .and_then(|n| n.dyn_into::<web_sys::Node>().ok());
                if !self.panel().contains(next.as_ref())
                    && !id(self.opener()).contains(next.as_ref())
                {
                    self.close(false);
                }
            });
        }
    }
}

fn actions() {
    for name in ["readerSourceItem", "readerOriginalItem"] {
        click(name, |_| Menu::More.close(false));
    }
    click("readerFinish", |_| {
        Menu::More.close(false);
        playback::mark_finished();
    });
    click("readerUnhide", |_| {
        let item = read(|r| r.requested.clone());
        list::hide(&item, false);
        focus(&id("readerMore"));
    });
    click("readerHide", |_| {
        Menu::More.close(false);
        let Some((key, title, hide)) = read(|r| {
            let item = &r.visible()?.article.item;
            Some((
                item.id.clone(),
                item.title().to_owned(),
                !r.library.hidden.contains(&item.id),
            ))
        }) else {
            return;
        };
        list::hide(&key, hide);
        focus(&id("readerMore"));
        let message = if hide {
            format!("Hid “{title}” from Reader on this device. Find it under Hidden.")
        } else {
            format!("“{title}” is back in Reader.")
        };
        notify_action(&message, "Undo", move || list::hide(&key, !hide));
    });
}

fn manual_scroll() {
    for event in ["wheel", "touchmove", "pointerdown", "keydown"] {
        on(&window(), event, move |e| {
            if !following()
                || router::path() != "/reader"
                || target(&e, "input,select,textarea,[contenteditable]").is_some()
            {
                return;
            }
            if event == "pointerdown"
                && target(&e, "html").as_ref().map(|el| el.as_ref()) != e.target().as_ref()
            {
                return;
            }
            if let Some(key) = e.dyn_ref::<KeyboardEvent>() {
                if key.meta_key()
                    || key.ctrl_key()
                    || !matches!(
                        key.key().as_str(),
                        "ArrowUp" | "ArrowDown" | "PageUp" | "PageDown" | "Home" | "End" | " "
                    )
                {
                    return;
                }
                if key.key() == " " && target(&e, "button,a,summary,[role=button]").is_some() {
                    return;
                }
            }
            playback::detach();
        });
    }
}

pub(super) fn init() {
    toc();
    preferences();
    Menu::More.bind();
    Menu::Text.bind();
    actions();
    manual_scroll();
    on(&window(), "resize", |_| fit());
}
