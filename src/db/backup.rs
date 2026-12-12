//! Recovery scripts and old releases expect an exact checkpointed database,
//! a digest in the backup filename and a durable receipt across all upgrades.
use std::{
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use nix::sys::statvfs::statvfs;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use tempfile::Builder;

use super::{
    VERSION, database_bytes, immutable, quick_check, regular_size, reject_sidecars, suffixed,
    version,
};
use crate::{config::Config, files};

const MAX_BACKUP: u64 = 1 << 30;
const MAX_VOLUME: u64 = 10 << 30;
const MAX_ENTRIES: usize = 100_000;
const MAX_RECEIPT: u64 = 4096;

#[derive(Deserialize, Serialize)]
struct Receipt {
    source_sha256: String,
    backup: PathBuf,
    backup_sha256: String,
    target_version: i64,
    source_version: i64,
}

fn receipt_path(path: &Path) -> PathBuf {
    suffixed(path, &format!(".migration-v{VERSION}.backup-receipt"))
}

fn backup_path(path: &Path, version: i64, digest: &str) -> PathBuf {
    suffixed(path, &format!(".schema-v{version}-{digest}.bak"))
}

fn directory(path: &Path) -> Result<&Path> {
    path.parent().context("missing database directory")
}

fn valid_digest(digest: &str) -> bool {
    digest.len() == 64
        && digest
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

fn verify_copy(path: &Path, digest: &str) -> Result<()> {
    let bytes = regular_size(path)?.context("missing pre-migration backup")?;
    ensure!(
        (1..=MAX_BACKUP).contains(&bytes),
        "pre-migration backup is unsafe or oversized"
    );
    reject_sidecars(path, true)?;
    quick_check(&immutable(path)?).context("validate pre-migration backup")?;
    ensure!(
        files::hash(path)? == digest,
        "migration backup is not an exact copy of the live source"
    );
    Ok(())
}

fn protected(path: &Path, current: i64, live_digest: Option<&str>) -> Result<Option<PathBuf>> {
    let receipt = receipt_path(path);
    let Some(size) = regular_size(&receipt)? else {
        return Ok(None);
    };
    ensure!(size <= MAX_RECEIPT, "migration backup receipt is unsafe");
    let record: Receipt = serde_json::from_slice(&files::read(&receipt, MAX_RECEIPT)?)
        .context("migration backup receipt is invalid")?;
    ensure!(
        record.target_version == VERSION
            && (0..=current).contains(&record.source_version)
            && valid_digest(&record.source_sha256)
            && record.source_sha256 == record.backup_sha256
            && record.backup == backup_path(path, record.source_version, &record.source_sha256),
        "migration backup receipt is invalid"
    );
    // An earlier version's receipt still protects a partially completed upgrade.
    if record.source_version == current
        && let Some(digest) = live_digest
    {
        ensure!(
            record.source_sha256 == digest,
            "migration backup receipt does not match the live source database"
        );
    }
    verify_copy(&record.backup, &record.source_sha256)?;
    Ok(Some(record.backup))
}

pub(super) fn preflight(path: &Path, version: i64, bytes: u64) -> Result<()> {
    headroom(path, bytes, protected(path, version, None)?.is_none())
}

fn headroom(path: &Path, bytes: u64, include_backup: bool) -> Result<()> {
    let stat = statvfs(directory(path)?).context("inspect migration filesystem headroom")?;
    let available = stat.blocks_available().saturating_mul(stat.fragment_size());
    let required = bytes
        .checked_mul(if include_backup { 2 } else { 1 })
        .and_then(|size| size.checked_add(64 << 20))
        .context("migration size is outside the supported range")?;
    ensure!(
        available >= required,
        "migration requires {required} available bytes, filesystem has {available}"
    );
    Ok(())
}

pub fn backup(config: &Config, db: &Connection) -> Result<()> {
    let path = &config.db;
    let dir = directory(path)?;
    let current = version(db)?;
    let busy: i64 = db.query_row("pragma wal_checkpoint(truncate)", [], |row| row.get(0))?;
    ensure!(busy == 0, "checkpoint before migration backup is busy");
    let digest = files::hash(path).context("fingerprint pre-migration database")?;
    if protected(path, current, Some(&digest))?.is_some() {
        return Ok(());
    }

    let backup = backup_path(path, current, &digest);
    if regular_size(&backup)?.is_some() {
        verify_copy(&backup, &digest)?;
    } else {
        reject_sidecars(&backup, true)?;
        publish_copy(config, &backup, &digest)?;
    }
    files::open(&backup)?.sync_all()?;
    File::open(dir)?.sync_all()?;

    let receipt = Receipt {
        source_sha256: digest.clone(),
        backup,
        backup_sha256: digest,
        target_version: VERSION,
        source_version: current,
    };
    let mut temp = Builder::new()
        .prefix(".zak-radio-migration-receipt-")
        .tempfile_in(dir)?;
    serde_json::to_writer(&mut temp, &receipt)?;
    temp.write_all(b"\n")?;
    ensure!(
        temp.as_file().metadata()?.len() <= MAX_RECEIPT,
        "migration backup receipt too long"
    );
    temp.as_file().sync_all()?;
    temp.persist(receipt_path(path))
        .context("publish migration backup receipt")?;
    File::open(dir)?.sync_all()?;
    Ok(())
}

fn publish_copy(config: &Config, backup: &Path, digest: &str) -> Result<()> {
    let path = &config.db;
    let mut source = files::open(path)?;
    let size = source.metadata()?.len();
    let projected = database_bytes(path, size)?;
    headroom(path, projected, true)?;
    let (product, backups, _) = files::budget(&config.root)?;
    let reserved = backups + projected + MAX_RECEIPT;
    ensure!(
        reserved <= MAX_BACKUP && product + reserved <= MAX_VOLUME,
        "migration backup would exceed the retained-volume durable reserve"
    );

    let mut temp = Builder::new()
        .prefix(".zak-radio-migration-backup-")
        .tempfile_in(directory(path)?)?;
    let copied = io::copy(&mut source, &mut temp).context("copy pre-migration database")?;
    ensure!(copied == size, "pre-migration source changed during copy");
    temp.as_file().sync_all()?;
    let temp = temp.into_temp_path();
    verify_copy(&temp, digest)?;
    ensure!(
        files::hash(path)? == digest,
        "pre-migration source changed during copy"
    );
    if let Err(err) = temp.persist_noclobber(backup) {
        if err.error.kind() != io::ErrorKind::AlreadyExists {
            return Err(err).context("publish pre-migration backup");
        }
        verify_copy(backup, digest).context("conflicting pre-migration backup")?;
    }
    Ok(())
}

fn backup_suffix(suffix: &str) -> bool {
    let Some((version, digest)) = suffix.strip_suffix(".bak").and_then(|s| s.split_once('-'))
    else {
        return false;
    };
    !version.is_empty() && version.bytes().all(|b| b.is_ascii_digit()) && valid_digest(digest)
}

/// Retain the original backup until both schema and Reader upgrades have succeeded.
/// Leave the receipt in place on cleanup failure so the next startup can retry.
pub fn finish_migration(config: &Config) -> Result<()> {
    let path = &config.db;
    let Some(keep) = protected(path, VERSION, None)? else {
        return Ok(());
    };
    let dir = directory(path)?;
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .context("invalid database filename")?;
    let prefix = format!("{name}.schema-v");
    let mut obsolete = Vec::new();
    for (i, entry) in fs::read_dir(dir)?.enumerate() {
        ensure!(
            i < MAX_ENTRIES,
            "retained volume exceeds entry limit while retiring migration backups"
        );
        let entry = entry?;
        if entry
            .file_name()
            .to_str()
            .and_then(|s| s.strip_prefix(&prefix))
            .is_some_and(backup_suffix)
            && entry.path() != keep
        {
            ensure!(
                entry.file_type()?.is_file(),
                "obsolete migration backup is unsafe: {}",
                entry.path().display()
            );
            obsolete.push(entry.path());
        }
    }
    for candidate in obsolete {
        fs::remove_file(candidate).context("retire obsolete migration backup")?;
    }
    let parent = File::open(dir)?;
    parent.sync_all()?;
    fs::remove_file(receipt_path(path))?;
    parent.sync_all()?;
    Ok(())
}
