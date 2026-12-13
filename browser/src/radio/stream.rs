use super::*;
use wasm_bindgen::{JsCast, closure::Closure};
use web_sys::{Event, EventSource, MessageEvent};

/// One listener per subscription. Replacing a station closes its connection
/// and drops its callbacks so old events cannot affect a newly selected station.
pub(super) struct Subscription {
    source: EventSource,
    listener: Closure<dyn FnMut(Event)>,
}
const KINDS: [&str; 6] = [
    "station", "presence", "catalog", "track", "expired", "error",
];
impl Drop for Subscription {
    fn drop(&mut self) {
        self.source.close();
        for kind in KINDS {
            let _ = self
                .source
                .remove_event_listener_with_callback(kind, self.listener.as_ref().unchecked_ref());
        }
    }
}
// The server sends presence at least every 15 s. Use wall time for silence
// so waking a sleeping phone detects a half-open connection immediately.
fn clock() -> f64 {
    js_sys::Date::now() / 1000.
}
pub(super) fn live() -> bool {
    read(|r| {
        r.stream.is_some()
            && r.last_event
                .is_some_and(|at| (0.0..40.).contains(&(clock() - at)))
    })
}
pub(super) fn maintain() {
    if read(|r| {
        let Some(subscription) = &r.stream else {
            return true;
        };
        let elapsed = clock() - r.last_event.unwrap_or(r.connected_at);
        // EventSource reconnects on transient network failures. Terminal
        // responses require a new instance, with backoff to avoid rate limits.
        let deadline = if subscription.source.ready_state() == EventSource::CLOSED {
            (2_u32 << r.stream_failures.min(5)) as f64
        } else {
            40.
        };
        !(0.0..deadline).contains(&elapsed)
    }) {
        connect();
        view::connection();
    }
}
pub(super) fn connect() {
    let path = format!("/api/station/events?station_id={}", selected());
    let Ok(source) = EventSource::new(&path) else {
        return;
    };
    let epoch = read(|r| r.epoch);
    let listener = Closure::new(move |event: Event| {
        if read(|r| r.epoch) != epoch {
            return;
        }
        if event.type_() == "error" {
            change(|r| {
                r.listeners = None;
                r.last_event = None;
                r.connected_at = clock();
                r.stream_failures = r.stream_failures.saturating_add(1);
            });
            view::connection();
            return;
        }
        let Some(data) = event.unchecked_ref::<MessageEvent>().data().as_string() else {
            return;
        };
        let Ok(data) = serde_json::from_str::<Value>(&data) else {
            return;
        };
        change(|r| {
            r.last_event = Some(clock());
            r.stream_failures = 0;
        });
        match event.type_().as_str() {
            "station" => apply(data, None),
            "presence" => {
                change(|r| r.listeners = data["connected"].as_u64());
                view::connection();
            }
            "catalog" => spawn_local(reload()),
            "track" => stats(data, false),
            "expired" => spawn_local(async move {
                if read(|r| r.epoch) == epoch {
                    own(&selected(), "");
                    notify("That station isn’t available anymore. Switched to All songs.");
                    tune("main");
                }
            }),
            _ => {}
        }
    });
    for kind in KINDS {
        let _ = source.add_event_listener_with_callback(kind, listener.as_ref().unchecked_ref());
    }
    change(|r| {
        r.stream = Some(Subscription { source, listener });
        r.last_event = None;
        r.connected_at = clock();
        r.listeners = None;
    });
}
