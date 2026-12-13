//! Early installations used different station column names and sometimes
//! stored the main station's settings in a separate singleton table.
use anyhow::{Result, ensure};
use rusqlite::{Connection, OptionalExtension, Row, params, types::ValueRef};

use super::has_table;

struct LegacyRow<'a>(&'a Row<'a>);

impl LegacyRow<'_> {
    fn value(&self, column: &str) -> Option<ValueRef<'_>> {
        self.0
            .get_ref(column)
            .ok()
            .filter(|v| !matches!(v, ValueRef::Null))
    }

    fn text(&self, columns: &[&str]) -> Result<String> {
        Ok(match columns.iter().find_map(|name| self.value(name)) {
            Some(ValueRef::Text(s) | ValueRef::Blob(s)) => std::str::from_utf8(s)?.into(),
            Some(ValueRef::Integer(n)) => n.to_string(),
            Some(ValueRef::Real(n)) => n.to_string(),
            _ => String::new(),
        })
    }

    fn number(&self, column: &str) -> f64 {
        match self.value(column) {
            Some(ValueRef::Integer(n)) => n as f64,
            Some(ValueRef::Real(n)) => n,
            Some(ValueRef::Text(s) | ValueRef::Blob(s)) => std::str::from_utf8(s)
                .ok()
                .and_then(|s| s.parse().ok())
                .unwrap_or_default(),
            _ => 0.0,
        }
    }

    fn flag(&self, name: &str) -> bool {
        self.number(name) as i64 != 0
    }

    fn settings(&self) -> (bool, bool) {
        (self.flag("repeat_one"), self.flag("shuffle"))
    }
}

pub(super) fn consolidate(db: &Connection) -> Result<()> {
    db.execute_batch(include_str!("../migrations/02_stations.sql"))?;
    let settings = if has_table(db, "station_settings")? {
        db.query_row("select * from station_settings limit 1", [], |row| {
            Ok(LegacyRow(row).settings())
        })
        .optional()?
    } else {
        None
    };
    // Later sources override rows from the experimental unified table.
    for table in ["stations", "station", "temporary_stations"] {
        if !has_table(db, table)? {
            continue;
        }
        let mut query = db.prepare(&format!("select * from {table}"))?;
        let mut rows = query.query([])?;
        while let Some(row) = rows.next()? {
            let row = LegacyRow(row);
            let mut id = row.text(&["id", "station_id"])?;
            let mut kind = row.text(&["kind"])?;
            let (repeat, shuffle) = if table == "station" {
                if !matches!(id.as_str(), "" | "1" | "main") {
                    continue;
                }
                id = "main".into();
                kind = "shared".into();
                settings.unwrap_or_else(|| row.settings())
            } else {
                ensure!(!id.is_empty(), "legacy station row has no id");
                if table == "temporary_stations" || (kind.is_empty() && id != "main") {
                    kind = "temporary".into();
                }
                if kind.is_empty() || id == "1" {
                    id = "main".into();
                    kind = "shared".into();
                }
                row.settings()
            };

            let track = row.text(&["track_id", "current_track_id"])?;
            ensure!(!track.is_empty(), "legacy station {id:?} has no track_id");
            let (owner, expires) = if kind == "shared" {
                (String::new(), None)
            } else {
                let owner = row.text(&["owner_hash"])?;
                ensure!(
                    !owner.is_empty() && row.value("expires_at").is_some(),
                    "temporary station {id:?} lacks owner_hash or expires_at"
                );
                (owner, Some(row.number("expires_at")))
            };
            let updated = row.number("updated_at");
            let changed = row.number("track_changed_at");
            let changed = if changed == 0.0 { updated } else { changed };
            let created = row.number("created_at");
            let created = if created == 0.0 { changed } else { created };
            let revision = (row.number("revision") as i64).max(1);
            db.execute(
                "insert or replace into stations_migrating
                    (id, kind, owner_hash, track_id, position, playing, repeat_one, shuffle,
                     created_at, updated_at, track_changed_at, expires_at, revision)
                 values (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                params![
                    id,
                    kind,
                    owner,
                    track,
                    row.number("position"),
                    row.flag("playing"),
                    repeat,
                    shuffle,
                    created,
                    updated,
                    changed,
                    expires,
                    revision
                ],
            )?;
        }
    }
    db.execute_batch(
        "drop table if exists stations;
         drop table if exists station;
         drop table if exists station_settings;
         drop table if exists temporary_stations;
         alter table stations_migrating rename to stations;",
    )?;
    Ok(())
}
