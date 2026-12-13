//! Reader items are imported on the retained volume. Playback is the only
//! Reader state changed by an HTTP request.
mod images;
mod library;
mod playback;
mod storage;

use std::path::{Path, PathBuf};

use axum::{
    Extension,
    extract::Path as Route,
    http::{HeaderMap, StatusCode},
};
use laravel::http::Response;
use rusqlite::{OptionalExtension, params};

use crate::{
    App,
    api::{Error, Result},
    catalog::valid_id,
    files,
};

pub use images::Reader;
pub use storage::{reconcile, validate, validate_legacy};

const MAX_SOURCE_BYTES: u64 = 8 << 20;
const PRIVATE: &str = "private, no-store";
const IMAGE_TYPES: &[&str] = &["jpg", "jpeg", "png", "gif", "webp"];

pub fn routes(route: &mut laravel::routing::Router) {
    route.get("/api/reader/items", library::items);
    route.get("/api/reader/items/{id}", library::item);
    route.get("/api/reader/items/{id}/segments", library::segments);
    route.get("/api/reader/items/{id}/images", images::list);
    route.get("/api/reader/playback", playback::get);
    route.post("/api/reader/playback", playback::save);
    route.get("/reader-media/{id}/{segment}", media);
    route.get("/reader-image/{id}/{name}", image);
    route.get("/reader-source/{id}/source", source);
}

fn check_id(id: &str) -> Result<()> {
    if valid_id(id) {
        Ok(())
    } else {
        Err(Error::missing())
    }
}

// Only join normal components to a trusted root. files::open also checks for
// symlinks on the actual file descriptor path, including every ancestor.
fn relative<'a>(path: &'a Path, root: &Path) -> Option<&'a Path> {
    let tail = path.strip_prefix(root).ok()?;
    (root.is_absolute() && files::relative(tail)).then_some(tail)
}

fn has_extension(path: &Path, allowed: &[&str]) -> bool {
    path.extension()
        .and_then(|s| s.to_str())
        .is_some_and(|ext| allowed.iter().any(|kind| ext.eq_ignore_ascii_case(kind)))
}

async fn media(
    Extension(app): Extension<App>,
    Route((id, segment)): Route<(String, String)>,
    headers: HeaderMap,
) -> Result<Response> {
    check_id(&id)?;
    if segment.contains('/') {
        return Err(Error::missing());
    }
    let index = segment
        .rsplit_once('.')
        .map_or(segment.as_str(), |(stem, _)| stem)
        .parse::<i64>()
        .map_err(|_| Error::missing())?;
    let path = app
        .db(move |db| {
            db.query_row(
                "select audio_path from reader_segments
                 where item_id=? and segment_index=? and status='ready' and audio_path is not null",
                params![id, index],
                |row| row.get::<_, String>(0).map(PathBuf::from),
            )
            .optional()?
            .ok_or_else(Error::missing)
        })
        .await?;
    if relative(&path, &app.config.reader).is_none() || !has_extension(&path, &["mp3"]) {
        return Err(Error::missing());
    }
    files::serve(path, headers, PRIVATE, Some("audio/mpeg"), None).await
}

fn forbidden() -> Error {
    Error::new(StatusCode::FORBIDDEN, "forbidden")
}

async fn image(
    Extension(app): Extension<App>,
    Route((id, name)): Route<(String, String)>,
    headers: HeaderMap,
) -> Result<Response> {
    check_id(&id)?;
    if Path::new(&name).file_name() != Some(name.as_ref()) {
        return Err(Error::missing());
    }
    let storage = app
        .db(move |db| {
            db.query_row(
                "select storage_dir from reader_items where id=?",
                [id],
                |row| row.get::<_, String>(0).map(PathBuf::from),
            )
            .optional()?
            .ok_or_else(Error::missing)
        })
        .await?;
    let path = storage.join("images").join(name);
    if relative(&path, &app.config.reader).is_none() || !has_extension(&path, IMAGE_TYPES) {
        return Err(forbidden());
    }
    tokio::task::spawn_blocking(move || {
        let file = files::open(&path).map_err(|_| forbidden())?;
        files::serve_opened(file, path, headers, PRIVATE, None, None)
    })
    .await
    .map_err(anyhow::Error::from)?
}

async fn source(
    Extension(app): Extension<App>,
    Route(id): Route<String>,
    headers: HeaderMap,
) -> Result<Response> {
    check_id(&id)?;
    let path = app
        .db(move |db| {
            db.query_row(
                "select source_path from reader_items where id=?",
                [id],
                |row| row.get::<_, String>(0).map(PathBuf::from),
            )
            .optional()?
            .ok_or_else(Error::missing)
        })
        .await?;
    if relative(&path, &app.config.reader).is_none() {
        return Err(forbidden());
    }
    tokio::task::spawn_blocking(move || {
        let file = files::open(&path).map_err(|_| Error::missing())?;
        let size = file.metadata().map_err(|_| Error::missing())?.len();
        if !(1..=MAX_SOURCE_BYTES).contains(&size) {
            return Err(Error::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "Reader source is outside the retained size limit",
            ));
        }
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("source");
        let disposition = format!("attachment; filename={name:?}");
        Ok(files::serve_opened(
            file,
            path,
            headers,
            PRIVATE,
            Some("text/plain; charset=utf-8"),
            None,
        )?
        .with_header("Content-Disposition", disposition)
        .with_header("Content-Security-Policy", "sandbox")
        .with_header("X-Content-Type-Options", "nosniff"))
    })
    .await
    .map_err(anyhow::Error::from)?
}
