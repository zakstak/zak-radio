//! Live filter membership and the unplayed part of a saved station's deck.
use std::collections::{HashMap, HashSet, VecDeque};

use chrono::{DateTime, NaiveDate, TimeDelta, Utc};
use rand::seq::SliceRandom;
use rusqlite::{Connection, Transaction};
use serde::Serialize;

use super::{MAIN, Session, Station, store::List};
use crate::{
    catalog::Catalog,
    search::{Query, SearchEntry},
};

fn zero(n: &usize) -> bool {
    *n == 0
}

#[derive(Default, Serialize)]
pub(super) struct Definition {
    pub station_id: String,
    pub name: String,
    pub source_type: String,
    pub filter_mode: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub filter_query: String,
    pub random_mode: String,
    pub skip_disliked: bool,
    pub track_ids: Vec<String>,
    pub created_at: f64,
    pub updated_at: f64,
    pub built_in: bool,
    #[serde(skip_serializing_if = "zero")]
    pub eligible_count: usize,
    #[serde(skip_serializing_if = "zero")]
    pub remaining_count: usize,
}

impl Definition {
    pub fn read(db: &Connection, id: &str) -> rusqlite::Result<Self> {
        let mut definition = db
            .prepare_cached(
                "select name, source_type, filter_mode, filter_query, random_mode, skip_disliked,
                    created_at, updated_at from station_definitions where station_id=?",
            )?
            .query_row([id], |r| {
                Ok(Self {
                    station_id: id.into(),
                    name: r.get(0)?,
                    source_type: r.get(1)?,
                    filter_mode: r.get(2)?,
                    filter_query: r.get(3)?,
                    random_mode: r.get(4)?,
                    skip_disliked: r.get(5)?,
                    created_at: r.get(6)?,
                    updated_at: r.get(7)?,
                    built_in: id == MAIN,
                    ..Self::default()
                })
            })?;
        if definition.source_type == "list" {
            definition.track_ids = List::Tracks.read(db, id)?;
        }
        Ok(definition)
    }

    pub fn remaining(&self, db: &Connection) -> rusqlite::Result<usize> {
        db.prepare_cached("select count(*) from station_rotation where station_id=?")?
            .query_row([&self.station_id], |r| r.get(0))
    }
}

#[derive(Clone, Serialize)]
pub(super) struct Radio {
    station_name: String,
    source_type: String,
    filter_mode: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    filter_query: String,
    random_mode: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    skip_disliked: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    up_next: Vec<String>,
    #[serde(skip_serializing_if = "zero")]
    remaining: usize,
    #[serde(skip_serializing_if = "zero")]
    eligible: usize,
}

#[derive(Default)]
pub(super) struct Programs {
    revision: String,
    entries: Vec<SearchEntry>,
    filters: HashMap<String, FilterResult>,
    previews: HashMap<String, Preview>,
}

struct Preview {
    station_revision: i64,
    stats_revision: i64,
    catalog_revision: String,
    radio: Radio,
}

// Keep one result per station. A query match depends on the *whole* pool,
// since one exact hit anywhere in it suppresses all spelling corrections.
struct FilterResult {
    query: String,
    pool: Vec<usize>,
    matches: Vec<usize>,
}

impl Programs {
    pub fn forget(&mut self, id: &str) {
        self.filters.remove(id);
        self.previews.remove(id);
    }

    fn matches(&mut self, catalog: &Catalog, pool: &mut Vec<usize>, def: &Definition) {
        if self.revision == catalog.revision
            && let Some(hit) = self.filters.get(&def.station_id)
            && hit.query == def.filter_query
            && &hit.pool == pool
        {
            pool.clone_from(&hit.matches);
            return;
        }
        let query = Query::new(&def.filter_query);
        if query.terms.is_empty() {
            return;
        }
        if self.revision != catalog.revision || self.entries.is_empty() {
            self.filters.clear();
            self.entries = catalog
                .tracks
                .iter()
                .map(|t| {
                    SearchEntry::new([
                        &t.title,
                        &t.artist,
                        &t.group,
                        &t.source,
                        &t.summary,
                        &t.search_text,
                    ])
                })
                .collect();
            self.revision.clone_from(&catalog.revision);
        }
        // A spelling correction is allowed only if the filtered pool contains
        // no exact match. Disliked tracks are removed after both passes.
        let collect = |fuzzy| {
            pool.iter()
                .copied()
                .filter(|&i| self.entries[i].score(&query, fuzzy).is_some())
                .collect::<Vec<_>>()
        };
        let mut matches = collect(false);
        if matches.is_empty() {
            matches = collect(true);
        }
        let source = std::mem::replace(pool, matches);
        self.filters.insert(
            def.station_id.clone(),
            FilterResult {
                query: def.filter_query.clone(),
                pool: source,
                matches: pool.clone(),
            },
        );
    }
}

fn created_at(raw: &str) -> Option<DateTime<Utc>> {
    if let Ok(time) = DateTime::parse_from_rfc3339(raw) {
        return Some(time.to_utc());
    }
    Some(
        NaiveDate::parse_from_str(raw, "%Y-%m-%d")
            .ok()?
            .and_hms_opt(0, 0, 0)?
            .and_utc(),
    )
}

impl Session<'_> {
    fn pool(&self, db: &Connection, def: &Definition) -> rusqlite::Result<Vec<usize>> {
        let mut liked = HashSet::new();
        let mut disliked = HashSet::new();
        if def.filter_mode == "liked" || def.skip_disliked {
            let mut stmt = db.prepare_cached(
                "select track_id, liked>0, disliked>0 from likes where liked>0 or disliked>0",
            )?;
            let mut rows = stmt.query([])?;
            while let Some(row) = rows.next()? {
                if row.get(1)? {
                    liked.insert(row.get::<_, String>(0)?);
                }
                if row.get(2)? {
                    disliked.insert(row.get::<_, String>(0)?);
                }
            }
        }
        let tracks = &self.catalog.tracks;
        let mut pool = if def.source_type == "list" {
            def.track_ids
                .iter()
                .filter_map(|id| self.catalog.index.get(id).copied())
                .collect::<Vec<_>>()
        } else {
            (0..tracks.len()).collect()
        };
        match def.filter_mode.as_str() {
            "liked" => pool.retain(|&i| liked.contains(&tracks[i].id)),
            "covers" => pool.retain(|&i| tracks[i].has_cover),
            "recent" => {
                let dates: Vec<_> = tracks.iter().map(|t| created_at(&t.created_at)).collect();
                let Some(newest) = dates.iter().flatten().max() else {
                    return Ok(vec![]);
                };
                let cutoff = *newest - TimeDelta::days(180);
                pool.retain(|&i| dates[i].is_some_and(|date| date >= cutoff));
            }
            _ => {}
        }
        if def.source_type == "filter" && !def.filter_query.is_empty() {
            self.stations
                .programs
                .lock()
                .matches(self.catalog, &mut pool, def);
        }
        if def.skip_disliked {
            pool.retain(|&i| !disliked.contains(&tracks[i].id));
        }
        Ok(pool)
    }

    pub fn eligible(&self, db: &Connection, def: &Definition) -> rusqlite::Result<Vec<String>> {
        Ok(self
            .pool(db, def)?
            .into_iter()
            .map(|i| self.catalog.tracks[i].id.clone())
            .collect())
    }

    pub fn eligible_count(&self, db: &Connection, def: &Definition) -> rusqlite::Result<usize> {
        if !def.skip_disliked && def.filter_mode == "all" && def.filter_query.is_empty() {
            return Ok(if def.source_type == "list" {
                def.track_ids.len()
            } else {
                self.catalog.tracks.len()
            });
        }
        Ok(self.pool(db, def)?.len())
    }

    pub fn radio(&self, db: &Connection, station: &Station) -> anyhow::Result<Radio> {
        let id = station.id.as_str();
        // The preview may include a long list or an expensive live search.
        // Cache only committed reads. Transactional snapshots see their own edits.
        let stats_revision = if db.is_autocommit() {
            let stats_revision = super::stats::revision(db)?;
            if let Some(hit) = self.stations.programs.lock().previews.get(id)
                && hit.catalog_revision == self.catalog.revision
                && hit.station_revision == station.revision
                && hit.stats_revision == stats_revision
            {
                return Ok(hit.radio.clone());
            }
            Some(stats_revision)
        } else {
            None
        };
        let def = Definition::read(db, id)?;
        let up_next = db.prepare_cached(
            "select track_id from station_rotation where station_id=? order by position limit 100"
        )?.query_map([id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        let radio = Radio {
            eligible: self.eligible_count(db, &def)?,
            remaining: def.remaining(db)?,
            up_next,
            station_name: def.name,
            source_type: def.source_type,
            filter_mode: def.filter_mode,
            filter_query: def.filter_query,
            random_mode: def.random_mode,
            skip_disliked: def.skip_disliked,
        };
        if let Some(stats_revision) = stats_revision {
            self.stations.programs.lock().previews.insert(
                id.into(),
                Preview {
                    station_revision: station.revision,
                    stats_revision,
                    catalog_revision: self.catalog.revision.clone(),
                    radio: radio.clone(),
                },
            );
        }
        Ok(radio)
    }

    pub fn ensure_rotation(
        &self,
        tx: &Transaction<'_>,
        station: &Station,
        def: &Definition,
    ) -> anyhow::Result<()> {
        let eligible = self.eligible(tx, def)?;
        let mut deck = Deck::load(tx, def, eligible, &station.track_id)?;
        deck.prepare(&station.track_id);
        deck.save(tx, &station.id)?;
        Ok(())
    }

    pub fn reset_rotation(
        &self,
        tx: &Transaction<'_>,
        station: &mut Station,
        def: &Definition,
        pause_empty: bool,
    ) -> anyhow::Result<()> {
        let eligible = self.eligible(tx, def)?;
        if let Some(first) = eligible.first() {
            if !eligible.contains(&station.track_id) {
                station.set_track(first.clone(), self.now);
            }
        } else if pause_empty {
            station.position = self.position(station);
            station.playing = false;
        }
        let mut deck = Deck::new(def, eligible);
        deck.prepare(&station.track_id);
        deck.save(tx, &station.id)?;
        Ok(())
    }
}

// A catch-up across many boundaries reads, filters and persists the deck
// once, regardless of how many songs were consumed in this transaction.
pub(super) struct Deck {
    eligible: Vec<String>,
    remaining: VecDeque<String>,
    random: bool,
    // A persisted deck needs only deletions until the next shuffle. Its
    // SQLite positions preserve order even with gaps (as after a dislike).
    removed: Option<Vec<String>>,
}

impl Deck {
    fn new(def: &Definition, eligible: Vec<String>) -> Self {
        Self {
            eligible,
            remaining: VecDeque::new(),
            random: def.random_mode == "true_random",
            removed: None,
        }
    }

    pub fn load(
        db: &Connection,
        def: &Definition,
        eligible: Vec<String>,
        current: &str,
    ) -> rusqlite::Result<Self> {
        let mut deck = Self::new(def, eligible);
        if !deck.random {
            let allowed: HashSet<_> = deck.eligible.iter().collect();
            let mut removed = Vec::new();
            for id in List::Rotation.read(db, &def.station_id)? {
                if id != current && allowed.contains(&id) {
                    deck.remaining.push_back(id);
                } else {
                    removed.push(id);
                }
            }
            deck.removed = Some(removed);
        }
        Ok(deck)
    }

    fn prepare(&mut self, current: &str) {
        if self.random {
            return;
        }
        if self.remaining.is_empty() {
            self.removed = None;
            self.remaining
                .extend(self.eligible.iter().filter(|id| *id != current).cloned());
            self.remaining.make_contiguous().shuffle(&mut rand::rng());
        }
    }

    pub fn next(&mut self, current: &str) -> String {
        if self.random && !self.eligible.is_empty() {
            return self.eligible[rand::random_range(0..self.eligible.len())].clone();
        }
        self.prepare(current);
        let Some(next) = self.remaining.pop_front() else {
            return current.into();
        };
        if let Some(removed) = &mut self.removed {
            removed.push(next.clone());
        }
        next
    }

    pub fn save(&mut self, tx: &Transaction<'_>, id: &str) -> rusqlite::Result<()> {
        let Some(removed) = &self.removed else {
            return List::Rotation.replace(tx, id, self.remaining.make_contiguous());
        };
        let mut delete =
            tx.prepare_cached("delete from station_rotation where station_id=? and track_id=?")?;
        for track in removed {
            delete.execute([id, track])?;
        }
        Ok(())
    }
}
