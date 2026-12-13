use super::*;

pub fn field(name: &str, message: &str) {
    let input = id(name);
    let note = prop(&input, "aria-errormessage");
    if !input.has_attribute("data-hints") {
        put(&input, "data-hints", &prop(&input, "aria-describedby"));
    }
    let hints = prop(&input, "data-hints");
    let invalid = !message.is_empty();
    text(&note, message);
    show(&note, invalid);
    if invalid {
        put(&input, "aria-invalid", "true");
        put(&input, "aria-describedby", format!("{note} {hints}").trim());
    } else {
        let _ = input.remove_attribute("aria-invalid");
        if hints.is_empty() {
            let _ = input.remove_attribute("aria-describedby");
        } else {
            put(&input, "aria-describedby", &hints);
        }
    }
}
pub fn validate(problems: &[(&str, &str)]) -> bool {
    for &(name, message) in problems {
        field(name, message);
    }
    if let Some((name, _)) = problems.iter().find(|(_, message)| !message.is_empty()) {
        focus(&id(name));
        return false;
    }
    true
}
pub fn name(value: &str, limit: usize, missing: &str) -> String {
    if value.trim().is_empty() {
        missing.into()
    } else if value.trim().chars().count() > limit {
        format!("Use {limit} characters or fewer.")
    } else if value.trim().contains(char::is_control) {
        "Remove tabs and other hidden characters.".into()
    } else {
        String::new()
    }
}
pub fn clear_error(name: &str) {
    show(name, false);
    clear(&id(name));
}
pub fn error(name: &str, message: &str, signed_out: bool, action: Option<Element>) {
    let box_ = id(name);
    clear(&box_);
    append(&box_, &el("p", "", message));
    let row = el("div", "state-actions", "");
    if signed_out {
        let signin = el("a", "button", "Sign in again");
        put(&signin, "href", &relative());
        put(&signin, "target", "_blank");
        put(&signin, "rel", "noopener");
        append(&signin, &el("span", "sr-only", " (opens in a new tab)"));
        append(&row, &signin);
        upload::access();
    }
    if let Some(action) = action {
        append(&row, &action);
    }
    if row.child_element_count() > 0 {
        append(&box_, &row);
    }
    show(name, true);
    focus_first(&box_, "button,a");
}
pub fn relative() -> String {
    let location = window().location();
    format!(
        "{}{}",
        location.pathname().unwrap_or_default(),
        location.search().unwrap_or_default()
    )
}
pub fn restore(opener: &str) {
    if !active() || crate::dom::query("dialog[open]").is_some() {
        return;
    }
    for name in [
        opener,
        "songUploadOpen",
        "songKeysOpen",
        "songUploadSignIn",
        "libraryViewTitle",
    ] {
        let node = id(name);
        if node.closest("[hidden]").ok().flatten().is_none() {
            focus(&node);
            return;
        }
    }
}
