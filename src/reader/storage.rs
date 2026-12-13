//! Resolve persisted paths without opening anything on an old mount. Inspect
//! every item and segment before backing up or changing the live database.
use std::{
    collections::{HashMap, HashSet},
    io::ErrorKind,
    path::{Component, Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};

use super::{MAX_SOURCE_BYTES, has_extension, relative};
use crate::{catalog::valid_id, config::Config, db, files};

const MAX_AUDIO_BYTES: u64 = 256 << 20;
type Audio = (PathBuf, u64, String);

struct Storage {
    old: PathBuf,
    current: PathBuf,
}

fn legacy_root<'a>(id: &str, path: &'a Path) -> Option<&'a Path> {
    path.ancestors()
        .find(|dir| dir.file_name().is_some_and(|name| name == "reader-library"))
        .or_else(|| {
            path.parent()
                .filter(|_| path.file_name().is_some_and(|name| name == id))
        })
}

impl Storage {
    fn resolve(id: &str, old: PathBuf, stored: &Path, root: &Path) -> Result<Self> {
        ensure!(valid_id(id), "reader item {id:?} has an unroutable id");
        ensure!(
            old.is_absolute() && !old.components().any(|c| c == Component::ParentDir),
            "reader item {id:?} has invalid storage"
        );
        let tail = relative(&old, root)
            .or_else(|| relative(&old, stored))
            .or_else(|| relative(&old, legacy_root(id, &old)?))
            .with_context(|| format!("reader item {id:?} has an ambiguous legacy storage root"))?;
        let current = root.join(tail);
        Ok(Self { old, current })
    }

    fn relocate(&self, path: &Path, legacy_id: Option<&str>) -> Result<PathBuf> {
        if path.as_os_str().is_empty() {
            return Ok(PathBuf::new());
        }
        ensure!(
            !path.components().any(|c| c == Component::ParentDir),
            "path {} traverses a parent directory",
            path.display()
        );
        let tail = relative(path, &self.old)
            .or_else(|| {
                // Some imports kept individual artifacts under an older mount
                // even after storage_dir moved. Only startup repairs those rows.
                let id = legacy_id?;
                relative(path, &legacy_root(id, path)?.join(id))
            })
            .with_context(|| format!("path {} escapes storage_dir", path.display()))?;
        Ok(self.current.join(tail))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Startup,
    LiveAudit,
    Snapshot,
    BeforeDigests,
}

struct ItemUpdate {
    id: String,
    storage: PathBuf,
    artifacts: [PathBuf; 3],
}

struct SegmentUpdate {
    id: i64,
    path: PathBuf,
    digest: String,
}

#[derive(Default)]
struct Inspection {
    root_changed: bool,
    has_items: bool,
    items: Vec<ItemUpdate>,
    segments: Vec<SegmentUpdate>,
    audio: Vec<Audio>,
}

fn artifact_size(path: &Path, required: bool) -> Result<u64> {
    match files::open(path) {
        Ok(file) => Ok(file.metadata()?.len()),
        // An import may still be writing its manifest, text, or pending
        // audio. Only the final component may be missing at startup.
        Err(e)
            if !required
                && e.kind() == ErrorKind::NotFound
                && path
                    .parent()
                    .is_some_and(|dir| files::directory(dir).is_ok()) =>
        {
            Ok(0)
        }
        Err(e) => Err(e.into()),
    }
}

fn inspect(db: &Connection, root: &Path, mode: Mode) -> Result<Inspection> {
    ensure!(root.is_absolute(), "Reader library must be absolute");
    let stored = if mode == Mode::BeforeDigests {
        PathBuf::new()
    } else {
        db.query_row(
            "select value from app_metadata where key='reader_root'",
            [],
            |row| row.get::<_, String>(0).map(PathBuf::from),
        )
        .optional()?
        .unwrap_or_default()
    };
    let mut inspection = Inspection {
        root_changed: stored != root,
        ..Inspection::default()
    };
    let locations = inspect_items(db, root, &stored, mode, &mut inspection.items)?;
    inspection.has_items = !locations.is_empty();
    inspect_segments(db, &locations, mode, &mut inspection)?;
    Ok(inspection)
}

fn inspect_items(
    db: &Connection,
    root: &Path,
    stored: &Path,
    mode: Mode,
    updates: &mut Vec<ItemUpdate>,
) -> Result<HashMap<String, Storage>> {
    let mut locations = HashMap::new();
    let mut destinations = HashSet::new();
    let mut items = db.prepare(
        "select id, storage_dir, source_path, normalized_text_path, manifest_path
         from reader_items order by id",
    )?;
    let mut rows = items.query([])?;
    while let Some(row) = rows.next()? {
        let id: String = row.get(0)?;
        let old = PathBuf::from(row.get::<_, String>(1)?);
        let storage = Storage::resolve(&id, old, stored, root)?;
        ensure!(
            mode != Mode::LiveAudit || storage.old == storage.current,
            "reader item {id:?} is outside the live Reader library"
        );
        ensure!(
            destinations.insert(storage.current.clone()),
            "reader item {id:?} maps to a duplicate storage directory"
        );
        let mut changed = storage.old != storage.current;
        let mut artifacts: [PathBuf; 3] = Default::default();
        for (i, destination) in artifacts.iter_mut().enumerate() {
            let path = Path::new(row.get_ref(2 + i)?.as_str()?);
            *destination = storage
                .relocate(path, (mode == Mode::Startup).then_some(&id))
                .with_context(|| format!("reader item {id:?} artifact path"))?;
            changed |= path != destination;
            let required = i == 0 || mode != Mode::Startup;
            if !required && destination.as_os_str().is_empty() {
                continue;
            }
            let size = artifact_size(destination, required).with_context(|| {
                format!("reader item {id:?} artifact {}", destination.display())
            })?;
            if i == 0 && matches!(mode, Mode::Snapshot | Mode::LiveAudit) {
                ensure!(
                    (1..=MAX_SOURCE_BYTES).contains(&size),
                    "reader item {id:?} source is outside the retained size limit"
                );
            }
        }
        if changed && mode == Mode::Startup {
            updates.push(ItemUpdate {
                id: id.clone(),
                storage: storage.current.clone(),
                artifacts,
            });
        }
        locations.insert(id, storage);
    }
    Ok(locations)
}

fn inspect_segments(
    db: &Connection,
    locations: &HashMap<String, Storage>,
    mode: Mode,
    inspection: &mut Inspection,
) -> Result<()> {
    let mut segments = db.prepare(if mode == Mode::BeforeDigests {
        "select 0, item_id, status, coalesce(audio_path, ''), audio_bytes, ''
         from reader_segments where status='ready'"
    } else {
        "select id, item_id, status, coalesce(audio_path, ''), audio_bytes, audio_sha256
         from reader_segments order by item_id, segment_index"
    })?;
    let mut rows = segments.query([])?;
    while let Some(row) = rows.next()? {
        let id: i64 = row.get(0)?;
        let item = row.get_ref(1)?.as_str()?;
        let ready = row.get_ref(2)?.as_str()? == "ready";
        let old = Path::new(row.get_ref(3)?.as_str()?);
        let bytes: u64 = row.get(4)?;
        let original = row.get_ref(5)?.as_str()?;
        let storage = locations
            .get(item)
            .with_context(|| format!("reader segment {id} has no item {item:?}"))?;
        if !ready && (mode == Mode::LiveAudit || old.as_os_str().is_empty()) {
            continue;
        }
        let path = storage
            .relocate(old, (mode == Mode::Startup).then_some(item))
            .with_context(|| format!("reader item {item:?} audio path"))?;
        if ready {
            ensure!(
                has_extension(&path, &["mp3"]) && (1..=MAX_AUDIO_BYTES).contains(&bytes),
                "reader item {item:?} has invalid ready audio metadata"
            );
        }
        let required = ready || mode != Mode::Startup;
        let size = artifact_size(&path, required)
            .with_context(|| format!("reader item {item:?} audio {}", path.display()))?;
        ensure!(
            !required || (size == bytes && bytes <= MAX_AUDIO_BYTES),
            "reader item {item:?} audio size is {size}, expected {bytes}"
        );
        if mode == Mode::BeforeDigests {
            continue;
        }
        let digest = match mode {
            Mode::Startup if ready && original.is_empty() => {
                files::hash(&path).with_context(|| format!("digest Reader segment {id}"))?
            }
            Mode::Startup => original.to_ascii_lowercase(),
            _ => original.to_owned(),
        };
        if ready {
            ensure!(
                digest.len() == 64
                    && digest
                        .bytes()
                        .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')),
                "reader segment {id} has an invalid audio digest"
            );
        }
        match mode {
            Mode::Startup if old != path || digest != original => {
                inspection.segments.push(SegmentUpdate { id, path, digest });
            }
            Mode::Snapshot | Mode::LiveAudit if ready => {
                inspection.audio.push((path, bytes, digest))
            }
            Mode::Snapshot => {
                // The background audit covers ready segments only.
                ensure!(
                    files::hash(&path)?.eq_ignore_ascii_case(&digest),
                    "reader item {item:?} pending audio digest mismatch"
                );
            }
            _ => {}
        }
    }
    Ok(())
}

fn path_text(path: &Path) -> Result<&str> {
    path.to_str().context("Reader path is not UTF-8")
}

pub fn reconcile(db: &mut Connection, config: &Config) -> Result<()> {
    let plan = inspect(db, &config.reader, Mode::Startup)?;
    if !plan.root_changed && plan.items.is_empty() && plan.segments.is_empty() {
        return Ok(());
    }
    if plan.has_items {
        db::backup(config, db).context("protect Reader path migration")?;
    }
    let tx = db.transaction()?;
    for item in plan.items {
        let [source, normalized, manifest] = item.artifacts;
        tx.prepare_cached(
            "update reader_items
            set storage_dir=?, source_path=?, normalized_text_path=?, manifest_path=? where id=?",
        )?
        .execute(params![
            path_text(&item.storage)?,
            path_text(&source)?,
            path_text(&normalized)?,
            path_text(&manifest)?,
            item.id
        ])?;
    }
    for segment in plan.segments {
        tx.prepare_cached(
            "update reader_segments set audio_path=nullif(?, ''), audio_sha256=? where id=?",
        )?
        .execute(params![
            path_text(&segment.path)?,
            segment.digest,
            segment.id
        ])?;
    }
    tx.execute(
        "insert into app_metadata(key, value) values ('reader_root', ?)
         on conflict(key) do update set value=excluded.value",
        [path_text(&config.reader)?],
    )?;
    tx.commit()?;
    Ok(())
}

/// Read-only, including for a snapshot mounted at a different absolute path.
/// The caller schedules digest checks for the returned ready audio files.
pub fn validate(db: &Connection, config: &Config) -> Result<Vec<Audio>> {
    let mode = if config.validation().is_some() {
        Mode::Snapshot
    } else {
        Mode::LiveAudit
    };
    Ok(inspect(db, &config.reader, mode)?.audio)
}

pub fn validate_legacy(db: &Connection, root: &Path, version: i64) -> Result<()> {
    if version < 4 {
        let tables: i64 = db.query_row(
            "select count(*) from sqlite_schema where type='table'
             and name in ('reader_items','reader_segments')",
            [],
            |row| row.get(0),
        )?;
        if tables == 0 {
            return Ok(());
        }
        ensure!(tables == 2, "legacy Reader tables are incomplete");
        inspect(db, root, Mode::BeforeDigests)?;
    } else {
        for (path, _, digest) in inspect(db, root, Mode::Snapshot)?.audio {
            ensure!(
                files::hash(&path)? == digest,
                "{} digest mismatch",
                path.display()
            );
        }
    }
    Ok(())
}

#[test]
fn moved_storage_preserves_collections_and_only_repairs_paths_for_the_same_item() -> Result<()> {
    let storage = Storage::resolve(
        "book",
        "/retired/reader-library/collection/book".into(),
        Path::new(""),
        Path::new("/mounted/library"),
    )?;
    let current = Path::new("/mounted/library/collection/book/source.html");
    let mixed = Path::new("/earlier/reader-library/book/source.html");
    assert_eq!(
        storage.relocate(&storage.old.join("source.html"), None)?,
        current
    );
    assert!(storage.relocate(mixed, None).is_err());
    assert_eq!(storage.relocate(mixed, Some("book"))?, current);
    for other in [
        "/earlier/reader-library/another/source.html",
        "/retired/reader-library/collection/book/../another/source.html",
        "/retired/reader-library/collection/book-extra/source.html",
    ] {
        assert!(storage.relocate(Path::new(other), Some("book")).is_err());
    }
    Ok(())
}
