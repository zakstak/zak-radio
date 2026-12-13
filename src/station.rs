//! Station changes run on the database worker. A change and all of its side
//! effects (deck, queue, counters) commit before subscribers can see it.
mod events;
mod manage;
mod playback;
mod program;
mod stats;
mod store;
#[cfg(test)]
mod tests;

use std::{
    sync::Arc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use axum::{Extension, extract::Query, http::StatusCode};
use laravel::http::{IntoResponse, Json, Response};
use parking_lot::Mutex;
use rusqlite::{Connection, OptionalExtension};
use serde::Deserialize;
use tokio::{sync::Semaphore, time};

use crate::{
    App,
    api::{Error, Result},
    catalog::Catalog,
};
use store::Station;

const MAIN: &str = "main";
const LIFETIME: f64 = 86_400.0;
const MAX_TIME: f64 = 1e11;
// Three increments of headroom are reserved by the retained-volume checks.
const MAX_COUNTER: i64 = 9_007_199_254_740_990 - 3;

pub fn routes(route: &mut laravel::routing::Router) {
    route.get("/api/tracks", stats::tracks);
    route.post("/api/reaction", stats::reaction);
    route.get("/api/station", snapshot);
    route.get("/api/station/events", events::stream);
    route.post("/api/control", playback::control);
    route.get("/api/stations", manage::list);
    route.post("/api/stations", manage::create);
    route.patch("/api/stations/{id}", manage::update);
    route.delete("/api/stations/{id}", manage::delete);
}

pub struct Stations {
    clock: Mutex<Clock>,
    events: events::Events,
    programs: Mutex<program::Programs>,
    library: Mutex<Option<Arc<stats::LibraryCache>>>,
    track_reads: Semaphore,
}

struct Clock {
    high: f64,
    sample: Instant,
}

fn wall_time() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
}

impl Clock {
    // Keep advancing on monotonic time across backward wall clock adjustments.
    fn observe(&mut self, raw: f64, sample: Instant) -> f64 {
        let delta = sample.saturating_duration_since(self.sample);
        if delta >= Duration::from_millis(1) {
            self.high += delta.as_secs_f64();
        }
        self.sample = self.sample.max(sample);
        self.high = self.high.max(raw).min(MAX_TIME);
        self.high
    }
}

impl Stations {
    pub fn new(db: &Connection) -> anyhow::Result<Self> {
        let updated: Option<f64> =
            db.query_row("select max(updated_at) from stations", [], |r| r.get(0))?;
        let retained: Option<String> = db
            .query_row(
                "select value from app_metadata where key='logical_clock_high'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        let high = retained
            .as_deref()
            .unwrap_or("0")
            .parse::<f64>()?
            .max(updated.unwrap_or_default());
        Ok(Self {
            clock: Mutex::new(Clock {
                high,
                sample: Instant::now(),
            }),
            events: events::Events::default(),
            programs: Mutex::default(),
            library: Mutex::default(),
            track_reads: Semaphore::new(2),
        })
    }

    fn persist(&self, db: &Connection) -> anyhow::Result<()> {
        let high = self.clock.lock().high;
        anyhow::ensure!(
            (0.0..=MAX_TIME).contains(&high),
            "logical clock high-water mark is invalid"
        );
        db.execute(
            "insert into app_metadata(key, value) values ('logical_clock_high', ?)
             on conflict(key) do update set value=excluded.value
             where cast(app_metadata.value as real)<cast(excluded.value as real)",
            [format!("{high:.6}")],
        )?;
        Ok(())
    }
}

// Each operation observes one catalog version and one logical time.
struct Session<'a> {
    stations: &'a Stations,
    catalog: &'a Catalog,
    now: f64,
}

impl<'a> Session<'a> {
    fn new(stations: &'a Stations, catalog: &'a Catalog) -> Self {
        let now = stations.clock.lock().observe(wall_time(), Instant::now());
        Self {
            stations,
            catalog,
            now,
        }
    }

    fn expiry(&self) -> anyhow::Result<f64> {
        anyhow::ensure!(
            (0.0..=MAX_TIME - LIFETIME).contains(&self.now),
            "station clock has no safe retained timestamp headroom"
        );
        Ok(self.now + LIFETIME)
    }
}

async fn with_session<T: Send + 'static>(
    app: &App,
    operation: impl FnOnce(&Session<'_>, &mut Connection) -> Result<T> + Send + 'static,
) -> Result<T> {
    let state = app.clone();
    app.db(move |db| {
        let catalog = state.catalog.load();
        operation(&Session::new(&state.stations, &catalog), db)
    })
    .await
}

pub fn init(app: &App, db: &mut Connection) -> anyhow::Result<()> {
    let catalog = app.catalog.load();
    Session::new(&app.stations, &catalog).initialize(db)?;
    Session::new(&app.stations, &catalog).advance(db)
}

pub async fn run(app: App) -> anyhow::Result<()> {
    let mut tick = time::interval(Duration::from_millis(250));
    tick.set_missed_tick_behavior(time::MissedTickBehavior::Skip);
    let mut persisted = tick.tick().await;
    loop {
        tokio::select! {
            biased;
            _ = app.stop.cancelled() => break,
            at = tick.tick() => {
                let save = at.duration_since(persisted) >= Duration::from_secs(1);
                if save {
                    persisted = at;
                }
                if with_session(&app, move |session, db| {
                    let result = session.advance(db);
                    if save {
                        session.stations.persist(db)?;
                    }
                    Ok(result?)
                }).await.is_err() {
                    eprintln!("station timer failed");
                }
            }
        }
    }
    let state = app.clone();
    app.db(move |db| Ok(state.stations.persist(db)?))
        .await
        .map_err(|_| anyhow::anyhow!("failed to persist station clock at shutdown"))
}

pub fn catalog_changed(app: &App) {
    // The caches are also keyed by revision to handle an in-flight operation
    // that captured the previous catalog before publication.
    *app.stations.programs.lock() = program::Programs::default();
    app.stations.library.lock().take();
    app.stations
        .events
        .catalog_changed(&app.catalog.load().revision);
}

fn lower_hex(s: &str) -> bool {
    s.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))
}

fn valid_private_id(id: &str) -> bool {
    matches!(id.len(), 12 | 32) && lower_hex(id)
}

fn normalize_id(id: &str) -> Option<&str> {
    match id {
        "" | MAIN => Some(MAIN),
        id if valid_private_id(id) => Some(id),
        _ => None,
    }
}

fn invalid(message: &str) -> Error {
    Error::new(
        StatusCode::BAD_REQUEST,
        format!("invalid station command: {message}"),
    )
}

fn unavailable(err: impl std::fmt::Display) -> Error {
    eprintln!("station storage: {err}");
    Error::new(
        StatusCode::INTERNAL_SERVER_ERROR,
        "station storage unavailable",
    )
}

fn missing() -> Error {
    Error::new(StatusCode::NOT_FOUND, "station not found or expired")
}

#[derive(Deserialize)]
struct StationQuery {
    #[serde(default)]
    station_id: String,
}

impl StationQuery {
    fn id(&self) -> Result<&str> {
        normalize_id(&self.station_id)
            .ok_or_else(|| Error::new(StatusCode::BAD_REQUEST, "invalid station id"))
    }
}

async fn snapshot(
    Extension(app): Extension<App>,
    Query(query): Query<StationQuery>,
) -> Result<Response> {
    with_session(&app, move |session, db| {
        let id = query.id()?;
        let station = Station::read(db, id, session.now)?.ok_or_else(missing)?;
        let mut state = session.snapshot(db, station).map_err(unavailable)?;
        state.can_control = Some(id == MAIN);
        Ok(Json(state).into_response())
    })
    .await
}
