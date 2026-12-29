//! A complete, immutable catalog is published only after all entries validate.
mod lyrics;

use crate::{config::Config, digest, files};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

const MAX_JSON: u64 = 16 << 20;
const MAX_TEXT: u64 = 1 << 20;
const MAX_MEDIA: u64 = 512 << 20;

#[derive(Deserialize)]
struct Index {
    tracks: Vec<Entry>,
}

// Imported archives may omit descriptive fields or explicitly set them to
// null. Identifier, path, duration and digest remain mandatory.
fn nullable<'de, T, D>(d: D) -> Result<T, D::Error>
where
    T: Deserialize<'de> + Default,
    D: serde::Deserializer<'de>,
{
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}

fn batch_order(value: &Value) -> String {
    // Archive order predates the numeric batch index. Imported numbers and
    // strings compare as unquoted text, with missing entries sorted as <nil>.
    match value {
        Value::Null => "<nil>".into(),
        Value::String(s) => s.clone(),
        Value::Number(n) if n.is_f64() => n.as_f64().unwrap().to_string(),
        _ => value.to_string(),
    }
}

#[derive(Deserialize)]
struct Entry {
    id: String,
    organized_dir: PathBuf,
    audio_sha256: String,
    duration: Value,
    #[serde(default, deserialize_with = "nullable")]
    title: String,
    #[serde(default, deserialize_with = "nullable")]
    artist: String,
    #[serde(default, deserialize_with = "nullable")]
    source: String,
    #[serde(default, deserialize_with = "nullable")]
    created_at: String,
    #[serde(default)]
    batch_index: Value,
    #[serde(default)]
    play_count: Value,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Labels {
    #[serde(deserialize_with = "nullable")]
    title: String,
    #[serde(deserialize_with = "nullable")]
    artist: String,
    #[serde(deserialize_with = "nullable")]
    summary: String,
    #[serde(deserialize_with = "nullable")]
    cover: PathBuf,
}

#[derive(Deserialize)]
struct Curated {
    #[serde(default, deserialize_with = "unique_labels")]
    tracks: HashMap<String, Labels>,
}

fn unique_labels<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<HashMap<String, Labels>, D::Error> {
    use serde::de::{Error, MapAccess, Visitor};
    struct LabelsById;
    impl<'de> Visitor<'de> for LabelsById {
        type Value = HashMap<String, Labels>;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("labels keyed by track ID")
        }
        fn visit_map<M: MapAccess<'de>>(
            self,
            mut map: M,
        ) -> std::result::Result<Self::Value, M::Error> {
            let mut labels = HashMap::new();
            while let Some((id, label)) = map.next_entry::<String, Option<Labels>>()? {
                if labels.len() >= 5000 || labels.insert(id, label.unwrap_or_default()).is_some() {
                    return Err(M::Error::custom("duplicate or excessive curated tracks"));
                }
            }
            Ok(labels)
        }
    }
    d.deserialize_map(LabelsById)
}

#[derive(Clone, Serialize)]
pub struct Track {
    pub batch_index: Value,
    pub play_count: Value,
    #[serde(serialize_with = "serialize_seconds")]
    pub duration: f64,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub cover_sha256: String,
    pub source: String,
    pub artist: String,
    pub title: String,
    pub group: String,
    pub summary: String,
    pub search_text: String,
    pub audio_sha256: String,
    pub id: String,
    pub created_at: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub lyrics_quality_status: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub lyrics_timing_sha256: String,
    pub audio_bytes: u64,
    pub has_lyrics: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub has_synced_lyrics: bool,
    pub has_cover: bool,
    #[serde(skip)]
    pub audio: PathBuf,
    #[serde(skip)]
    pub cover: Option<PathBuf>,
    #[serde(skip)]
    cover_bytes: u64,
    #[serde(skip)]
    pub timing: Option<PathBuf>,
    #[serde(skip)]
    pub text: String,
    #[serde(skip)]
    pub prompt: String,
}

fn serialize_seconds<S: serde::Serializer>(v: &f64, s: S) -> std::result::Result<S::Ok, S::Error> {
    if v.fract() == 0.0 {
        s.serialize_u64(*v as u64)
    } else {
        s.serialize_f64(*v)
    }
}

#[cfg_attr(test, derive(Default))]
pub struct Catalog {
    pub tracks: Vec<Track>,
    pub index: HashMap<String, usize>,
    pub revision: String,
    inputs: Vec<(PathBuf, String)>,
}

pub fn valid_id(id: &str) -> bool {
    id.len() <= 128
        && id.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}

fn fingerprint(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

fn first<const N: usize>(values: [String; N]) -> String {
    values
        .into_iter()
        .find(|s| !s.trim().is_empty())
        .unwrap_or_default()
}

fn optional_text(path: &Path) -> Result<String> {
    if !path.try_exists()? {
        return Ok(String::new());
    }
    Ok(String::from_utf8_lossy(&files::read(path, MAX_TEXT)?).into_owned())
}

fn media_size(path: &Path) -> Result<u64> {
    let size = files::open(path)?.metadata()?.len();
    ensure!(
        (1..=MAX_MEDIA).contains(&size),
        "empty or oversized media {}",
        path.display()
    );
    Ok(size)
}

impl Catalog {
    pub fn load(config: &Config) -> Result<Self> {
        Self::from_index(
            config,
            &files::read(&config.archive.join("index.json"), MAX_JSON)?,
        )
    }

    pub fn from_index(config: &Config, bytes: &[u8]) -> Result<Self> {
        ensure!(bytes.len() <= MAX_JSON as usize, "index too large");
        ensure!(
            bytes.trim_ascii_start().starts_with(b"{"),
            "index must be an object"
        );
        let entries = serde_json::from_slice::<Index>(bytes)?.tracks;
        ensure!(
            (1..=5000).contains(&entries.len()),
            "require 1 to 5000 songs"
        );
        let mut inputs = vec![(config.archive.join("index.json"), digest(bytes))];
        let mut labels = |path: PathBuf| -> Result<_> {
            let data = files::read(&path, MAX_JSON)?;
            ensure!(
                data.trim_ascii_start().starts_with(b"{"),
                "curated metadata must be an object"
            );
            inputs.push((path, digest(&data)));
            Ok(serde_json::from_slice::<Curated>(&data)?.tracks)
        };
        let mut curated = labels(config.root.join("curated-tracks.json"))?;
        if let Some(root) = &config.timed_lyrics
            && root.join("subjects.json").try_exists()?
        {
            for (id, subject) in labels(root.join("subjects.json"))? {
                let old = curated.entry(id).or_default();
                if !subject.title.is_empty() {
                    old.title = subject.title;
                }
                if !subject.artist.is_empty() {
                    old.artist = subject.artist;
                }
                if !subject.summary.is_empty() {
                    old.summary = subject.summary;
                }
            }
        }

        let mut tracks = Vec::with_capacity(entries.len());
        let mut total = 0;
        for entry in entries {
            let id = entry.id.clone();
            let track = entry
                .resolve(config, curated.remove(&id).unwrap_or_default())
                .with_context(|| format!("invalid track {id}"))?;
            total += track.search_text.len();
            ensure!(
                track.search_text.len() <= MAX_TEXT as usize && total <= 8 << 20,
                "track text exceeds memory limit"
            );
            if let Some(path) = &track.timing {
                inputs.push((path.clone(), track.lyrics_timing_sha256.clone()));
            }
            tracks.push(track);
        }
        tracks.sort_by_cached_key(|t| {
            (
                t.group.to_lowercase(),
                t.created_at.clone(),
                batch_order(&t.batch_index),
            )
        });
        let mut index = HashMap::with_capacity(tracks.len());
        for (i, t) in tracks.iter().enumerate() {
            ensure!(
                index.insert(t.id.clone(), i).is_none(),
                "duplicate track {}",
                t.id
            );
        }
        // Keep the original digest for unchanged catalogs, including HTML escapes.
        let json = serde_json::to_string(&tracks)?
            .replace('&', r"\u0026")
            .replace('<', r"\u003c")
            .replace('>', r"\u003e")
            .replace('\u{2028}', r"\u2028")
            .replace('\u{2029}', r"\u2029");
        Ok(Self {
            revision: digest(json),
            tracks,
            index,
            inputs,
        })
    }

    pub fn get(&self, id: &str) -> Option<&Track> {
        self.index.get(id).map(|i| &self.tracks[*i])
    }

    pub fn verify(&self) -> Result<()> {
        for (path, expected) in &self.inputs {
            ensure!(
                files::hash(path)? == *expected,
                "catalog changed at {}",
                path.display()
            );
        }
        Ok(())
    }

    pub fn audit_media(
        &self,
        stop: &tokio_util::sync::CancellationToken,
        audit: crate::health::Audit,
    ) -> Result<()> {
        for (index, t) in self.tracks.iter().enumerate() {
            ensure!(!stop.is_cancelled(), "media audit cancelled");
            ensure!(
                files::matches(
                    &t.audio,
                    t.audio_bytes,
                    audit.due(index).then_some(&t.audio_sha256)
                )?,
                "invalid audio for {}",
                t.id
            );
            if let Some(cover) = &t.cover {
                ensure!(
                    files::matches(
                        cover,
                        t.cover_bytes,
                        audit.due(index).then_some(&t.cover_sha256)
                    )?,
                    "invalid cover for {}",
                    t.id
                );
            }
        }
        Ok(())
    }
}

impl Entry {
    fn resolve(self, config: &Config, labels: Labels) -> Result<Track> {
        ensure!(
            valid_id(&self.id)
                && fingerprint(&self.audio_sha256)
                && files::relative(&self.organized_dir),
            "invalid ID, path or audio digest"
        );
        let duration = self
            .duration
            .as_f64()
            .or_else(|| self.duration.as_str()?.parse().ok())
            .context("invalid duration")?;
        ensure!(
            (0.05..=1e9).contains(&duration),
            "duration outside supported range"
        );
        let dir = config.archive.join(&self.organized_dir);
        let audio = dir.join("audio.mp3");
        let audio_bytes = media_size(&audio)?;
        let cover = [dir.join("cover-large.jpg"), dir.join("cover.jpg")]
            .into_iter()
            .chain(files::relative(&labels.cover).then(|| config.root.join(labels.cover)))
            .find(|p| p.is_file());
        let (cover_bytes, cover_sha256) = if let Some(path) = &cover {
            let ext = path
                .extension()
                .unwrap_or_default()
                .to_string_lossy()
                .to_ascii_lowercase();
            ensure!(
                matches!(ext.as_str(), "jpg" | "jpeg" | "png" | "gif" | "webp"),
                "unsupported cover"
            );
            (media_size(path)?, files::hash(path)?)
        } else {
            (0, String::new())
        };
        let timing = std::iter::once(dir.join("lyrics.timed.json"))
            .chain(
                config
                    .timed_lyrics
                    .as_ref()
                    .map(|p| p.join(format!("{}.json", self.id))),
            )
            .find(|p| p.is_file());
        let (lyrics_timing_sha256, timed) = if let Some(path) = &timing {
            let data = files::read(path, 2 << 20)?;
            (
                digest(&data),
                lyrics::parse(&data, &self.id, &self.audio_sha256, duration)?,
            )
        } else {
            Default::default()
        };
        let text = if timed.display_text.is_empty() {
            optional_text(&dir.join("lyrics.md"))?
        } else {
            timed.display_text
        };
        let prompt = optional_text(&dir.join("prompt.txt"))?;
        let title = first([labels.title, self.title, self.id.clone()]);
        let artist = first([labels.artist, self.artist, "Zak".into()]);
        let group = self
            .organized_dir
            .iter()
            .nth(1)
            .and_then(|v| v.to_str())
            .unwrap_or(&title)
            .to_owned();
        let search_text = [
            &title,
            &artist,
            &self.source,
            &self.created_at,
            &labels.summary,
            &text,
            &prompt,
        ]
        .map(String::as_str)
        .join("\n");
        Ok(Track {
            id: self.id,
            group,
            title,
            artist,
            search_text,
            summary: labels.summary,
            source: self.source,
            created_at: self.created_at,
            batch_index: self.batch_index,
            play_count: self.play_count,
            duration,
            audio,
            audio_sha256: self.audio_sha256,
            audio_bytes,
            has_cover: cover.is_some(),
            cover,
            cover_sha256,
            cover_bytes,
            timing,
            lyrics_timing_sha256,
            lyrics_quality_status: timed.status,
            has_synced_lyrics: timed.synced,
            has_lyrics: timed.synced || !text.trim().is_empty(),
            text,
            prompt,
        })
    }
}
