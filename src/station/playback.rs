use std::collections::VecDeque;

use anyhow::ensure;
use axum::Extension;
use laravel::http::{IntoResponse, Json, Response};
use rusqlite::{Transaction, params};
use serde::Deserialize;

use super::{
    Error, Result, Session, Station, StatusCode, invalid, normalize_id,
    program::{Deck, Definition},
    stats,
    store::List,
    unavailable, with_session,
};
use crate::{App, api::Input};

const QUEUE_LIMIT: usize = 100;
const EARLY_SKIP: f64 = 6.0;
const MIN_DURATION: f64 = 0.05;

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Command {
    station_id: String,
    owner_token: String,
    action: String,
    track_id: String,
    position: Option<f64>,
    repeat_one: Option<bool>,
    shuffle: Option<bool>,
    skip_disliked: Option<bool>,
    random_mode: String,
}

pub(super) async fn control(
    Extension(app): Extension<App>,
    Input(cmd): Input<Command>,
) -> Result<Response> {
    with_session(&app, move |session, db| {
        let id = normalize_id(&cmd.station_id)
            .ok_or_else(|| Error::new(StatusCode::BAD_REQUEST, "invalid station command"))?;
        let tx = db.transaction()?;
        let mut station = Station::controlled(&tx, id, &cmd.owner_token, session.now)?;
        if !station.saved && station.expires_at.is_some() {
            station.expires_at = Some(session.expiry().map_err(unavailable)?);
        }
        session.normalize(&tx, &mut station).map_err(unavailable)?;
        session.apply(&tx, &mut station, cmd)?;
        // Playing or seeking to the exact end must cross the boundary now.
        station.updated_at = session.now;
        session.normalize(&tx, &mut station).map_err(unavailable)?;
        let mut state = session.commit(tx, station).map_err(unavailable)?;
        state.can_control = Some(true);
        // A committed control must succeed even if the stats refresh fails.
        if session.stations.events.has_listeners()
            && let Err(err) = session.current_stats(db)
        {
            eprintln!("publish track statistics: {err:#}");
        }
        Ok(Json(state).into_response())
    })
    .await
}

impl Station {
    pub fn set_track(&mut self, id: String, now: f64) {
        self.track_id = id;
        self.position = 0.0;
        self.track_changed_at = now;
    }
}

enum Sequence {
    Queue(VecDeque<String>),
    Radio(Deck),
    Empty,
}

impl Sequence {
    fn load(
        session: &Session<'_>,
        tx: &Transaction<'_>,
        station: &Station,
    ) -> anyhow::Result<Self> {
        if !station.saved {
            return Ok(Self::Queue(List::Queue.read(tx, &station.id)?.into()));
        }
        let def = Definition::read(tx, &station.id)?;
        let eligible = session.eligible(tx, &def)?;
        if eligible.is_empty() {
            return Ok(Self::Empty);
        }
        Ok(Self::Radio(Deck::load(
            tx,
            &def,
            eligible,
            &station.track_id,
        )?))
    }

    fn next(&mut self, session: &Session<'_>, station: &Station) -> String {
        match self {
            Self::Radio(deck) => deck.next(&station.track_id),
            Self::Empty => station.track_id.clone(),
            Self::Queue(queue) => queue.pop_front().unwrap_or_else(|| {
                if station.shuffle {
                    session.random(station)
                } else {
                    session.ordered(station, 1)
                }
            }),
        }
    }

    fn save(mut self, tx: &Transaction<'_>, station: &Station) -> rusqlite::Result<()> {
        match &mut self {
            Self::Radio(deck) => deck.save(tx, &station.id),
            Self::Queue(queue) => List::Queue.replace(tx, &station.id, queue.make_contiguous()),
            Self::Empty => Ok(()),
        }
    }
}

impl Session<'_> {
    fn duration(&self, station: &Station) -> f64 {
        self.catalog
            .get(&station.track_id)
            .map_or(0.0, |t| t.duration)
    }

    pub fn position(&self, station: &Station) -> f64 {
        let elapsed = if station.playing {
            (self.now - station.updated_at).max(0.0)
        } else {
            0.0
        };
        self.clamp(station, station.position + elapsed)
    }

    fn clamp(&self, station: &Station, value: f64) -> f64 {
        let duration = self.duration(station);
        if duration > 0.0 {
            value.clamp(0.0, duration)
        } else {
            value.max(0.0)
        }
    }

    fn ordered(&self, station: &Station, delta: isize) -> String {
        let i = self.catalog.index[&station.track_id] as isize;
        let index = (i + delta).rem_euclid(self.catalog.tracks.len() as isize);
        self.catalog.tracks[index as usize].id.clone()
    }

    fn random(&self, station: &Station) -> String {
        let tracks = &self.catalog.tracks;
        if tracks.len() < 2 {
            return station.track_id.clone();
        }
        let mut i = rand::random_range(0..tracks.len() - 1);
        if i >= self.catalog.index[&station.track_id] {
            i += 1;
        }
        tracks[i].id.clone()
    }

    pub fn normalize(&self, tx: &Transaction<'_>, station: &mut Station) -> anyhow::Result<bool> {
        let mut duration = self.duration(station);
        let mut elapsed = station.position + (self.now - station.updated_at).max(0.0);
        if !station.playing || duration <= 0.0 || elapsed < duration {
            return Ok(false);
        }
        if station.repeat_one {
            elapsed %= duration;
        } else {
            let mut sequence = Sequence::load(self, tx, station)?;
            if !station.shuffle && !matches!(&sequence, Sequence::Queue(q) if !q.is_empty()) {
                let cycle: f64 = self.catalog.tracks.iter().map(|t| t.duration).sum();
                if cycle > 0.0 && elapsed >= cycle {
                    elapsed %= cycle;
                }
            }
            // A station can have years of unobserved playback at startup.
            // Skip whole ordered cycles and cap non-deterministic catch-up.
            let limit = if station.shuffle { 64 } else { 10_000 };
            let mut steps = 0;
            while elapsed >= duration {
                let previous = elapsed;
                elapsed -= duration;
                ensure!(elapsed < previous, "station normalization made no progress");
                station.track_id = sequence.next(self, station);
                duration = self.duration(station);
                ensure!(
                    duration.is_finite() && duration >= MIN_DURATION,
                    "catalog contains a track with invalid duration"
                );
                steps += 1;
                if steps == limit {
                    if station.shuffle && !station.saved {
                        station.track_id = self.random(station);
                        duration = self.duration(station);
                    }
                    elapsed %= duration;
                    break;
                }
            }
            if steps > 0 {
                sequence.save(tx, station)?;
            }
        }
        station.position = elapsed;
        station.updated_at = self.now;
        station.track_changed_at = self.now - elapsed;
        Ok(true)
    }

    fn record_early(&self, tx: &Transaction<'_>, station: &Station) -> anyhow::Result<()> {
        let position = self.position(station);
        if station.saved && position <= EARLY_SKIP && position < self.duration(station) {
            stats::record_skip(tx, &station.track_id)?;
        }
        Ok(())
    }

    fn select(&self, tx: &Transaction<'_>, station: &mut Station, id: String) -> Result<()> {
        if !self.catalog.index.contains_key(&id) {
            return Err(invalid("unknown track"));
        }
        if station.track_id != id {
            self.record_early(tx, station).map_err(unavailable)?;
        }
        station.set_track(id, self.now);
        Ok(())
    }

    fn apply(&self, tx: &Transaction<'_>, station: &mut Station, cmd: Command) -> Result<()> {
        let current = self.position(station);
        match cmd.action.as_str() {
            "play" | "pause" => {
                station.position = current;
                station.playing = cmd.action == "play";
            }
            "seek" | "relative_seek" => {
                let position = cmd
                    .position
                    .ok_or_else(|| invalid("position is required"))?;
                let start = if cmd.action == "relative_seek" {
                    current
                } else {
                    0.0
                };
                station.position = self.clamp(station, start + position);
            }
            "select" => {
                if cmd.track_id.is_empty() {
                    return Err(invalid("track_id is required"));
                }
                self.select(tx, station, cmd.track_id)?;
            }
            "next" | "prev" | "random" => {
                self.record_early(tx, station).map_err(unavailable)?;
                let id = match cmd.action.as_str() {
                    "prev" => self.ordered(station, -1),
                    "random" => self.random(station),
                    _ => {
                        let mut sequence = Sequence::load(self, tx, station)?;
                        let next = sequence.next(self, station);
                        sequence.save(tx, station)?;
                        next
                    }
                };
                station.set_track(id, self.now);
            }
            "set_repeat_one" => {
                station.position = current;
                station.repeat_one = cmd
                    .repeat_one
                    .ok_or_else(|| invalid("repeat_one is required"))?;
            }
            "set_shuffle" => {
                station.position = current;
                station.shuffle = cmd.shuffle.ok_or_else(|| invalid("shuffle is required"))?;
            }
            "play_next" | "add_to_queue" => {
                if station.saved {
                    return Err(invalid("radio does not accept queued tracks"));
                }
                if !self.catalog.index.contains_key(&cmd.track_id) {
                    return Err(invalid("unknown track"));
                }
                let mut queue = List::Queue.read(tx, &station.id)?;
                if queue.len() >= QUEUE_LIMIT {
                    return Err(Error::new(
                        StatusCode::CONFLICT,
                        "this station queue is full",
                    ));
                }
                let index = if cmd.action == "play_next" {
                    0
                } else {
                    queue.len()
                };
                queue.insert(index, cmd.track_id);
                List::Queue.replace(tx, &station.id, &queue)?;
            }
            "queue_remove" | "queue_move_up" | "queue_move_down" | "queue_play" => {
                self.edit_queue(tx, station, cmd)?;
            }
            "set_station_random_mode" | "set_station_skip_disliked" => {
                if cmd.action == "set_station_random_mode" {
                    if !station.saved || !matches!(cmd.random_mode.as_str(), "true_random" | "deck")
                    {
                        return Err(invalid("station random mode must be true_random or deck"));
                    }
                    tx.execute("update station_definitions set random_mode=?, updated_at=? where station_id=?",
                        params![cmd.random_mode, self.now, station.id])?;
                } else {
                    let skip = cmd
                        .skip_disliked
                        .filter(|_| station.saved)
                        .ok_or_else(|| invalid("station disliked filter is required"))?;
                    tx.execute("update station_definitions set skip_disliked=?, updated_at=? where station_id=?",
                        params![skip, self.now, station.id])?;
                }
                let definition = Definition::read(tx, &station.id)?;
                self.reset_rotation(tx, station, &definition, true)?;
            }
            _ => return Err(invalid("unsupported action")),
        }
        Ok(())
    }

    fn edit_queue(&self, tx: &Transaction<'_>, station: &mut Station, cmd: Command) -> Result<()> {
        let position = cmd
            .position
            .filter(|p| !station.saved && p.is_finite())
            .ok_or_else(|| invalid("a queue position is required"))?;
        let mut queue = List::Queue.read(tx, &station.id)?;
        if position < 0.0 || position >= queue.len() as f64 || position.fract() != 0.0 {
            return Err(invalid("queue position changed; try again"));
        }
        let index = position as usize;
        if queue[index] != cmd.track_id {
            return Err(invalid("queue song changed; try again"));
        }
        match cmd.action.as_str() {
            "queue_move_up" | "queue_move_down" => {
                let delta = if cmd.action == "queue_move_up" { -1 } else { 1 };
                let target = index
                    .checked_add_signed(delta)
                    .filter(|&i| i < queue.len())
                    .ok_or_else(|| invalid("song is already at the end of the queue"))?;
                queue.swap(index, target);
            }
            _ => {
                queue.remove(index);
            }
        }
        List::Queue.replace(tx, &station.id, &queue)?;
        if cmd.action == "queue_play" {
            station.playing = true;
            self.select(tx, station, cmd.track_id)?;
        } else {
            station.position = self.position(station);
        }
        Ok(())
    }
}
