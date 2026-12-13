//! Run admission predicates inside SQLite. Only read strings into Rust after
//! enforcing byte and row limits, even when the schema itself is canonical.
use anyhow::{Context, Result, bail, ensure};
use rusqlite::{Connection, Params, named_params};

use super::{
    MAX_ITEMS, MAX_QUEUE, MAX_SEGMENTS, MAX_TEMP_STATIONS, MAX_TIMESTAMP, MAX_TRACKS,
    MAX_UPLOAD_KEYS, REVISION_LIMIT,
};

const MAX_ITEM_SEGMENTS: i64 = 2000;
const MAX_AUDIO_BYTES: i64 = 256 << 20;
const MAX_ROUTE_ID: i64 = 128;
const MAX_FIELD_BYTES: i64 = 8 << 10;
const MAX_TEXT_BYTES: i64 = 64 << 10;
const MAX_TOTAL_TEXT: i64 = 64 << 20;

fn reject_if(db: &Connection, query: &str, params: impl Params, reason: &str) -> Result<()> {
    let invalid: bool = db
        .prepare_cached(query)?
        .query_row(params, |row| row.get(0))?;
    ensure!(!invalid, "{reason}");
    Ok(())
}

pub(super) fn admit(db: &Connection) -> Result<()> {
    let mut foreign_keys = db.prepare("pragma foreign_key_check")?;
    if let Some(row) = foreign_keys.query([])?.next()? {
        let table: String = row.get(0)?;
        let id: Option<i64> = row.get(1)?;
        let parent: String = row.get(2)?;
        bail!("foreign key failure in {table} row {id:?} referencing {parent}");
    }
    upload_keys(db)?;
    reader(db)?;
    reject_if(
        db,
        include_str!("checks/playback.sql"),
        named_params! {
            ":route_id": MAX_ROUTE_ID,
            ":item_segments": MAX_ITEM_SEGMENTS,
            ":timestamp": MAX_TIMESTAMP,
            ":revision_limit": REVISION_LIMIT,
            ":temporary": MAX_TEMP_STATIONS,
            ":queue": MAX_QUEUE,
        },
        "retained playback or station rows exceed type, field, or cardinality budgets",
    )?;
    reject_if(
        db,
        include_str!("checks/auxiliary.sql"),
        named_params! {
            ":route_id": MAX_ROUTE_ID,
            ":revision_limit": REVISION_LIMIT,
            ":timestamp": MAX_TIMESTAMP,
            ":tracks": MAX_TRACKS,
            ":field_bytes": MAX_FIELD_BYTES,
        },
        "retained auxiliary tables exceed type, field, or cardinality budgets",
    )?;
    reject_if(
        db,
        include_str!("checks/programming.sql"),
        named_params! {
            ":timestamp": MAX_TIMESTAMP,
            ":temporary": MAX_TEMP_STATIONS,
            ":tracks": MAX_TRACKS,
            ":route_id": MAX_ROUTE_ID,
        },
        "retained station programming exceeds type, value, or cardinality budgets",
    )?;
    let metadata = |key: &str| {
        db.query_row("select value from app_metadata where key=?", [key], |row| {
            row.get::<_, String>(0)
        })
        .with_context(|| format!("missing retained {key}"))
    };
    let revision: i64 = metadata("track_stats_revision")?
        .parse()
        .context("invalid track-stat revision")?;
    ensure!(
        (0..REVISION_LIMIT).contains(&revision),
        "track-stat revision has no safe increment headroom"
    );
    let high: f64 = metadata("logical_clock_high")?
        .parse()
        .context("invalid logical clock high-water mark")?;
    ensure!(
        (0.0..=MAX_TIMESTAMP).contains(&high),
        "invalid logical clock high-water mark"
    );
    Ok(())
}

fn upload_keys(db: &Connection) -> Result<()> {
    reject_if(
        db,
        include_str!("checks/upload_keys.sql"),
        named_params! {
            ":timestamp": MAX_TIMESTAMP,
            ":lifetime": 90 * 86_400,
            ":keys": MAX_UPLOAD_KEYS,
            ":per_owner": 5,
        },
        "retained song upload keys exceed type, value, or cardinality budgets",
    )?;
    let mut names = db.prepare("select name from song_upload_keys")?;
    for name in names.query_map([], |row| row.get::<_, String>(0))? {
        let name = name?;
        ensure!(
            name.trim() == name && !name.contains(char::is_control),
            "retained song upload key name is invalid"
        );
    }
    Ok(())
}

fn reader(db: &Connection) -> Result<()> {
    let (items, segments, text_bytes): (i64, i64, i64) = db.query_row(
        "select (select count(*) from reader_items), (select count(*) from reader_segments),
                (select coalesce(sum(length(cast(text as blob))), 0) from reader_segments)",
        [],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )?;
    ensure!(
        items <= MAX_ITEMS && segments <= MAX_SEGMENTS && text_bytes <= MAX_TOTAL_TEXT,
        "reader retained-data budget exceeded: items={items} segments={segments} text={text_bytes}"
    );
    reject_if(
        db,
        include_str!("checks/reader_items.sql"),
        named_params! {
            ":timestamp": MAX_TIMESTAMP,
            ":item_segments": MAX_ITEM_SEGMENTS,
            ":route_id": MAX_ROUTE_ID,
            ":field_bytes": MAX_FIELD_BYTES,
            ":text_bytes": MAX_TEXT_BYTES,
            ":audio_bytes": MAX_AUDIO_BYTES,
        },
        "Reader items exceed type or field budgets",
    )?;
    reject_if(
        db,
        include_str!("checks/reader_segments.sql"),
        named_params! {
            ":item_segments": MAX_ITEM_SEGMENTS,
            ":route_id": MAX_ROUTE_ID,
            ":field_bytes": MAX_FIELD_BYTES,
            ":text_bytes": MAX_TEXT_BYTES,
            ":audio_bytes": MAX_AUDIO_BYTES,
        },
        "Reader segments exceed type or field budgets",
    )?;
    for (field, query) in [
        (
            "quality_warnings",
            "select id, quality_warnings from reader_items",
        ),
        (
            "heading_path",
            "select cast(id as text), heading_path from reader_segments",
        ),
    ] {
        let mut statement = db.prepare(query)?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let id = row.get_ref(0)?.as_str()?;
            let raw = row.get_ref(1)?.as_str()?;
            let values: Vec<String> = serde_json::from_str(raw.trim())
                .with_context(|| format!("reader {field} {id:?} is not a bounded string array"))?;
            ensure!(
                values.len() <= MAX_ITEM_SEGMENTS as usize
                    && values
                        .iter()
                        .all(|s| s.len() <= MAX_FIELD_BYTES as usize && !s.contains('\0')),
                "reader {field} {id:?} contains invalid or too many values"
            );
        }
    }
    Ok(())
}

pub(super) fn relationships(db: &Connection) -> Result<()> {
    // The unique (item_id, segment_index) key and admitted index range bound
    // the per-item count. Ready audio must now have a durable digest.
    reject_if(
        db,
        "select exists(select 1 from reader_segments where status='ready' and
            (audio_bytes<=0 or duration<=0 or length(cast(audio_sha256 as blob))<>64
             or audio_sha256 glob '*[^0-9a-f]*'))",
        [],
        "ready Reader segments violate audio invariants",
    )?;
    reject_if(
        db,
        include_str!("checks/ready_items.sql"),
        [],
        "ready Reader items violate aggregate invariants",
    )
}
