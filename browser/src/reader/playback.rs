use super::*;
use crate::player::Owner;
use serde_json::{Value, json};
use std::collections::VecDeque;

pub const RATES: [f64; 8] = [0.75, 0.9, 1., 1.15, 1.25, 1.5, 1.75, 2.];
const PLAYBACK: &str = "/api/reader/playback";

#[derive(Default)]
pub(super) struct Playback {
    speed: f64,
    writer: String,
    sequence: u64,
    confirmed: HashMap<String, Place>,
    pending: HashMap<String, Save>,
    failures: HashMap<String, Save>,
    queue: VecDeque<Save>,
    writing: bool,
    last_save: f64,
    timer: Option<Timeout>,
    source: String,
    generation: u64,
}

#[derive(Clone)]
struct Save {
    item: String,
    segment: usize,
    position: f64,
    playing: bool,
    sequence: u64,
}

impl Save {
    fn place(&self, revision: u64) -> Place {
        Place {
            segment_index: self.segment,
            position: self.position,
            revision,
        }
    }

    fn body(&self, playback: &Playback) -> Value {
        json!({
            "item_id": self.item, "segment_index": self.segment,
            "position": self.position, "playing": self.playing,
            "base_revision": playback.confirmed.get(&self.item).map_or(0, |p| p.revision),
            "writer_id": playback.writer, "writer_sequence": self.sequence
        })
    }
}

impl Playback {
    pub fn restore(
        &mut self,
        id: &str,
        place: Option<Place>,
        active: bool,
    ) -> Result<Place, ResumeError> {
        let server = place.ok_or(ResumeError::Load)?;
        let confirmed = self.confirmed.entry(id.into()).or_insert(server);
        if let Some(save) = self.pending.get(id) {
            return Ok(save.place(confirmed.revision));
        }
        // A GET can arrive after a newer successful POST. While playing,
        // keep our own base revision so a remote edit still triggers a 409.
        if !active && server.revision >= confirmed.revision {
            *confirmed = server;
        }
        Ok(*confirmed)
    }

    pub fn failed(&self, id: &str) -> bool {
        self.failures.contains_key(id)
    }
}

fn record(r: &mut Reader, session: &Session, playing: bool) -> Option<Save> {
    if !session.can_play() {
        return None;
    }
    let segment = session.segment()?;
    let item = session.id().to_owned();
    let position = if session.position >= session.duration() {
        segment.duration
    } else {
        session.position.clamp(0., segment.duration)
    };
    r.library.remember(session);
    let state = &mut r.playback;
    state.sequence += 1;
    let save = Save {
        item: item.clone(),
        segment: segment.segment_index,
        position,
        playing,
        sequence: state.sequence,
    };
    state.pending.insert(item, save.clone());
    Some(save)
}

// Only one request may advance the base revision at a time. Collapse
// unsent writes for the same article so a slow connection cannot build a
// backlog of obsolete timeupdates.
fn enqueue(save: Save) {
    let start = change(|r| {
        let state = &mut r.playback;
        state.queue.retain(|s| s.item != save.item);
        state.queue.push_back(save);
        !std::mem::replace(&mut state.writing, true)
    });
    if start {
        spawn_local(drain());
    }
}

async fn drain() {
    while let Some(save) = change(|r| r.playback.queue.pop_front()) {
        let body = read(|r| save.body(&r.playback));
        let result = api::send("POST", PLAYBACK, body).await;
        match result {
            Ok(value) => {
                let succeeded = change(|r| {
                    let state = &mut r.playback;
                    if let Ok(place) = serde_json::from_value(value) {
                        // The server normalizes a completed segment to the
                        // next playable one, which may be several IDs away.
                        state.confirmed.insert(save.item.clone(), place);
                    }
                    if state
                        .pending
                        .get(&save.item)
                        .is_some_and(|s| s.sequence == save.sequence)
                    {
                        state.pending.remove(&save.item);
                    }
                    state.failures.remove(&save.item).is_some() && r.requested == save.item
                });
                if succeeded {
                    article::notices();
                }
            }
            Err(e) if e.status == 409 => conflict(&save.item),
            Err(_) => {
                let item = save.item.clone();
                let warn = change(|r| {
                    let state = &mut r.playback;
                    if state
                        .pending
                        .get(&save.item)
                        .is_none_or(|s| s.sequence != save.sequence)
                    {
                        return false;
                    }
                    state.failures.insert(save.item.clone(), save).is_none()
                });
                if warn {
                    article::notices();
                    notify_action(
                        "Couldn’t save your listening progress.",
                        "Try again",
                        move || retry_item(&item),
                    );
                }
            }
        }
    }
    change(|r| r.playback.writing = false);
}

fn conflict(item: &str) {
    let (active, selected) = change(|r| {
        let state = &mut r.playback;
        state.confirmed.remove(item);
        state.pending.remove(item);
        state.failures.remove(item);
        state.queue.retain(|s| s.item != item);
        r.library.progress.remove(item);
        let active = r.active.as_ref().is_some_and(|s| s.id() == item);
        if active {
            r.active = None;
            state.timer.take();
            state.generation += 1;
        }
        let selected = r.requested == item;
        if selected && let Some(view) = r.view.as_mut() {
            r.refresh.take();
            r.generation += 1;
            view.resume_error = Some(ResumeError::Conflict);
        }
        (active, selected)
    });
    if active && owner() {
        player::stop();
    }
    if selected {
        article::render(true);
        let item = item.to_owned();
        notify_action(
            "Your place changed in another tab or device.",
            "Load latest place",
            move || {
                if router::path() == "/reader" && read(|r| r.requested == item) {
                    refresh();
                } else {
                    router::navigate(&item_href(&item));
                }
            },
        );
    } else if active {
        notify("Reader paused because your place changed in another tab or device.");
    }
}

pub(super) fn retry() {
    retry_item(&read(|r| r.requested.clone()));
}

fn retry_item(item: &str) {
    if let Some(save) = read(|r| {
        let failed = r.playback.failures.get(item)?;
        let pending = r.playback.pending.get(item)?;
        (failed.sequence == pending.sequence).then(|| failed.clone())
    }) {
        enqueue(save);
    }
}

fn save(playing: bool) {
    let save = change(|r| {
        let session = r.active.clone()?;
        r.playback.last_save = Date::now();
        r.playback.timer.take();
        record(r, &session, playing)
    });
    if let Some(save) = save {
        enqueue(save);
    }
}

fn queue_save() {
    change(|r| {
        let state = &mut r.playback;
        if state.timer.is_none() && r.active.is_some() {
            let delay = (5000. - (Date::now() - state.last_save)).clamp(0., 5000.) as u32;
            state.timer = Some(Timeout::new(delay, || {
                if owner() {
                    save(!player::audio().paused());
                }
            }));
        }
    });
}

fn owner() -> bool {
    player::owner() == Owner::Reader
}
fn playing() -> bool {
    owner() && !player::audio().paused()
}
pub(super) fn playing_selected() -> bool {
    playing() && read(Reader::viewing_active)
}
fn active() -> Option<Session> {
    read(|r| r.active.clone())
}

pub fn speed() -> f64 {
    read(|r| r.playback.speed)
}

pub fn rate(value: f64) {
    let value = if RATES.contains(&value) { value } else { 1.15 };
    change(|r| r.playback.speed = value);
    set("readerPlaybackRate", &value.to_string());
    id("readerActionRate")
        .unchecked_into::<HtmlSelectElement>()
        .set_value(&value.to_string());
    if owner() {
        player::audio().set_playback_rate(value);
    }
    player::render();
}

pub fn position() -> (f64, f64) {
    active().map_or((0., 0.), |s| (s.absolute().min(s.total()), s.total()))
}

pub fn href() -> String {
    active().map_or_else(|| "/reader".into(), |s| item_href(s.id()))
}

pub fn heading() -> String {
    active()
        .and_then(|s| s.heading().map(|h| h.text.clone()))
        .unwrap_or_default()
}

pub fn following() -> bool {
    router::path() != "/reader" || read(|r| !r.viewing_active() || r.following)
}

pub fn has_contents() -> bool {
    router::path() == "/reader"
        && read(|r| {
            r.viewing_active()
                && r.active
                    .as_ref()
                    .is_some_and(|s| s.article.headings.len() >= 2)
        })
}

pub fn has_next_section() -> bool {
    active().is_some_and(|s| s.section_starts().any(|n| n > s.index))
}

pub fn has_next_segment() -> bool {
    read(|r| {
        r.active
            .as_ref()
            .is_some_and(|s| s.article.playable_from(s.index + 1).is_some())
    })
}

pub fn follow() {
    change(|r| r.following = true);
    article::focus_current();
    player::render();
}

pub(super) fn detach() {
    if !read(|r| r.viewing_active() && r.following) {
        return;
    }
    change(|r| r.following = false);
    player::render();
}

pub fn release(position: f64, was_playing: bool) {
    let Some((session, save)) = change(|r| {
        let mut session = r.active.take()?;
        r.playback.generation += 1;
        r.playback.timer.take();
        session.position = position.clamp(0., session.duration());
        if r.requested == session.id() {
            r.view = Some(session.clone());
        }
        let save = record(r, &session, false)?;
        Some((session, save))
    }) else {
        return;
    };
    enqueue(save);
    article::progress();
    if was_playing {
        let message = format!("Reader paused at {}.", time(session.absolute()));
        notify_action(&message, "Resume", move || {
            if read(|r| r.requested == session.id()) {
                resume();
            } else {
                router::navigate(&item_href(session.id()));
            }
        });
    }
}

// Selecting text or reading a new item does not claim the shared audio.
// Only explicit transport actions and the natural end of a segment do.
fn load(mut session: Session, play: bool) {
    if !session.can_play() {
        return;
    }
    if play && session.absolute() >= session.total() - 0.01 {
        session.seek(0.);
    }
    let Some(segment) = session.segment() else {
        return;
    };
    let src = format!(
        "/reader-media/{}/{}.mp3",
        encode(session.id()),
        segment.segment_index
    );
    if read(|r| r.active.is_some() && r.playback.source != src) {
        save(false);
    }
    let generation = change(|r| {
        r.playback.timer.take();
        r.playback.generation += 1;
        r.playback.source = src.clone();
        if r.requested == session.id() && play {
            r.resume_mark = false;
        }
        r.active = Some(session.clone());
        r.playback.generation
    });
    article::highlight(true);
    article::mark();
    spawn_local(async move {
        if read(|r| generation != r.playback.generation) {
            return;
        }
        let item = &session.article.item;
        let args = (item.title(), item.subtitle(), session.position);
        if play {
            player::start(Owner::Reader, &src, args.0, &args.1, "", args.2).await;
        } else {
            player::load(Owner::Reader, &src, args.0, &args.1, "", args.2);
        }
        if read(|r| generation != r.playback.generation) || !owner() {
            return;
        }
        player::audio().set_playback_rate(speed());
        article::progress();
        player::render();
    });
}

pub(super) fn start_at(index: usize) {
    let Some(mut session) = read(|r| r.visible().cloned()) else {
        return;
    };
    let Some(index) = session.article.playable_from(index) else {
        return;
    };
    session.index = index;
    session.position = 0.;
    change(|r| r.following = true);
    load(session, true);
}

pub(super) fn resume() {
    if playing_selected() {
        player::pause();
        return;
    }
    if let Some(session) = read(|r| r.visible().cloned())
        && session.can_play()
    {
        change(|r| r.following = true);
        load(session, true);
        article::focus_current();
    }
}

pub fn play_pause() {
    if playing() {
        player::pause();
    } else if let Some(session) = active() {
        load(session, true);
    } else {
        resume();
    }
}

pub fn seek(seconds: f64) {
    let Some(mut session) = active() else { return };
    session.seek(seconds);
    let play = playing() && session.absolute() < session.total();
    if !play && playing() {
        player::pause();
    }
    load(session, play);
    save(play);
}

fn step(direction: i32) {
    let Some(mut session) = active() else { return };
    let index = if direction > 0 {
        session.article.playable_from(session.index + 1)
    } else if session.position > 3. {
        Some(session.index)
    } else {
        (0..session.index)
            .rev()
            .find(|&i| session.article.segments[i].playable())
    };
    if let Some(index) = index {
        session.index = index;
        session.position = 0.;
        change(|r| r.following = true);
        load(session, playing());
    }
}

pub fn next() {
    step(1);
}
pub fn previous() {
    step(-1);
}

pub fn section(direction: i32) {
    let Some(mut session) = active() else { return };
    let target = if direction > 0 {
        session.section_starts().find(|&i| i > session.index)
    } else {
        let mut before = session
            .section_starts()
            .rev()
            .filter(|&i| i <= session.index);
        let current = before.next();
        if current.is_some_and(|i| session.absolute() - session.offset(i) > 3.) {
            current
        } else {
            before.next().or_else(|| session.article.playable_from(0))
        }
    };
    if let Some(index) = target {
        session.index = index;
        session.position = 0.;
        change(|r| r.following = true);
        load(session, playing());
        if read(Reader::viewing_active) {
            article::announce(&heading(), true);
        }
    }
}

pub(super) fn mark_finished() {
    let Some(mut session) = read(|r| r.visible().cloned()) else {
        return;
    };
    if !session.can_play() {
        return;
    }
    let previous = session.clone();
    let item = &session.article.item;
    let finished = item.finished(read(|r| r.library.progress(item))) || session.finished();
    let message = if finished {
        format!(
            "Marked “{}” as not finished. It starts from the beginning.",
            item.title()
        )
    } else {
        format!("Marked “{}” as finished.", item.title())
    };
    session.seek(if finished { 0. } else { session.total() });
    save_place(session);
    focus(&id("readerResume"));
    notify_action(&message, "Undo", move || save_place(previous));
}

fn save_place(session: Session) {
    let active = read(|r| r.active.as_ref().is_some_and(|s| s.id() == session.id()));
    if active {
        player::pause();
        load(session.clone(), false);
    }
    if let Some(save) = change(|r| {
        if r.requested == session.id() {
            r.view = Some(session.clone());
            r.resume_mark = false;
        }
        record(r, &session, false)
    }) {
        enqueue(save);
    }
    article::highlight(false);
    article::mark();
    article::progress();
    article::more();
    list::render();
}

fn ended() {
    if !owner() {
        return;
    }
    let Some(mut session) = active() else { return };
    let audio = player::audio();
    let decoded = audio.duration();
    session.correct_duration(if decoded.is_finite() {
        decoded
    } else {
        audio.current_time()
    });
    session.position = session.duration();
    change(|r| r.active = Some(session.clone()));
    if let Some(index) = session.article.playable_from(session.index + 1) {
        session.index = index;
        session.position = 0.;
        load(session, true);
    } else {
        save(false);
        article::progress();
        article::more();
        list::render();
        player::render();
        if read(Reader::viewing_active) {
            let item = &session.article.item;
            let message = if item.status == "ready" {
                format!("Finished “{}”.", item.title())
            } else {
                "You’ve reached the end of the narration available so far.".into()
            };
            text("readerItemStatus", &message);
        }
    }
    if read(Reader::viewing_active) && active().is_some_and(|s| s.duration_warning.is_some()) {
        article::notices();
    }
}

fn update_position() -> bool {
    if !owner() {
        return false;
    }
    let audio = player::audio();
    let src = audio.current_src();
    change(|r| {
        if src.is_empty() || !src.ends_with(&r.playback.source) {
            return false;
        }
        let Some(session) = r.active.as_mut() else {
            return false;
        };
        if !audio.ended() {
            session.position = audio.current_time().clamp(0., session.duration());
        }
        true
    })
}

pub(super) fn init() {
    let input = id("readerActionRate").unchecked_into::<HtmlSelectElement>();
    for value in RATES {
        let option = el("option", "", &format!("{value}×"));
        put(&option, "value", &value.to_string());
        add(&input, &option);
    }
    let initial = get("readerPlaybackRate")
        .parse()
        .ok()
        .filter(|x| RATES.contains(x))
        .unwrap_or(1.15);
    input.set_value(&initial.to_string());
    change(|r| {
        r.playback.writer = crate::dom::random(16);
        r.playback.speed = initial;
    });
    on(&input, "change", |event| {
        if let Some(input) = target(&event, "select") {
            rate(
                input
                    .unchecked_into::<HtmlSelectElement>()
                    .value()
                    .parse()
                    .unwrap_or(1.15),
            );
        }
    });
    click("readerResume", |_| resume());
    let audio = player::audio();
    on(&audio, "timeupdate", |_| {
        if !update_position() {
            return;
        }
        if read(Reader::viewing_active) {
            article::progress();
        }
        queue_save();
    });
    on(&audio, "play", |_| {
        if owner() {
            set("zak-reader-tap-hint-seen", "true");
            show("readerHint", false);
            player::audio().set_playback_rate(speed());
            if read(Reader::viewing_active) {
                change(|r| r.resume_mark = false);
                article::mark();
            }
        }
        article::progress();
    });
    on(&audio, "pause", |_| {
        if update_position() {
            save(false);
        }
        article::progress();
    });
    on(&audio, "ended", |_| ended());
    on(&window(), "pagehide", |_| {
        if !update_position() {
            return;
        }
        let save = change(|r| {
            let session = r.active.clone()?;
            record(r, &session, playing()).map(|s| s.body(&r.playback))
        });
        if let Some(body) = save {
            api::keepalive(PLAYBACK, body);
        }
    });
}
