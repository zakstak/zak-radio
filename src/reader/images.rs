use std::{
    collections::{HashMap, VecDeque},
    fs::{File, Metadata},
    io::Read,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::{Arc, LazyLock},
};

use anyhow::ensure;
use axum::{Extension, extract::Path as Route, http::StatusCode};
use html_escape::decode_html_entities;
use laravel::http::{IntoResponse, Json, Response};
use parking_lot::Mutex;
use percent_encoding::percent_decode_str;
use regex::Regex;
use rusqlite::OptionalExtension;
use serde::Serialize;
use tokio::sync::broadcast;
use url::Url;

use super::{IMAGE_TYPES, MAX_SOURCE_BYTES, check_id, has_extension, relative};
use crate::{
    App,
    api::{Error, Result},
    files,
};

const MAX_IMAGES: usize = 200;
const MAX_ALT_BYTES: usize = 512;
const MAX_CACHE_ITEMS: usize = 64;
const MAX_CACHE_BYTES: usize = 2 << 20;
const MAX_PARSES: usize = 2;

#[derive(Serialize)]
struct Image {
    index: usize,
    src: String,
    alt: String,
    figure: String,
}

type Images = Arc<[Image]>;

#[derive(PartialEq, Eq)]
struct Source {
    id: String,
    path: PathBuf,
    url: Option<String>,
    directory: PathBuf,
}

#[derive(PartialEq, Eq)]
struct Stamp {
    inode: u64,
    bytes: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}

impl From<Metadata> for Stamp {
    fn from(meta: Metadata) -> Self {
        Self {
            inode: meta.ino(),
            bytes: meta.len(),
            modified: (meta.mtime(), meta.mtime_nsec()),
            changed: (meta.ctime(), meta.ctime_nsec()),
        }
    }
}

#[derive(PartialEq, Eq)]
struct Signature {
    source: Source,
    document: Stamp,
    directory: Option<Stamp>,
}

struct Cached {
    signature: Signature,
    images: Images,
    bytes: usize,
}

#[derive(Default)]
struct Cache {
    entries: VecDeque<Cached>,
    parsing: HashMap<String, broadcast::Sender<Images>>,
}

impl Cache {
    fn get(&mut self, signature: &Signature) -> Option<Images> {
        let index = self
            .entries
            .iter()
            .position(|e| e.signature.source.id == signature.source.id)?;
        let hit = self.entries.remove(index)?;
        if &hit.signature != signature {
            return None;
        }
        let images = hit.images.clone();
        self.entries.push_back(hit);
        Some(images)
    }

    fn put(&mut self, signature: Signature, images: Images) {
        let source = &signature.source;
        let bytes = size_of::<Cached>()
            + source.id.len()
            + source.path.as_os_str().len()
            + source.directory.as_os_str().len()
            + source.url.as_ref().map_or(0, String::len)
            + size_of_val(&*images)
            + images
                .iter()
                .map(|image| image.src.len() + image.alt.len() + image.figure.len())
                .sum::<usize>();
        let mut total = self.entries.iter().map(|entry| entry.bytes).sum::<usize>() + bytes;
        while self.entries.len() >= MAX_CACHE_ITEMS || total > MAX_CACHE_BYTES {
            let Some(oldest) = self.entries.pop_front() else {
                return;
            };
            total -= oldest.bytes;
        }
        self.entries.push_back(Cached {
            signature,
            images,
            bytes,
        });
    }
}

#[derive(Default)]
pub struct Reader {
    cache: Mutex<Cache>,
}

enum Load {
    Ready(Images),
    Pending(broadcast::Receiver<Images>),
}

fn unavailable() -> Error {
    Error::new(
        StatusCode::INTERNAL_SERVER_ERROR,
        "reader storage unavailable",
    )
}

impl Reader {
    // A single blocking job owns a parse through cache publication, even if
    // the initiating request goes away. Other requests wait asynchronously.
    fn load(&self, source: Source, root: &Path) -> Result<Load> {
        if !has_extension(&source.path, &["html", "htm"])
            || relative(&source.path, root).is_none()
            || relative(&source.directory, root).is_none()
        {
            return Ok(Load::Ready(Arc::default()));
        }
        let file = files::open(&source.path).map_err(|_| unavailable())?;
        let document = Stamp::from(file.metadata().map_err(|_| unavailable())?);
        if document.bytes > MAX_SOURCE_BYTES {
            return Err(unavailable());
        }
        let signature = Signature {
            directory: crate::files::directory(&source.directory)
                .and_then(|dir| dir.metadata())
                .ok()
                .map(Stamp::from),
            source,
            document,
        };
        let id = &signature.source.id;
        {
            let mut cache = self.cache.lock();
            if let Some(hit) = cache.get(&signature) {
                return Ok(Load::Ready(hit));
            }
            if let Some(active) = cache.parsing.get(id) {
                return Ok(Load::Pending(active.subscribe()));
            }
            if cache.parsing.len() >= MAX_PARSES {
                return Err(Error::new(
                    StatusCode::TOO_MANY_REQUESTS,
                    "reader image parser is busy",
                )
                .header("retry-after", 2));
            }
            cache.parsing.insert(id.clone(), broadcast::channel(1).0);
        }

        let parsed = parse(file, &signature.source);
        let mut cache = self.cache.lock();
        let active = cache.parsing.remove(id);
        let images = parsed.map_err(|_| unavailable())?;
        cache.put(signature, images.clone());
        if let Some(active) = active {
            let _ = active.send(images.clone());
        }
        Ok(Load::Ready(images))
    }
}

fn image_name(index: usize, src: &str, base: Option<&Url>) -> Option<String> {
    let src = decode_html_entities(src);
    let resolved = Url::options().base_url(base).parse(&src).ok();
    let path = resolved.as_ref().map_or_else(
        || src.split(['?', '#']).next().unwrap_or_default(),
        Url::path,
    );
    let path = percent_decode_str(path).decode_utf8_lossy();
    let leaf = path.rsplit('/').next()?;
    let extension = leaf.rsplit_once('.').map_or("png", |(_, ext)| ext);
    IMAGE_TYPES
        .iter()
        .any(|kind| extension.eq_ignore_ascii_case(kind))
        .then(|| format!("{index:03}.{extension}"))
}

fn parse(file: File, source: &Source) -> anyhow::Result<Images> {
    static TAG: LazyLock<regex::bytes::Regex> =
        LazyLock::new(|| regex::bytes::Regex::new(r"(?i-u)<img\b[^>]*>").unwrap());
    static SRC: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"(?i-u:\bsrc)=["']([^"']+)"#).unwrap());
    static ALT: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"(?i-u:\balt)=["']([^"']*)"#).unwrap());
    static FIGURE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i-u)\bfigure\s+([0-9]+)\b").unwrap());
    let mut data = Vec::new();
    file.take(MAX_SOURCE_BYTES + 1).read_to_end(&mut data)?;
    ensure!(
        data.len() as u64 <= MAX_SOURCE_BYTES,
        "Reader source grew during read"
    );
    let base = source.url.as_deref().and_then(|url| Url::parse(url).ok());
    let mut images = Vec::new();
    // Import assigns filenames by raw tag order, including unusable images.
    // Only the local file's extension comes from the URL. No network access.
    for (index, raw) in TAG.find_iter(&data).take(MAX_IMAGES).enumerate() {
        let tag = String::from_utf8_lossy(raw.as_bytes());
        let Some(src) = SRC.captures(&tag) else {
            continue;
        };
        let Some(name) = image_name(index, &src[1], base.as_ref()) else {
            continue;
        };
        if files::open(&source.directory.join(&name)).is_err() {
            continue;
        }
        let alt = ALT.captures(&tag);
        let alt = decode_html_entities(alt.as_ref().map_or("", |m| &m[1]));
        let alt = alt.trim();
        let alt = &alt[..alt.floor_char_boundary(MAX_ALT_BYTES)];
        let figure = FIGURE.captures(alt).map_or_else(
            || format!("Image {}", index + 1),
            |m| format!("Figure {}", &m[1]),
        );
        images.push(Image {
            index,
            src: format!("/reader-image/{}/{name}", source.id),
            alt: if alt.is_empty() {
                figure.clone()
            } else {
                alt.to_owned()
            },
            figure,
        });
    }
    Ok(images.into())
}

#[derive(Serialize)]
struct ImageList<'a> {
    item_id: &'a str,
    images: &'a [Image],
}

pub(super) async fn list(
    Extension(app): Extension<App>,
    Route(id): Route<String>,
) -> Result<Response> {
    check_id(&id)?;
    let source = app
        .db(move |db| {
            db.query_row(
                "select id, source_path, source_url, storage_dir from reader_items where id=?",
                [id],
                |row| {
                    Ok(Source {
                        id: row.get(0)?,
                        path: PathBuf::from(row.get::<_, String>(1)?),
                        url: row.get(2)?,
                        directory: PathBuf::from(row.get::<_, String>(3)?).join("images"),
                    })
                },
            )
            .optional()?
            .ok_or_else(Error::missing)
        })
        .await?;
    let id = source.id.clone();
    let load = tokio::task::spawn_blocking(move || app.reader.load(source, &app.config.reader))
        .await
        .map_err(anyhow::Error::from)??;
    let images = match load {
        Load::Ready(images) => images,
        Load::Pending(mut active) => active.recv().await.map_err(|_| unavailable())?,
    };
    Ok(Json(ImageList {
        item_id: &id,
        images: &images,
    })
    .into_response())
}
