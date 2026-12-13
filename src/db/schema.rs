use std::{collections::BTreeMap, path::Path, sync::OnceLock};

use anyhow::{Context, Result, bail, ensure};
use rusqlite::Connection;

use super::{
    MAX_ITEMS, MAX_QUEUE, MAX_SEGMENTS, MAX_TEMP_STATIONS, MAX_TRACKS, MAX_UPLOAD_KEYS, SCHEMA,
    backup,
};

const OBJECTS: &str = "
    select type, name, tbl_name, coalesce(sql, '')
    from sqlite_schema where name not glob 'sqlite_*'";

struct Object {
    kind: String,
    table: String,
    sql: String,
    columns: Vec<String>,
}

fn columns(db: &Connection, table: &str) -> Result<Vec<String>> {
    let mut query = db.prepare("select name, hidden from pragma_table_xinfo(?) order by cid")?;
    let mut rows = query.query([table])?;
    let mut names = Vec::new();
    while let Some(row) = rows.next()? {
        let name: String = row.get(0)?;
        ensure!(
            row.get::<_, i64>(1)? == 0,
            "table {table:?} contains generated or hidden column {name:?}"
        );
        names.push(name);
    }
    ensure!(!names.is_empty(), "table {table:?} has no admitted columns");
    Ok(names)
}

// Ask SQLite to parse the same DDL used on first boot. This also captures the
// column order and implicit quoting SQLite applies during ALTER TABLE.
fn expected() -> Result<&'static BTreeMap<String, Object>> {
    static CACHE: OnceLock<BTreeMap<String, Object>> = OnceLock::new();
    if let Some(schema) = CACHE.get() {
        return Ok(schema);
    }
    let db = Connection::open_in_memory()?;
    db.execute_batch(SCHEMA)?;
    let mut schema = BTreeMap::new();
    let mut query = db.prepare(OBJECTS)?;
    let mut rows = query.query([])?;
    while let Some(row) = rows.next()? {
        let kind: String = row.get(0)?;
        let name: String = row.get(1)?;
        let columns = if kind == "table" {
            columns(&db, &name)?
        } else {
            Vec::new()
        };
        schema.insert(
            name,
            Object {
                kind,
                table: row.get(2)?,
                sql: row.get(3)?,
                columns,
            },
        );
    }
    Ok(CACHE.get_or_init(|| schema))
}

pub(super) fn definition(name: &str) -> Result<&'static str> {
    Ok(&expected()?.get(name).context("unknown schema object")?.sql)
}

fn normalized(sql: &str) -> String {
    // SQLite can quote renamed identifiers and vary keyword case. Preserve
    // string literals exactly, including the comparisons in capacity triggers.
    let mut result = String::with_capacity(sql.len());
    let mut literal = false;
    let mut space = false;
    for ch in sql.trim().trim_end_matches(';').chars() {
        if !literal && ch.is_ascii_whitespace() {
            space = true;
            continue;
        }
        if !literal && ch == '"' {
            continue;
        }
        if space {
            result.push(' ');
            space = false;
        }
        result.push(if literal { ch } else { ch.to_ascii_lowercase() });
        if ch == '\'' {
            literal = !literal;
        }
    }
    result
}

pub(super) fn canonical(db: &Connection) -> Result<()> {
    let schema = expected()?;
    let mut query = db.prepare(OBJECTS)?;
    let mut rows = query.query([])?;
    let mut seen = 0;
    while let Some(row) = rows.next()? {
        let kind: String = row.get(0)?;
        let name: String = row.get(1)?;
        let table: String = row.get(2)?;
        let sql: String = row.get(3)?;
        let Some(object) = schema.get(&name).filter(|o| o.kind == kind) else {
            bail!("retained schema contains unexpected {kind} {name:?}");
        };
        ensure!(
            object.table == table
                && (object.sql == sql || normalized(&object.sql) == normalized(&sql)),
            "retained {kind} {name:?} definition is not canonical"
        );
        if kind == "table" {
            ensure!(
                object.columns == columns(db, &name)?,
                "retained table {name:?} columns are not canonical"
            );
        }
        seen += 1;
    }
    ensure!(
        seen == schema.len(),
        "retained schema is missing canonical objects"
    );
    Ok(())
}

pub(super) fn capacity_trigger(version: i64) -> Result<&'static str> {
    match version {
        4..=9 => Ok(include_str!("migrations/04_capacity.sql")),
        10 => Ok(include_str!("migrations/10_capacity.sql")),
        11.. => definition("temporary_station_capacity"),
        _ => bail!("unexpected capacity trigger for schema {version}"),
    }
}

pub(super) fn legacy(db: &Connection, path: &Path, version: i64, bytes: u64) -> Result<()> {
    let mut query = db.prepare(OBJECTS)?;
    let mut rows = query.query([])?;
    let mut tables = Vec::new();
    while let Some(row) = rows.next()? {
        let kind: String = row.get(0)?;
        let name: String = row.get(1)?;
        let table: String = row.get(2)?;
        let sql: String = row.get(3)?;
        match (kind.as_str(), name.as_str(), table.as_str()) {
            ("table", _, _) => {
                let limit = row_limit(&name)?;
                tables.push((name, limit));
            }
            ("index", "stations_expiry", "stations")
                if version >= 2
                    && normalized(&sql) == normalized(definition("stations_expiry")?) => {}
            ("trigger", "temporary_station_capacity", "stations")
                if version >= 4 && normalized(&sql) == normalized(capacity_trigger(version)?) => {}
            _ => bail!("pre-migration database contains unexpected {kind} {name:?}"),
        }
    }
    if !tables.is_empty() {
        for (table, limit) in tables {
            check_legacy_table(db, &table, limit)?;
        }
        backup::preflight(path, version, bytes)?;
    }
    Ok(())
}

fn row_limit(table: &str) -> Result<i64> {
    Ok(match table {
        "song_upload_keys" => MAX_UPLOAD_KEYS,
        "app_metadata" | "reader_items" | "reader_playback" => MAX_ITEMS,
        "reader_segments" => MAX_SEGMENTS,
        "likes" | "skip_counts" | "radio_rotation" => MAX_TRACKS,
        "station_definitions" | "stations" | "station" | "station_settings" => {
            MAX_TEMP_STATIONS + 1
        }
        "station_rotation" => MAX_TRACKS * (MAX_TEMP_STATIONS + 1),
        "station_tracks" => MAX_TRACKS * MAX_TEMP_STATIONS,
        "station_creation_keys" | "temporary_stations" => MAX_TEMP_STATIONS,
        "station_queue" => MAX_QUEUE * (MAX_TEMP_STATIONS + 1),
        "skips" => MAX_TRACKS * 100,
        _ => bail!("pre-migration database contains unexpected table {table:?}"),
    })
}

fn check_legacy_table(db: &Connection, table: &str, limit: i64) -> Result<()> {
    // Only allowlisted table names reach this point. Column names are arbitrary.
    let columns = columns(db, table)?;
    let rows: i64 = db.query_row(&format!("select count(*) from {table}"), [], |row| {
        row.get(0)
    })?;
    ensure!(
        rows <= limit,
        "pre-migration table {table:?} has {rows} rows, limit {limit}"
    );
    for name in columns {
        let field = name.replace('"', "\"\"");
        let query = format!(
            r#"select exists(select 1 from {table}
                 where length(cast("{field}" as blob)) > ? or instr(cast("{field}" as text), char(0)) > 0)"#
        );
        let invalid: bool = db.query_row(&query, [1 << 20], |row| row.get(0))?;
        ensure!(
            !invalid,
            "pre-migration table {table:?} column {name:?} exceeds field budget or contains NUL data"
        );
    }
    Ok(())
}
