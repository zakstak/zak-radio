use crate::{App, Catalog, Config, RELEASE, db, files, reader};
use anyhow::{Result, ensure};
use axum::Extension;
use laravel::http::{IntoResponse, Json, Response};
use rusqlite::{Connection, OpenFlags};
use serde::Serialize;
use std::{path::PathBuf, time::Duration};
use tokio::time;
use tokio_util::sync::CancellationToken;

#[derive(Clone, Copy, Default, Serialize)]
pub struct Checks {
    catalog: bool,
    database: bool,
    database_runtime: bool,
    journal: bool,
    media: bool,
    reader_integrity: bool,
    #[serde(rename = "static")]
    assets: bool,
    writable: bool,
}

// Check sizes every five minutes and spread the costly content reads over
// an hour. Startup, stopped snapshots and recovery from a fault check all bytes.
const BATCHES: usize = 12;
#[derive(Clone, Copy)]
pub enum Audit {
    Full,
    Batch(usize),
}

impl Audit {
    pub fn due(self, index: usize) -> bool {
        match self {
            Self::Full => true,
            Self::Batch(batch) => index % BATCHES == batch,
        }
    }
}

fn verify_reader(
    artifacts: Vec<(PathBuf, u64, String)>,
    stop: &CancellationToken,
    audit: Audit,
) -> Result<()> {
    for (index, (path, len, hash)) in artifacts.into_iter().enumerate() {
        ensure!(!stop.is_cancelled(), "Reader audit cancelled");
        ensure!(
            files::matches(&path, len, audit.due(index).then_some(hash.as_str()))?,
            "invalid Reader audio {}",
            path.display()
        );
    }
    Ok(())
}

pub fn validate_stopped(config: &Config, migration_source: bool) -> Result<()> {
    files::budget(&config.root)?;
    let stop = CancellationToken::new();
    let catalog = Catalog::load(config)?;
    catalog.verify()?;
    crate::recordings::Collection::load(config, &catalog)?.audit(config, Audit::Full, &stop)?;
    catalog.audit_media(&stop, Audit::Full)?;
    let conn = db::stopped(config, migration_source)?;
    let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if version == db::VERSION {
        verify_reader(reader::validate(&conn, config)?, &stop, Audit::Full)?;
    }
    println!("validated retained volume {}", config.root.display());
    Ok(())
}

async fn audit(app: &App, mode: Audit) -> Result<Checks> {
    let writable = app
        .db(|conn| {
            let probe = conn.transaction()?;
            let ok =
                probe.execute("update stations set revision=revision where id='main'", [])? == 1;
            probe.rollback()?;
            Ok(ok)
        })
        .await
        .map_err(|_| anyhow::anyhow!("database write probe failed"))?;

    let state = app.clone();
    tokio::task::spawn_blocking(move || -> Result<Checks> {
        // Audit one consistent WAL snapshot without queuing all reads behind
        // a full integrity scan. Release it before hashing the media.
        let mut db = Connection::open_with_flags(
            &state.config.db,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        let snapshot = db.transaction()?;
        let journal: String =
            snapshot.pragma_query_value(None, "journal_mode", |row| row.get(0))?;
        db::validate(&snapshot)?;
        let artifacts = reader::validate(&snapshot, &state.config)?;
        snapshot.commit()?;
        let mut checks = Checks {
            database: true,
            database_runtime: true,
            journal: journal == "wal",
            writable,
            ..Default::default()
        };
        let catalog = state.catalog.load_full();
        checks.assets = [
            "index.html",
            "styles.css",
            "boot.js",
            "downloads.js",
            "wasm/radio.js",
            "wasm/radio_bg.wasm",
            "wasm/radio.js.br",
            "wasm/radio_bg.wasm.br",
            "wasm/radio.js.gz",
            "wasm/radio_bg.wasm.gz",
        ]
        .iter()
        .all(|name| files::open(&state.config.assets.join(name)).is_ok());
        checks.catalog = catalog.verify().is_ok();
        checks.media = checks.catalog
            && state
                .recordings
                .load()
                .audit(&state.config, mode, &state.stop)
                .inspect_err(|_| eprintln!("private recording audit failed"))
                .is_ok()
            && catalog
                .audit_media(&state.stop, mode)
                .inspect_err(|err| eprintln!("media audit: {err:#}"))
                .is_ok();
        checks.reader_integrity = verify_reader(artifacts, &state.stop, mode)
            .inspect_err(|err| eprintln!("Reader audit: {err:#}"))
            .is_ok();
        Ok(checks)
    })
    .await?
}

pub async fn refresh(app: &App, mode: Audit) {
    let result = audit(app, mode)
        .await
        .inspect_err(|err| eprintln!("health audit: {err:#}"))
        .unwrap_or_default();
    *app.checks.write() = result;
}

pub async fn monitor(app: App) {
    if app.config.defer_startup_audit {
        refresh(&app, Audit::Full).await;
    }
    for batch in (0..BATCHES).cycle() {
        tokio::select! {
            _ = app.stop.cancelled() => break,
            _ = time::sleep(Duration::from_secs(300)) => {}
        }
        let last = *app.checks.read();
        let mode = if last.media && last.reader_integrity {
            Audit::Batch(batch)
        } else {
            Audit::Full
        };
        refresh(&app, mode).await;
    }
}

pub async fn health(Extension(app): Extension<App>) -> Response {
    let mut checks = *app.checks.read();
    checks.database_runtime = matches!(
        time::timeout(
            Duration::from_millis(25),
            app.db(|db| Ok(db.query_row("SELECT 1", [], |_| Ok(()))?))
        )
        .await,
        Ok(Ok(()))
    );
    let ok = checks.catalog
        && checks.media
        && checks.reader_integrity
        && checks.database
        && checks.database_runtime
        && checks.journal
        && checks.assets
        && checks.writable;
    Json(serde_json::json!({
        "ok": ok,
        "runtime": "rust",
        "release": RELEASE,
        "checks": checks,
        "tracks": app.catalog.load().tracks.len(),
    }))
    .with_status(if ok { 200 } else { 503 })
}
