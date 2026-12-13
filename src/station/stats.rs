//! A track event carries the complete catalog's counters. A slow subscriber
//! can therefore discard any number of intermediate revisions safely.
use std::{collections::HashMap, sync::Arc};

use anyhow::ensure;
use axum::{Extension, body::Bytes};
use laravel::http::{IntoResponse, Response};
use rusqlite::{Connection, Transaction, params};
use serde::{Deserialize, Serialize};
use tokio::sync::OnceCell;

use super::{
    Error, MAX_COUNTER, Result, Session, StatusCode, events::Message, wall_time, with_session,
};
use crate::{
    App,
    api::Input,
    catalog::{Catalog, Track},
};

#[derive(Clone, Copy, Default, Serialize)]
pub(super) struct Stats {
    like_count: i64,
    dislike_count: i64,
    skip_count: i64,
    liked: bool,
    disliked: bool,
}

impl Stats {
    fn new(like_count: i64, dislike_count: i64, skip_count: i64) -> Self {
        Self {
            like_count,
            dislike_count,
            skip_count,
            liked: like_count > 0,
            disliked: dislike_count > 0,
        }
    }

    pub fn read(db: &Connection, id: &str) -> rusqlite::Result<Self> {
        db.prepare_cached(
            "select coalesce((select liked from likes where track_id=?1),0),
                    coalesce((select disliked from likes where track_id=?1),0),
                    coalesce((select skip_count from skip_counts where track_id=?1),0)",
        )?
        .query_row([id], |r| Ok(Self::new(r.get(0)?, r.get(1)?, r.get(2)?)))
    }
}

fn all_stats(db: &Connection) -> rusqlite::Result<HashMap<String, Stats>> {
    db.prepare_cached(
        "select track_id, coalesce(liked,0), coalesce(disliked,0), coalesce(skip_count,0)
         from likes full outer join skip_counts using(track_id)",
    )?
    .query_map([], |r| {
        Ok((r.get(0)?, Stats::new(r.get(1)?, r.get(2)?, r.get(3)?)))
    })?
    .collect()
}

pub(super) fn revision(db: &Connection) -> anyhow::Result<i64> {
    let value: String = db
        .prepare_cached("select value from app_metadata where key='track_stats_revision'")?
        .query_row([], |r| r.get(0))?;
    let rev = value.parse()?;
    ensure!(
        (0..=MAX_COUNTER).contains(&rev),
        "invalid track-stat revision"
    );
    Ok(rev)
}

fn increment(tx: &Transaction<'_>) -> rusqlite::Result<i64> {
    tx.query_row(
        "update app_metadata set value=cast(value as integer)+1
         where key='track_stats_revision' and cast(value as integer)<?
         returning cast(value as integer)",
        [MAX_COUNTER],
        |r| r.get(0),
    )
}

pub(super) fn record_skip(tx: &Transaction<'_>, id: &str) -> anyhow::Result<()> {
    let changed = tx.execute(
        "insert into skip_counts(track_id, skip_count) values (?,1)
         on conflict(track_id) do update set skip_count=skip_count+1 where skip_count<?",
        params![id, MAX_COUNTER],
    )?;
    ensure!(changed == 1, "skip count has no safe increment headroom");
    increment(tx)?;
    Ok(())
}

// The library response omits zeros. Station snapshots and events include
// explicit zeros so clients can clear counters on a withdrawn reaction.
#[derive(Serialize)]
struct LibraryTrack<'a> {
    #[serde(flatten)]
    track: &'a Track,
    #[serde(skip_serializing_if = "Option::is_none")]
    like_count: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    dislike_count: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    skip_count: Option<i64>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    liked: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    disliked: bool,
}

#[derive(Serialize)]
struct Library<'a> {
    tracks: Vec<LibraryTrack<'a>>,
    track_stats_revision: i64,
    catalog_revision: &'a str,
}

// Each catalog/stats pair has its own cell. Concurrent listeners share the
// same serialization, and a late result cannot replace a newer revision.
pub(super) struct LibraryCache {
    catalog: Arc<Catalog>,
    revision: i64,
    stats: HashMap<String, Stats>,
    body: OnceCell<Bytes>,
}

impl LibraryCache {
    fn read(app: &App, db: &mut Connection) -> anyhow::Result<Arc<Self>> {
        let catalog = app.catalog.load_full();
        let tx = db.transaction()?;
        let revision = revision(&tx)?;
        let mut cache = app.stations.library.lock();
        if let Some(entry) = &*cache
            && entry.revision == revision
            && entry.catalog.revision == catalog.revision
        {
            return Ok(entry.clone());
        }
        let stats = all_stats(&tx)?;
        tx.commit()?;
        let entry = Arc::new(Self {
            catalog,
            revision,
            stats,
            body: OnceCell::new(),
        });
        *cache = Some(entry.clone());
        Ok(entry)
    }

    fn serialize(&self) -> anyhow::Result<Bytes> {
        let tracks = self
            .catalog
            .tracks
            .iter()
            .map(|track| {
                let stat = self.stats.get(&track.id).copied().unwrap_or_default();
                LibraryTrack {
                    track,
                    liked: stat.liked,
                    disliked: stat.disliked,
                    like_count: stat.liked.then_some(stat.like_count),
                    dislike_count: stat.disliked.then_some(stat.dislike_count),
                    skip_count: (stat.skip_count > 0).then_some(stat.skip_count),
                }
            })
            .collect();
        let library = Library {
            tracks,
            track_stats_revision: self.revision,
            catalog_revision: &self.catalog.revision,
        };
        Ok(serde_json::to_vec(&library)?.into())
    }
}

pub(super) async fn tracks(Extension(app): Extension<App>) -> Result<Response> {
    let _read = app.stations.track_reads.try_acquire().map_err(|_| {
        Error::new(StatusCode::TOO_MANY_REQUESTS, "track catalogue is busy")
            .header("retry-after", 1)
    })?;
    let state = app.clone();
    let entry = app
        .db(move |db| Ok(LibraryCache::read(&state, db)?))
        .await?;
    // Keep serialization of up to 8 MiB of search text off the SQLite worker.
    let body = entry
        .body
        .get_or_try_init(|| async {
            let data = entry.clone();
            tokio::task::spawn_blocking(move || data.serialize()).await?
        })
        .await?;
    Ok(body
        .clone()
        .with_header("content-type", "application/json; charset=utf-8"))
}

#[derive(Serialize)]
struct TrackStat<'a> {
    track_id: &'a str,
    #[serde(flatten)]
    stats: Stats,
}

#[derive(Serialize)]
struct Payload<'a> {
    revision: i64,
    tracks: Vec<TrackStat<'a>>,
    #[serde(flatten)]
    change: Option<TrackStat<'a>>,
}

fn payload(
    db: &Connection,
    catalog: &Catalog,
    revision: i64,
    change: Option<&str>,
) -> anyhow::Result<Bytes> {
    let stats = all_stats(db)?;
    let entry = |id| TrackStat {
        track_id: id,
        stats: stats.get(id).copied().unwrap_or_default(),
    };
    let tracks = catalog
        .tracks
        .iter()
        .map(|t| entry(t.id.as_str()))
        .collect();
    let data = Payload {
        tracks,
        revision,
        change: change.map(entry),
    };
    Ok(serde_json::to_vec(&data)?.into())
}

impl Session<'_> {
    pub fn current_stats(&self, db: &Connection) -> anyhow::Result<Message> {
        let revision = revision(db)?;
        let events = &self.stations.events;
        if let Some(hit) = events.cached_stats(&self.catalog.revision, revision) {
            return Ok(hit);
        }
        let data = payload(db, self.catalog, revision, None)?;
        Ok(events.publish_stats(&self.catalog.revision, revision, &data))
    }
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Reaction {
    track_id: String,
    reaction: String,
    remove: bool,
}

impl Reaction {
    fn apply(&self, tx: &Transaction<'_>) -> Result<()> {
        let column = match self.reaction.as_str() {
            "like" => "liked",
            "dislike" => "disliked",
            _ => {
                return Err(Error::new(
                    StatusCode::BAD_REQUEST,
                    "reaction must be like or dislike",
                ));
            }
        };
        let now = wall_time();
        if self.remove {
            tx.execute(
                &format!(
                    "update likes set {column}=max({column}-1,0), updated_at=? where track_id=?"
                ),
                params![now, self.track_id],
            )?;
        } else {
            let changed = tx.execute(
                &format!("insert into likes(track_id, {column}, updated_at) values (?,1,?)
                    on conflict(track_id) do update set {column}={column}+1, updated_at=excluded.updated_at
                    where {column}<?"),
                params![self.track_id, now, MAX_COUNTER],
            )?;
            if changed != 1 {
                return Err(
                    anyhow::anyhow!("reaction count has no safe increment headroom").into(),
                );
            }
            if self.reaction == "dislike" {
                tx.execute(
                    "delete from station_rotation where track_id=? and station_id in
                     (select station_id from station_definitions where skip_disliked=1)",
                    [&self.track_id],
                )?;
            }
        }
        Ok(())
    }
}

pub(super) async fn reaction(
    Extension(app): Extension<App>,
    Input(request): Input<Reaction>,
) -> Result<Response> {
    with_session(&app, move |session, db| {
        if !session.catalog.index.contains_key(&request.track_id) {
            return Err(Error::new(StatusCode::BAD_REQUEST, "unknown track"));
        }
        let tx = db.transaction()?;
        request.apply(&tx)?;
        let revision = increment(&tx)?;
        let data = payload(&tx, session.catalog, revision, Some(&request.track_id))?;
        tx.commit()?;
        session
            .stations
            .events
            .publish_stats(&session.catalog.revision, revision, &data);
        Ok(data.with_header("content-type", "application/json; charset=utf-8"))
    })
    .await
}
