//! Replay historical upgrades one transaction at a time. The version advances
//! with its data so that an interrupted upgrade can restart at the next step.
use anyhow::{Context, Result, bail};
use rusqlite::{Connection, OptionalExtension};

use super::{MAX_TIMESTAMP, REVISION_LIMIT, SCHEMA, VERSION, schema};

mod stations;

pub(super) fn run(db: &mut Connection, version: i64, populated: bool) -> Result<()> {
    if version == 0 && !populated {
        let tx = db.transaction()?;
        tx.execute_batch(SCHEMA)?;
        tx.execute_batch(
            "insert into app_metadata(key, value) values
                ('track_stats_revision', '0'), ('logical_clock_high', '0.000000')",
        )?;
        tx.pragma_update(None, "user_version", VERSION)?;
        tx.commit()?;
        return Ok(());
    }
    for next in version + 1..=VERSION {
        let tx = db.transaction()?;
        apply(&tx, next).with_context(|| format!("migration {next}"))?;
        tx.pragma_update(None, "user_version", next)?;
        tx.commit()
            .with_context(|| format!("commit migration {next}"))?;
    }
    Ok(())
}

fn apply(db: &Connection, next: i64) -> Result<()> {
    match next {
        1 => db.execute_batch(include_str!("migrations/01_auxiliary.sql"))?,
        2 => {
            stations::consolidate(db)?;
            db.execute_batch(schema::definition("stations_expiry")?)?;
        }
        3 => {
            db.execute_batch(
                "create table skip_counts (
                    track_id text primary key,
                    skip_count integer not null default 0 check(skip_count >= 0)
                )",
            )?;
            if has_table(db, "skips")? {
                db.execute_batch(
                    "insert into skip_counts(track_id, skip_count)
                     select track_id, count(*) from skips group by track_id;
                     drop table skips;",
                )?;
            }
        }
        4 => {
            db.execute_batch(
                "alter table reader_segments add column audio_sha256 text not null default '';
                 create table app_metadata ( key text primary key, value text not null );",
            )?;
            db.execute_batch(schema::capacity_trigger(next)?)?;
        }
        5 => rebuild_stations(db, next, include_str!("migrations/05_station_identity.sql"))?,
        6 => rebuild_stations(db, next, include_str!("migrations/06_station_ids.sql"))?,
        7 => {
            if !has_column(db, "reader_playback", "revision")? {
                db.execute_batch(
                    "alter table reader_playback add column revision integer not null default 0
                     check(revision >= 0)",
                )?;
            }
        }
        8 => db.execute_batch(include_str!("migrations/08_playback.sql"))?,
        9 => db.execute_batch(
            "alter table stations add column creator_bucket text not null default ''",
        )?,
        10 => {
            db.execute_batch("drop trigger temporary_station_capacity")?;
            db.execute_batch(schema::capacity_trigger(next)?)?;
        }
        11 => rebuild_stations(db, next, include_str!("migrations/11_attribution.sql"))?,
        12 => {
            db.execute_batch(
                "insert or ignore into app_metadata(key,value) values ('track_stats_revision','0')",
            )?;
            reset_exhausted_revision(db)?;
            rebuild_stations(db, next, include_str!("migrations/12_counters.sql"))?;
        }
        13 => reserve_headroom(db)?,
        14 => db.execute_batch(include_str!("migrations/14_creation_keys.sql"))?,
        15 => db.execute_batch(include_str!("migrations/15_queue.sql"))?,
        16 => {
            if !has_column(db, "likes", "disliked")? {
                db.execute_batch(
                    "alter table likes add column disliked integer not null default 0
                     check(disliked between 0 and 9007199254740990)",
                )?;
            }
        }
        17 => db.execute_batch(include_str!("migrations/17_programming.sql"))?,
        18 => db.execute_batch(include_str!("migrations/18_saved_stations.sql"))?,
        19 => {
            if !has_table(db, "song_upload_keys")? {
                db.execute_batch(schema::definition("song_upload_keys")?)?;
            }
        }
        _ => bail!("missing migration {next}"),
    }
    Ok(())
}

fn has_table(db: &Connection, table: &str) -> rusqlite::Result<bool> {
    db.query_row(
        "select exists(select 1 from sqlite_schema where type='table' and name=?)",
        [table],
        |row| row.get(0),
    )
}

fn has_column(db: &Connection, table: &str, column: &str) -> rusqlite::Result<bool> {
    db.query_row(
        "select exists(select 1 from pragma_table_xinfo(?) where name=?)",
        [table, column],
        |row| row.get(0),
    )
}

fn rebuild_stations(db: &Connection, version: i64, sql: &str) -> Result<()> {
    db.execute_batch(sql)?;
    db.execute_batch(schema::definition("stations_expiry")?)?;
    db.execute_batch(schema::capacity_trigger(version)?)?;
    Ok(())
}

fn reset_exhausted_revision(db: &Connection) -> Result<()> {
    let raw: String = db.query_row(
        "select value from app_metadata where key='track_stats_revision'",
        [],
        |row| row.get(0),
    )?;
    if !raw
        .parse::<i64>()
        .is_ok_and(|v| (0..REVISION_LIMIT).contains(&v))
    {
        db.execute(
            "update app_metadata set value='0' where key='track_stats_revision'",
            [],
        )?;
    }
    Ok(())
}

fn reserve_headroom(db: &Connection) -> Result<()> {
    for sql in [
        "update stations set revision=1 where revision>=?",
        "update reader_playback set revision=0 where revision>=?",
        "update skip_counts set skip_count=0 where skip_count>=?",
    ] {
        db.execute(sql, [REVISION_LIMIT])?;
    }
    reset_exhausted_revision(db)?;
    let retained: f64 = db.query_row(
        "select coalesce(max(updated_at), 0) from stations",
        [],
        |row| row.get(0),
    )?;
    let stored = db
        .query_row(
            "select value from app_metadata where key='logical_clock_high'",
            [],
            |row| row.get::<_, String>(0),
        )
        .optional()?;
    let high = stored
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|v| (0.0..=MAX_TIMESTAMP).contains(v) && *v > retained)
        .unwrap_or(retained);
    db.execute(
        "insert into app_metadata(key, value) values ('logical_clock_high', ?)
         on conflict(key) do update set value=excluded.value",
        [format!("{high:.6}")],
    )?;
    Ok(())
}

#[test]
fn every_interrupted_upgrade_is_a_valid_source_with_one_original_backup() -> Result<()> {
    use crate::{config::Config, db, files};
    use clap::Parser;

    let dir = tempfile::tempdir()?;
    let mut config = Config::try_parse_from(["zak-radio"])?;
    config.root = dir.path().to_owned();
    config.reader = config.root.join("reader-library");
    config.db = config.root.join("station.sqlite3");
    std::fs::create_dir(&config.reader)?;
    let original = Connection::open(&config.db)?;
    original.execute_batch(
        "pragma journal_mode=wal;
         create table station(id integer primary key, current_track_id text, updated_at real);
         insert into station values (1, 'song', 300);
         create table skips(track_id text);
         insert into skips values ('song'), ('song');",
    )?;
    drop(original);
    let digest = files::hash(&config.db)?;

    // Stop after each committed version, even between table rebuilds.
    for next in 1..VERSION {
        let stopped = db::stopped(&config, true)?;
        assert_eq!(db::version(&stopped)?, next - 1);
        drop(stopped);
        let mut conn = Connection::open(&config.db)?;
        db::backup(&config, &conn)?;
        let tx = conn.transaction()?;
        apply(&tx, next)?;
        tx.pragma_update(None, "user_version", next)?;
        tx.commit()?;
    }
    let conn = db::open(&config)?;
    db::validate(&conn)?;
    db::finish_migration(&config)?;
    drop(conn);

    let current = db::stopped(&config, false)?;
    let skips: i64 = current.query_row(
        "select skip_count from skip_counts join stations using (track_id)
         where id='main' and track_id='song' and created_at=300",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(skips, 2);
    let backup = config
        .root
        .join(format!("station.sqlite3.schema-v0-{digest}.bak"));
    assert_eq!(files::hash(&backup)?, digest);
    assert_eq!(files::budget(&config.root)?.1, backup.metadata()?.len());
    Ok(())
}
