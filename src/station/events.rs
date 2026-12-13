//! Each topic retains one complete update. watch receivers coalesce slow
//! readers without blocking a writer or accumulating per-client queues.
use std::{collections::HashMap, convert::Infallible, time::Duration};

use axum::{
    Extension,
    body::{Body, Bytes},
    extract::Query,
};
use futures_util::{Stream, StreamExt, stream::unfold};
use laravel::http::{IntoResponse, Response};
use parking_lot::Mutex;
use serde_json::json;
use tokio::{
    sync::{mpsc, watch},
    time,
};
use tokio_util::sync::CancellationToken;

use super::{Result, Station, StationQuery, missing, store::Snapshot, with_session};
use crate::App;

#[derive(Clone)]
pub(super) struct Message {
    revision: i64,
    frame: Bytes,
}

#[derive(Clone)]
struct TrackMessage {
    catalog_revision: String,
    message: Message,
}

#[derive(Default)]
pub(super) struct Events {
    stations: Mutex<HashMap<String, watch::Sender<Option<Message>>>>,
    stats: watch::Sender<Option<TrackMessage>>,
    catalog: watch::Sender<Bytes>,
}

fn frame(event: &str, json: &[u8]) -> Bytes {
    let mut bytes = Vec::with_capacity(event.len() + json.len() + 18);
    bytes.extend_from_slice(b"event: ");
    bytes.extend_from_slice(event.as_bytes());
    bytes.extend_from_slice(b"\ndata: ");
    bytes.extend_from_slice(json);
    bytes.extend_from_slice(b"\n\n");
    bytes.into()
}

impl Events {
    pub fn publish(&self, snapshot: &Snapshot) {
        let topics = self.stations.lock();
        let Some(topic) = topics.get(&snapshot.station.id) else {
            return;
        };
        if topic.receiver_count() == 0 {
            return;
        }
        let revision = snapshot.station.revision;
        if topic
            .borrow()
            .as_ref()
            .is_some_and(|last| last.revision >= revision)
        {
            return;
        }
        if let Ok(data) = serde_json::to_vec(snapshot) {
            topic.send_replace(Some(Message {
                revision,
                frame: frame("station", &data),
            }));
        }
    }

    pub fn expire(&self, id: &str) {
        // Drop the sender to release the topic and terminate all its streams.
        if let Some(topic) = self.stations.lock().remove(id) {
            topic.send_replace(None);
        }
    }

    pub fn catalog_changed(&self, revision: &str) {
        self.stats.send_replace(None);
        let data = json!({"catalog_revision": revision}).to_string();
        self.catalog.send_replace(frame("catalog", data.as_bytes()));
    }

    pub fn has_listeners(&self) -> bool {
        self.stats.receiver_count() > 0
    }

    pub fn cached_stats(&self, catalog: &str, revision: i64) -> Option<Message> {
        self.stats
            .borrow()
            .as_ref()
            .filter(|s| s.catalog_revision == catalog && s.message.revision == revision)
            .map(|s| s.message.clone())
    }

    pub fn publish_stats(&self, catalog: &str, revision: i64, data: &[u8]) -> Message {
        let message = Message {
            revision,
            frame: frame("track", data),
        };
        self.stats.send_replace(Some(TrackMessage {
            catalog_revision: catalog.into(),
            message: message.clone(),
        }));
        message
    }

    fn presence(&self, id: &str) -> Bytes {
        let connected = self
            .stations
            .lock()
            .get(id)
            .map_or(0, watch::Sender::receiver_count);
        frame(
            "presence",
            format!(r#"{{"connected":{connected}}}"#).as_bytes(),
        )
    }
}

const EXPIRED: Bytes = Bytes::from_static(b"event: expired\ndata: {\"expired\":true}\n\n");
const HEARTBEAT: Duration = Duration::from_secs(15);

// Hyper pulls response frames and does not expose the underlying socket to
// a route. Release the subscription if the HTTP body stops draining for 30s.
// Reserve space *before* polling the topics so watches keep coalescing.
fn event_body(events: impl Stream<Item = Bytes> + Send + 'static, stop: CancellationToken) -> Body {
    let (tx, rx) = mpsc::channel(1);
    tokio::spawn(async move {
        tokio::pin!(events);
        let pump = async {
            while let Ok(Ok(permit)) = time::timeout(Duration::from_secs(30), tx.reserve()).await {
                let Some(frame) = events.next().await else {
                    break;
                };
                permit.send(frame);
            }
        };
        tokio::select! {
            _ = stop.cancelled() => {}
            _ = tx.closed() => {}
            _ = pump => {}
        }
    });
    Body::from_stream(unfold(rx, |mut rx| async move {
        rx.recv()
            .await
            .map(|frame| (Ok::<_, Infallible>(frame), rx))
    }))
}

pub(super) async fn stream(
    Extension(app): Extension<App>,
    Query(query): Query<StationQuery>,
) -> Result<Response> {
    // Read and subscribe in the same worker turn, so a control cannot slip
    // between the initial snapshot and the first notification.
    let (id, initial, stats, mut updates, mut tracks, mut catalog) =
        with_session(&app, move |session, db| {
            let id = query.id()?;
            let row = Station::read(db, id, session.now)?.ok_or_else(missing)?;
            let snapshot = session.snapshot(db, row)?;
            let initial = Message {
                revision: snapshot.station.revision,
                frame: frame(
                    "station",
                    &serde_json::to_vec(&snapshot).map_err(anyhow::Error::from)?,
                ),
            };
            let stats = session.current_stats(db).ok();
            let events = &session.stations.events;
            let updates = events
                .stations
                .lock()
                .entry(id.into())
                .or_default()
                .subscribe();
            Ok((
                id.to_owned(),
                initial,
                stats,
                updates,
                events.stats.subscribe(),
                events.catalog.subscribe(),
            ))
        })
        .await?;

    let stop = app.stop.clone();
    let stream = async_stream::stream! {
        let events = &app.stations.events;
        let mut revision = initial.revision;
        let mut track_revision = 0;
        yield initial.frame;
        if let Some(stats) = stats {
            track_revision = stats.revision;
            yield stats.frame;
        }
        yield events.presence(&id);
        let mut beat = time::interval_at(time::Instant::now() + HEARTBEAT, HEARTBEAT);
        beat.set_missed_tick_behavior(time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                _ = updates.changed() => {
                    let update = updates.borrow_and_update().clone();
                    let Some(message) = update else {
                        yield EXPIRED;
                        break;
                    };
                    if message.revision > revision {
                        revision = message.revision;
                        yield message.frame;
                    }
                }
                _ = catalog.changed() => {
                    let data = catalog.borrow_and_update().clone();
                    yield data;
                }
                _ = tracks.changed() => {
                    let update = tracks.borrow_and_update().clone();
                    if let Some(TrackMessage { message, .. }) = update
                        && message.revision > track_revision {
                        track_revision = message.revision;
                        yield message.frame;
                    }
                }
                _ = beat.tick() => {
                    let key = id.clone();
                    let result = with_session(&app, move |session, db| {
                        let live = Station::read(db, &key, session.now)?.is_some();
                        Ok((live, session.current_stats(db).ok()))
                    }).await;
                    let Ok((live, stats)) = result else { break };
                    if !live {
                        yield EXPIRED;
                        break;
                    }
                    if let Some(stats) = stats && stats.revision > track_revision {
                        track_revision = stats.revision;
                        yield stats.frame;
                    }
                    yield events.presence(&id);
                    yield Bytes::from_static(b": keep-alive\n\n");
                }
            }
        }
    };
    Ok(event_body(stream, stop)
        .with_header("content-type", "text/event-stream")
        .with_header("cache-control", "no-cache")
        .with_header("connection", "keep-alive")
        .with_header("x-accel-buffering", "no"))
}
