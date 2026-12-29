//! The only publication point is an atomic replacement of a private index.
//! Never derive a path from a title, uploaded filename or bearer link.
use super::*;
use crate::{Catalog, Config, health::Audit};
use anyhow::{Result as Checked, ensure};
use rustix::fs::{self, AtFlags, Mode, OFlags};
use std::{collections::HashSet, fs::File, io::Write, path::PathBuf};

const INDEX_LIMIT: u64 = 4 << 20;
const INDEX: &str = "playlists.json";

impl Recording {
    pub(super) fn path(&self, config: &Config) -> PathBuf {
        config
            .root
            .join("recordings")
            .join(format!("{}.mp3", &self.id[2..]))
    }
}

impl Collection {
    pub fn load(config: &Config, catalog: &Catalog) -> Checked<Self> {
        let dir = config.root.join("recordings");
        if !dir.try_exists()? {
            return Ok(Self::default());
        }
        files::directory(&dir)?;
        let index = dir.join(INDEX);
        if !index.try_exists()? {
            ensure!(
                dir.read_dir()?.all(|entry| entry
                    .is_ok_and(|e| e.file_name().to_string_lossy().starts_with(".pending-"))),
                "missing recordings index"
            );
            return Ok(Self::default());
        }
        let bytes = files::read(&index, INDEX_LIMIT)?;
        let collection: Self = serde_json::from_slice(&bytes)
            .map_err(|_| anyhow::anyhow!("invalid recordings index"))?;
        let mut lists = HashSet::new();
        let mut ids = HashSet::new();
        let mut links = HashSet::new();
        let songs: HashSet<_> = catalog.tracks.iter().map(|t| &t.audio_sha256).collect();
        for p in &collection.playlists {
            ensure!(
                hex_id(&p.owner, 64)
                    && hex_id(&p.id, 32)
                    && lists.insert(&p.id)
                    && title(&p.name)
                    && p.yoto.as_ref().is_none_or(yoto::Binding::valid)
                    && (1..u64::MAX).contains(&p.revision)
                    && !p.tracks.is_empty()
                    && p.tracks.len() <= MAX_TRACKS,
                "invalid recording playlist"
            );
            let mut requests = HashSet::new();
            for t in &p.tracks {
                ensure!(
                    t.id.strip_prefix("r:").is_some_and(|s| hex_id(s, 32))
                        && hex_id(&t.request, 32)
                        && requests.insert(&t.request)
                        && ids.insert(&t.id)
                        && title(&t.title)
                        && hex_id(&t.link, 64)
                        && links.insert(&t.link)
                        && hex_id(&t.sha, 64)
                        && !songs.contains(&t.sha)
                        && (1..=upload::MAX_AUDIO_BYTES as u64).contains(&t.bytes),
                    "invalid or overlapping recording"
                );
            }
        }
        Ok(collection)
    }

    pub fn contains(&self, sha: &str) -> bool {
        self.playlists
            .iter()
            .any(|p| p.tracks.iter().any(|t| t.sha == sha))
    }

    pub fn audit(&self, config: &Config, audit: Audit, stop: &CancellationToken) -> Checked<()> {
        for (i, t) in self.playlists.iter().flat_map(|p| &p.tracks).enumerate() {
            ensure!(
                !stop.is_cancelled()
                    && files::matches(&t.path(config), t.bytes, audit.due(i).then_some(&t.sha))?,
                "invalid recording media"
            );
        }
        Ok(())
    }

    pub(super) fn publish(self, app: &App, audio: Option<(&str, &[u8])>) -> Result<()> {
        let bytes = serde_json::to_vec(&self).map_err(unavailable)?;
        let (size, _, entries) = files::budget(&app.config.root).map_err(unavailable)?;
        if bytes.len() as u64 > INDEX_LIMIT
            || entries + 8 >= 100_000
            || size + audio.map_or(0, |(_, data)| data.len() as u64) + INDEX_LIMIT + (16 << 20)
                > 9 << 30
        {
            return Err(Error::new(
                StatusCode::INSUFFICIENT_STORAGE,
                "Recording storage is full.",
            ));
        }
        let root = files::directory(&app.config.root).map_err(unavailable)?;
        let root = directory(&root, ".").map_err(unavailable)?;
        match fs::mkdirat(&root, "recordings", Mode::from_raw_mode(0o700)) {
            Ok(()) | Err(rustix::io::Errno::EXIST) => (),
            Err(e) => return Err(unavailable(e)),
        }
        let dir = directory(&root, "recordings").map_err(unavailable)?;
        root.sync_all().map_err(unavailable)?;
        let pending = format!(".pending-{}", hex::encode(rand::random::<[u8; 16]>()));
        let mut staged = Staged {
            dir: &dir,
            names: vec![],
        };
        // Establish a durable empty index before writing the first file. A crash
        // can leave unreachable media, never a partial index or a dead station.
        let current = app.recordings.load();
        let path = app.config.root.join("recordings").join(INDEX);
        let expected = serde_json::to_vec(&**current).map_err(unavailable)?;
        if current.playlists.is_empty() && !path.try_exists().map_err(unavailable)? {
            staged.write(&pending, &expected).map_err(unavailable)?;
            fs::renameat_with(
                &dir,
                pending.as_str(),
                &dir,
                INDEX,
                fs::RenameFlags::NOREPLACE,
            )
            .map_err(unavailable)?;
            staged.names.clear();
            dir.sync_all().map_err(unavailable)?;
        } else if files::read(&path, INDEX_LIMIT).map_err(unavailable)? != expected {
            return Err(unavailable("index changed"));
        }
        staged.write(&pending, &bytes).map_err(unavailable)?;
        if let Some((id, data)) = audio {
            staged
                .write(&format!("{}.mp3", &id[2..]), data)
                .map_err(unavailable)?;
            dir.sync_all().map_err(unavailable)?;
        }
        fs::renameat(&dir, pending.as_str(), &dir, INDEX).map_err(unavailable)?;
        staged.names.clear();
        app.recordings.store(std::sync::Arc::new(self));
        dir.sync_all().map_err(unavailable)?;
        Ok(())
    }
}

fn directory(parent: &File, name: &str) -> Checked<File> {
    Ok(fs::openat(
        parent,
        name,
        OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::RDONLY | OFlags::CLOEXEC,
        Mode::empty(),
    )?
    .into())
}

struct Staged<'a> {
    dir: &'a File,
    names: Vec<String>,
}

impl Staged<'_> {
    fn write(&mut self, name: &str, data: &[u8]) -> Checked<()> {
        let mut file = File::from(fs::openat(
            self.dir,
            name,
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::from_raw_mode(0o600),
        )?);
        self.names.push(name.into());
        file.write_all(data)?;
        file.sync_all()?;
        Ok(())
    }
}
impl Drop for Staged<'_> {
    fn drop(&mut self) {
        for name in &self.names {
            let _ = fs::unlinkat(self.dir, name.as_str(), AtFlags::empty());
        }
    }
}
