use anyhow::{Context, ensure};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::Serialize;
use subtle::ConstantTimeEq;

use super::{
    Error, MAIN, MAX_COUNTER, Result, Session, StatusCode, missing,
    program::{Definition, Radio},
    stats::Stats,
};

#[derive(Serialize)]
pub(super) struct Station {
    #[serde(rename = "station_id")]
    pub id: String,
    kind: String,
    #[serde(skip)]
    owner_hash: String,
    pub track_id: String,
    pub position: f64,
    pub playing: bool,
    pub repeat_one: bool,
    pub shuffle: bool,
    pub updated_at: f64,
    pub track_changed_at: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<f64>,
    pub revision: i64,
    pub saved: bool,
}

#[derive(Serialize)]
pub(super) struct Snapshot {
    #[serde(flatten)]
    pub station: Station,
    #[serde(flatten)]
    stats: Stats,
    #[serde(flatten)]
    radio: Option<Radio>,
    queue: Vec<String>,
    server_time: f64,
    catalog_revision: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub can_control: Option<bool>,
}

impl Station {
    pub fn read(db: &Connection, id: &str, now: f64) -> rusqlite::Result<Option<Self>> {
        db.prepare_cached(
            "select id, kind, owner_hash, track_id, position, playing, repeat_one, shuffle,
                    s.updated_at, track_changed_at, expires_at, revision, d.station_id is not null
             from stations s left join station_definitions d on d.station_id=s.id
             where s.id=? and (kind='shared' or expires_at>? or d.station_id is not null)",
        )?
        .query_row(params![id, now], |r| {
            Ok(Self {
                id: r.get(0)?,
                kind: r.get(1)?,
                owner_hash: r.get(2)?,
                track_id: r.get(3)?,
                position: r.get(4)?,
                playing: r.get(5)?,
                repeat_one: r.get(6)?,
                shuffle: r.get(7)?,
                updated_at: r.get(8)?,
                track_changed_at: r.get(9)?,
                expires_at: r.get(10)?,
                revision: r.get(11)?,
                saved: r.get(12)?,
            })
        })
        .optional()
    }

    pub fn authorize(&self, token: &str) -> Result<()> {
        if self.kind == "shared"
            || (!token.is_empty()
                && bool::from(
                    crate::digest(token)
                        .as_bytes()
                        .ct_eq(self.owner_hash.as_bytes()),
                ))
        {
            return Ok(());
        }
        Err(Error::new(
            StatusCode::FORBIDDEN,
            "this station is listen-only",
        ))
    }

    pub fn controlled(db: &Connection, id: &str, token: &str, now: f64) -> Result<Self> {
        let station = Self::read(db, id, now)?.ok_or_else(missing)?;
        station.authorize(token)?;
        Ok(station)
    }

    fn save(&mut self, tx: &Transaction<'_>, now: f64) -> anyhow::Result<()> {
        ensure!(
            (1..MAX_COUNTER).contains(&self.revision),
            "station revision has no safe increment headroom"
        );
        self.updated_at = now;
        let count = tx.execute(
            "update stations set track_id=?, position=?, playing=?, repeat_one=?, shuffle=?,
             updated_at=?, track_changed_at=?, expires_at=?, revision=revision+1
             where id=? and revision=? and (kind='shared' or expires_at>? or
               exists(select 1 from station_definitions where station_id=stations.id))",
            params![
                self.track_id,
                self.position,
                self.playing,
                self.repeat_one,
                self.shuffle,
                now,
                self.track_changed_at,
                self.expires_at,
                self.id,
                self.revision,
                now
            ],
        )?;
        ensure!(count == 1, "station changed while updating");
        self.revision += 1;
        Ok(())
    }
}

// These three ordered collections share the same SQLite layout. The table
// name is always chosen here, never supplied by a request.
#[derive(Clone, Copy)]
pub(super) enum List {
    Queue,
    Tracks,
    Rotation,
}

impl List {
    fn table(self) -> &'static str {
        match self {
            Self::Queue => "station_queue",
            Self::Tracks => "station_tracks",
            Self::Rotation => "station_rotation",
        }
    }

    pub fn read(self, db: &Connection, id: &str) -> rusqlite::Result<Vec<String>> {
        db.prepare_cached(&format!(
            "select track_id from {} where station_id=? order by position",
            self.table()
        ))?
        .query_map([id], |r| r.get(0))?
        .collect()
    }

    pub fn replace(
        self,
        tx: &Transaction<'_>,
        id: &str,
        entries: &[String],
    ) -> rusqlite::Result<()> {
        let table = self.table();
        tx.prepare_cached(&format!("delete from {table} where station_id=?"))?
            .execute([id])?;
        let mut insert = tx.prepare_cached(&format!(
            "insert into {table}(station_id, position, track_id) values (?, ?, ?)"
        ))?;
        for (index, track) in entries.iter().enumerate() {
            insert.execute(params![id, index, track])?;
        }
        Ok(())
    }
}

impl Session<'_> {
    pub fn initialize(&self, db: &mut Connection) -> anyhow::Result<()> {
        let first = &self
            .catalog
            .tracks
            .first()
            .context("catalog has no playable tracks")?
            .id;
        let tx = db.transaction()?;
        tx.execute(
            "insert into stations(id, kind, track_id, shuffle, created_at, updated_at, track_changed_at)
             values ('main','shared',?1,1,?2,?2,?2) on conflict(id) do nothing",
            params![first, self.now],
        )?;
        tx.execute(
            "update stations set repeat_one=0, shuffle=1, revision=revision+1
             where id='main' and (repeat_one<>0 or shuffle<>1) and revision<?",
            [MAX_COUNTER],
        )?;
        tx.execute("delete from station_queue where station_id='main'", [])?;
        tx.execute(
            "insert into station_definitions(station_id, name, source_type, created_at, updated_at)
             values ('main','All songs','filter',?1,?1) on conflict(station_id) do nothing",
            [self.now],
        )?;
        let mut main = Station::read(&tx, MAIN, self.now)?.context("missing main station")?;
        if !self.catalog.index.contains_key(&main.track_id) {
            main.set_track(first.clone(), self.now);
            main.playing = false;
            main.save(&tx, self.now)?;
        }
        // Use a single scan per table even if the entire archive was replaced.
        let ids = serde_json::to_string(&self.catalog.index.keys().collect::<Vec<_>>())?;
        tx.execute(
            "delete from stations where id<>'main' and track_id not in (select value from json_each(?))",
            [&ids],
        )?;
        for table in [
            "likes",
            "skip_counts",
            "station_queue",
            "station_tracks",
            "station_rotation",
        ] {
            tx.execute(
                &format!(
                    "delete from {table} where track_id not in (select value from json_each(?))"
                ),
                [&ids],
            )?;
        }
        let definition = Definition::read(&tx, MAIN)?;
        self.ensure_rotation(&tx, &main, &definition)?;
        tx.commit()?;
        Ok(())
    }

    pub fn delete_expired(&self, db: &Connection) -> anyhow::Result<()> {
        let ids = db
            .prepare_cached(
                "delete from stations where kind='temporary' and expires_at<=?
             and not exists(select 1 from station_definitions d where d.station_id=stations.id)
             returning id",
            )?
            .query_map([self.now], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for id in ids {
            self.stations.events.expire(&id);
        }
        Ok(())
    }

    pub fn advance(&self, db: &mut Connection) -> anyhow::Result<()> {
        // Stay read-only between boundaries. A single scan covers every
        // playing or expiring station, without opening a transaction per player.
        let mut expired = false;
        let mut ids = Vec::new();
        {
            let mut stmt = db.prepare_cached(
                "select id, track_id, position + max(0, ?1-updated_at),
                        kind='temporary' and expires_at<=?1 and not exists(
                            select 1 from station_definitions where station_id=stations.id
                        ) as expired
                 from stations where playing=1 or expired",
            )?;
            let mut rows = stmt.query([self.now])?;
            while let Some(row) = rows.next()? {
                if row.get::<_, bool>(3)? {
                    expired = true;
                    continue;
                }
                let track = row.get_ref(1)?.as_str()?;
                let elapsed: f64 = row.get(2)?;
                if self
                    .catalog
                    .get(track)
                    .is_some_and(|t| elapsed >= t.duration)
                {
                    ids.push(row.get::<_, String>(0)?);
                }
            }
        }
        if expired {
            self.delete_expired(db)?;
        }
        for id in ids {
            let tx = db.transaction()?;
            let Some(mut station) = Station::read(&tx, &id, self.now)? else {
                continue;
            };
            if self.normalize(&tx, &mut station)? {
                self.commit(tx, station)?;
            }
        }
        Ok(())
    }

    pub fn commit(&self, tx: Transaction<'_>, mut station: Station) -> anyhow::Result<Snapshot> {
        station.save(&tx, self.now)?;
        let state = self.snapshot(&tx, station)?;
        tx.commit()?;
        self.stations.events.publish(&state);
        Ok(state)
    }

    pub fn snapshot(&self, db: &Connection, mut station: Station) -> anyhow::Result<Snapshot> {
        let stats = Stats::read(db, &station.track_id)?;
        let queue = List::Queue.read(db, &station.id)?;
        let radio = if station.saved {
            station.expires_at = None;
            Some(self.radio(db, &station)?)
        } else {
            None
        };
        station.position = self.position(&station);
        Ok(Snapshot {
            station,
            stats,
            radio,
            queue,
            server_time: self.now,
            catalog_revision: self.catalog.revision.clone(),
            can_control: None,
        })
    }
}
