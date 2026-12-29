//! Publish with a single rename. New media and all parent directories must
//! reach disk before the index can reference them.
use std::{collections::BTreeMap, fs::File, io::Write, path::Path, sync::Arc};

use anyhow::Context;
use axum::http::StatusCode;
use chrono::{SecondsFormat, Utc};
use rustix::{
    fs::{self, AtFlags, CWD, Mode, OFlags, ResolveFlags},
    io::Errno,
};
use serde_json::{
    json,
    value::{RawValue, to_raw_value},
};

use super::form::Song;
use crate::{
    App,
    api::{Error, Result},
    catalog::{Catalog, Track},
    digest, files, station,
};

const MAX_INDEX_BYTES: u64 = 16 << 20;
const MAX_PRODUCT_BYTES: u64 = 9 << 30;
const MAX_ENTRIES: usize = 100_000;
const MAX_TRACKS: usize = 5_000;

pub(super) fn unavailable(error: impl std::fmt::Display) -> Error {
    eprintln!("add song: {error:#}");
    Error::coded(
        StatusCode::INTERNAL_SERVER_ERROR,
        "storage_unavailable",
        "Song storage is unavailable. Try again shortly.",
    )
}

fn conflict(message: impl Into<String>) -> Error {
    Error::coded(StatusCode::CONFLICT, "catalog_conflict", message)
}

pub(super) struct Pending {
    files: NewFiles,
    catalog: Catalog,
}

pub(super) fn prepare(app: &App, song: Song, duration: f64) -> Result<Pending> {
    let current = app.catalog.load_full();
    let sha = digest(&song.audio);
    if let Some(track) = current.tracks.iter().find(|t| t.audio_sha256 == sha) {
        return Err(Error::duplicate(&track.id, &track.title));
    }
    if app.recordings.load().contains(&sha) {
        return Err(Error::coded(
            StatusCode::CONFLICT,
            "private_recording",
            "private recordings cannot be added to the music library",
        ));
    }
    if current.tracks.len() >= MAX_TRACKS {
        return Err(conflict(
            "the library is full. Ask the service owner to free space",
        ));
    }
    let (product, _, entries) = files::budget(&app.config.root).map_err(unavailable)?;
    // Reserve a replacement index and headroom for SQLite.
    let reserved = MAX_INDEX_BYTES + (16 << 20);
    if product + (song.audio.len() + song.lyrics.len()) as u64 + reserved > MAX_PRODUCT_BYTES
        || entries + 8 >= MAX_ENTRIES
    {
        return Err(Error::coded(
            StatusCode::INSUFFICIENT_STORAGE,
            "storage_full",
            "the library does not have enough free storage for this song",
        ));
    }
    let archive = &app.config.archive;
    let old = files::read(&archive.join("index.json"), MAX_INDEX_BYTES).map_err(unavailable)?;
    current.verify().map_err(unavailable)?;

    let nonce = hex::encode(rand::random::<[u8; 16]>());
    let id = format!("upload-{nonce}");
    let index = append(
        &old,
        &json!({
            "id": id,
            "title": song.title,
            "artist": song.artist,
            "source": "Listener upload",
            "created_at": Utc::now().to_rfc3339_opts(SecondsFormat::AutoSi, true),
            "batch_index": null,
            "duration": duration,
            "play_count": null,
            "organized_dir": format!("uploads/Listener songs/{id}"),
            "audio_sha256": sha,
        }),
    )
    .map_err(unavailable)?;
    if index.len() as u64 > MAX_INDEX_BYTES {
        return Err(conflict("the library metadata is full"));
    }
    let mut files = NewFiles::stage(archive, id, &song).map_err(unavailable)?;
    let catalog = Catalog::from_index(&app.config, &index).map_err(|err| {
        conflict(format!(
            "this song exceeds the library's format or text limits: {err}"
        ))
    })?;
    let name = format!(".song-index-{nonce}");
    let file = create(&files.archive, &name).map_err(unavailable)?;
    files.index = Some(name);
    write(file, &index).map_err(unavailable)?;
    Ok(Pending { files, catalog })
}

// Borrow raw values to preserve unrecognized metadata, including numbers that
// would lose precision if round-tripped through a floating-point representation.
fn append(old: &[u8], item: &serde_json::Value) -> anyhow::Result<Vec<u8>> {
    let mut fields: BTreeMap<String, &RawValue> = serde_json::from_slice(old)?;
    let tracks = fields
        .remove("tracks")
        .context("archive index missing tracks")?;
    let mut items: Vec<&RawValue> = serde_json::from_str(tracks.get())?;
    let item = to_raw_value(item)?;
    items.push(&item);
    let tracks = to_raw_value(&items)?;
    fields.insert("tracks".to_owned(), &tracks);
    Ok(serde_json::to_vec(&fields)?)
}

impl Pending {
    // Called inside app.db so station commands see a single catalog revision.
    pub(super) fn publish(mut self, app: &App) -> Result<Track> {
        let files = &mut self.files;
        let track = self
            .catalog
            .get(&files.id)
            .cloned()
            .ok_or_else(|| unavailable("missing uploaded track"))?;
        let temp = files
            .index
            .as_deref()
            .ok_or_else(|| unavailable("missing temporary index"))?;
        fs::renameat(&files.archive, temp, &files.archive, "index.json").map_err(unavailable)?;
        // After rename even a final sync failure must leave the media intact.
        files.published = true;
        app.catalog.store(Arc::new(self.catalog));
        station::catalog_changed(app);
        files.archive.sync_all().map_err(unavailable)?;
        Ok(track)
    }
}

const DIR_FLAGS: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::CLOEXEC)
    .union(OFlags::NOFOLLOW);
const DIR_MODE: Mode = Mode::from_raw_mode(0o755);

fn directory(parent: &File, name: &str) -> anyhow::Result<File> {
    match fs::mkdirat(parent, name, DIR_MODE) {
        Ok(()) | Err(Errno::EXIST) => {}
        Err(e) => return Err(e.into()),
    }
    Ok(fs::openat(parent, name, DIR_FLAGS, Mode::empty())?.into())
}

fn create(dir: &File, name: &str) -> anyhow::Result<File> {
    let flags = OFlags::CREATE | OFlags::EXCL | OFlags::WRONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW;
    Ok(fs::openat(dir, name, flags, Mode::from_raw_mode(0o644))?.into())
}

fn write(mut file: File, bytes: &[u8]) -> anyhow::Result<()> {
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}

// Anchor writes and rollback to the same directories, rejecting symlinks even
// if the filesystem changes between budget inspection and file creation.
struct NewFiles {
    archive: File,
    parent: File,
    dir: File,
    id: String,
    index: Option<String>,
    published: bool,
}

impl NewFiles {
    fn stage(path: &Path, id: String, song: &Song) -> anyhow::Result<Self> {
        let archive = File::from(fs::openat2(
            CWD,
            path,
            DIR_FLAGS,
            Mode::empty(),
            ResolveFlags::NO_SYMLINKS,
        )?);
        let uploads = directory(&archive, "uploads")?;
        let parent = directory(&uploads, "Listener songs")?;
        fs::mkdirat(&parent, id.as_str(), DIR_MODE)?;
        let dir = match fs::openat(&parent, id.as_str(), DIR_FLAGS, Mode::empty()) {
            Ok(dir) => File::from(dir),
            Err(err) => {
                let _ = fs::unlinkat(&parent, id.as_str(), AtFlags::REMOVEDIR);
                return Err(err.into());
            }
        };
        let files = Self {
            archive,
            parent,
            dir,
            id,
            index: None,
            published: false,
        };
        write(create(&files.dir, "audio.mp3")?, &song.audio)?;
        if !song.lyrics.is_empty() {
            write(create(&files.dir, "lyrics.md")?, song.lyrics.as_bytes())?;
        }
        for dir in [&files.dir, &files.parent, &uploads, &files.archive] {
            dir.sync_all()?;
        }
        Ok(files)
    }
}

impl Drop for NewFiles {
    fn drop(&mut self) {
        if self.published {
            return;
        }
        if let Some(name) = self.index.as_deref() {
            let _ = fs::unlinkat(&self.archive, name, AtFlags::empty());
        }
        for name in ["audio.mp3", "lyrics.md"] {
            let _ = fs::unlinkat(&self.dir, name, AtFlags::empty());
        }
        let _ = fs::unlinkat(&self.parent, self.id.as_str(), AtFlags::REMOVEDIR);
    }
}
