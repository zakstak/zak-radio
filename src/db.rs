//! SQLite startup and read-only recovery use the same retained-data checks.
//! Startup must see committed WAL frames. A stopped snapshot must stand alone.

mod backup;
mod checks;
mod migrate;
mod schema;

use std::{
    fs, io,
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OpenFlags};
use url::Url;

use crate::config::Config;

pub use backup::{backup, finish_migration};

pub const VERSION: i64 = 19;

const SCHEMA: &str = include_str!("schema.sql");
const MAX_DB_BYTES: u64 = 512 << 20;
const MAX_TRACKS: i64 = 5000;
const MAX_TEMP_STATIONS: i64 = 100;
const MAX_QUEUE: i64 = 100;
const MAX_UPLOAD_KEYS: i64 = 1000;
const MAX_ITEMS: i64 = 1000;
const MAX_SEGMENTS: i64 = 10_000;
const MAX_TIMESTAMP: f64 = 1e11;
// Leave room for the next mutation and a restart within the JS safe integer range.
const REVISION_LIMIT: i64 = 9_007_199_254_740_990 - 2;

pub fn open(config: &Config) -> Result<Connection> {
    let path = &config.db;
    if let Some(size) = regular_size(path)?
        && size > 0
    {
        let bytes = database_bytes(path, size)?;
        let source = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        quick_check(&source).context("pre-migration SQLite check")?;
        let version = version(&source)?;
        if version == VERSION {
            schema::canonical(&source).context("pre-migration canonical schema")?;
        } else {
            schema::legacy(&source, path, version, bytes)?;
        }
    } else {
        // Never attach leftover frames to a new or truncated database.
        reject_sidecars(path, false)?;
    }

    let mut db =
        Connection::open_with_flags(path, OpenFlags::default() | OpenFlags::SQLITE_OPEN_NOFOLLOW)?;
    db.busy_timeout(Duration::from_secs(5))?;
    db.pragma_update(None, "foreign_keys", true)?;
    let journal: String = db.query_row("pragma journal_mode=wal", [], |row| row.get(0))?;
    ensure!(
        journal.eq_ignore_ascii_case("wal"),
        "enable WAL journal mode: SQLite selected {journal:?}"
    );

    let version = version(&db)?;
    if version < VERSION {
        let populated: bool = db.query_row(
            "select exists(select 1 from sqlite_schema where type='table' and name not glob 'sqlite_*')",
            [], |row| row.get(0),
        )?;
        if populated {
            backup(config, &db)?;
        }
        migrate::run(&mut db, version, populated)?;
    }
    // Bound every retained field before Reader builds a path map or hashes legacy audio.
    admit(&db)?;
    Ok(db)
}

fn admit(db: &Connection) -> Result<()> {
    let version = version(db)?;
    ensure!(
        version == VERSION,
        "retained schema is {version}, want {VERSION}"
    );
    schema::canonical(db)?;
    quick_check(db)?;
    checks::admit(db).context("retained-data admission")
}

/// Call after Reader reconciliation, which populates missing legacy audio hashes.
pub fn validate(db: &Connection) -> Result<()> {
    admit(db)?;
    checks::relationships(db).context("retained Reader relationships")
}

pub fn stopped(config: &Config, migration_source: bool) -> Result<Connection> {
    let path = &config.db;
    reject_sidecars(path, false)?;
    let size = regular_size(path)?
        .filter(|size| *size > 0)
        .context("no regular retained database")?;
    let bytes = database_bytes(path, size)?;
    // SQLite canonicalizes file URIs internally. For a directory held by
    // descriptor, give it a private bounded copy from the pinned handle.
    let db = if crate::files::pinned(path) {
        use std::io::Read;
        let mut copy = tempfile::NamedTempFile::new()?;
        let source = crate::files::open(path)?;
        ensure!(
            io::copy(&mut source.take(size + 1), &mut copy)? == size,
            "snapshot changed while opening database"
        );
        immutable(copy.path())?
    } else {
        immutable(path)?
    };
    let version = version(&db)?;
    if migration_source && version < VERSION {
        quick_check(&db)?;
        schema::legacy(&db, path, version, bytes).context("migration-source database")?;
        crate::reader::validate_legacy(&db, &config.reader, version)
            .context("migration-source Reader storage")?;
    } else {
        validate(&db)?;
        let main: i64 = db.query_row(
            "select count(*) from stations where id='main' and kind='shared'",
            [],
            |row| row.get(0),
        )?;
        ensure!(main == 1, "retained database has {main} main station rows");
    }
    reject_sidecars(path, false)?;
    Ok(db)
}

fn version(db: &Connection) -> Result<i64> {
    let version: i64 = db.pragma_query_value(None, "user_version", |row| row.get(0))?;
    ensure!(
        version >= 0,
        "unsupported database schema version {version}"
    );
    ensure!(
        version <= VERSION,
        "database schema version {version} is newer than supported version {VERSION}"
    );
    Ok(version)
}

fn quick_check(db: &Connection) -> Result<()> {
    let result: String = db.query_row("pragma quick_check", [], |row| row.get(0))?;
    ensure!(result == "ok", "SQLite quick_check={result:?}");
    Ok(())
}

fn immutable(path: &Path) -> Result<Connection> {
    // Encode filenames containing '?', '#' or '%' separately from URI options.
    let mut url =
        Url::from_file_path(path).map_err(|_| anyhow::anyhow!("expected absolute SQLite path"))?;
    url.set_query(Some("mode=ro&immutable=1"));
    Ok(Connection::open_with_flags(
        url.as_str(),
        OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_URI
            | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?)
}

fn suffixed(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    name.into()
}

fn regular_size(path: &Path) -> Result<Option<u64>> {
    match fs::symlink_metadata(path) {
        Ok(info) => {
            ensure!(info.is_file(), "{} is not a regular file", path.display());
            Ok(Some(info.len()))
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err.into()),
    }
}

fn database_bytes(path: &Path, size: u64) -> Result<u64> {
    ensure!(
        size <= MAX_DB_BYTES,
        "retained database exceeds {MAX_DB_BYTES} bytes"
    );
    let mut total = size;
    for suffix in ["-wal", "-shm"] {
        let bytes = regular_size(&suffixed(path, suffix))?.unwrap_or(0);
        ensure!(bytes <= MAX_DB_BYTES, "oversized SQLite sidecar {suffix}");
        total += bytes;
    }
    ensure!(
        total <= 2 * MAX_DB_BYTES,
        "retained database and sidecars exceed preflight budget"
    );
    Ok(total)
}

fn reject_sidecars(path: &Path, backup: bool) -> Result<()> {
    for suffix in ["-wal", "-shm"] {
        let sidecar = suffixed(path, suffix);
        if let Some(bytes) = regular_size(&sidecar)? {
            ensure!(
                !backup,
                "pre-migration backup has an unbound SQLite sidecar"
            );
            ensure!(
                bytes == 0,
                "retained volume contains non-empty SQLite sidecar {}",
                sidecar.display()
            );
        }
    }
    Ok(())
}
