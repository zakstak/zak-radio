use crate::{
    App, RELEASE,
    api::{Error, Result},
    digest, files, health,
};
use axum::{
    Extension,
    extract::{Path as Param, Query},
    http::{HeaderMap, Method, StatusCode, Uri},
};
use laravel::{
    http::{IntoResponse, Json, Response},
    routing::Router,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::Path;

pub fn web(route: &mut Router) {
    route.get("/", shell);
    route.get("/reader", shell);
    route.get("/library", shell);
    route.get("/recordings", shell);
    route.get("/recordings/yoto", shell);
    route.get("/offline.js", offline);
    route.get("/static/{*file}", asset);
    route.get("/health", health::health);
    route.get("/live", async || {
        Json(json!({"ok":true,"runtime":"rust","release":RELEASE}))
    });
    route.get("/api", async || {
        Json(json!({"name":"Zak Radio Station API","version":4,"runtime":"rust","release":RELEASE}))
    });
    route.get("/api/reader", async || {
        Json(json!({"name":"Zak Reader API","version":3,"runtime":"rust","release":RELEASE}))
    });
    route.get("/media/{id}/{kind}", media);
    route.get("/api/track/{id}", text);
    route.fallback(missing);
}

// A release changes the worker script even when only the Wasm or CSS changed.
// The browser then installs a matching, complete shell for offline launches.
async fn offline() -> Response {
    format!("// Zak Radio {RELEASE}\n{}", include_str!("offline.js"))
        .with_header("content-type", "text/javascript; charset=utf-8")
        .with_header("cache-control", "no-cache")
}

async fn shell(Extension(app): Extension<App>) -> Result<Response> {
    files::serve(
        app.config.assets.join("index.html"),
        HeaderMap::new(),
        "no-store",
        Some("text/html; charset=utf-8"),
        None,
    )
    .await
}

async fn missing(app: Extension<App>, uri: Uri, method: Method) -> Result<Response> {
    if !matches!(method, Method::GET | Method::HEAD)
        || [
            "/api",
            "/media/",
            "/listen",
            "/recording-preview",
            "/reader-media/",
            "/reader-image/",
            "/reader-source/",
            "/static/",
        ]
        .iter()
        .any(|p| uri.path().starts_with(p))
    {
        return Err(Error::missing());
    }
    let status = if matches!(uri.path(), "/reader/" | "/library/" | "/recordings/") {
        200
    } else {
        404
    };
    Ok(shell(app).await?.with_status(status))
}

// Only the two generated bindings have precompressed variants. Always serve
// byte ranges in the identity representation.
fn encoding(headers: &HeaderMap) -> Option<(&'static str, &'static str)> {
    if headers.contains_key("range") {
        return None;
    }
    let mut best = None;
    let mut quality = 0.;
    for item in headers
        .get_all("accept-encoding")
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
    {
        let mut parts = item.split(';').map(str::trim);
        let variant = match parts.next()?.to_ascii_lowercase().as_str() {
            "br" => ("br", "br"),
            "gzip" => ("gzip", "gz"),
            _ => continue,
        };
        let q = match parts.next() {
            None => 1.,
            Some(param) => param
                .strip_prefix("q=")
                .and_then(|v| v.parse::<f32>().ok())
                .unwrap_or_default(),
        };
        if q > 0. && q <= 1. && (q > quality || q == quality && variant.0 == "br") {
            quality = q;
            best = Some(variant);
        }
    }
    best
}

async fn asset(
    Extension(app): Extension<App>,
    Param(path): Param<String>,
    headers: HeaderMap,
) -> Result<Response> {
    if !files::relative(Path::new(&path)) || path.split('/').any(|p| p.starts_with('.')) {
        return Err(Error::missing());
    }
    let mime = match path.as_str() {
        "wasm/radio.js" => Some("text/javascript; charset=utf-8"),
        "wasm/radio_bg.wasm" => Some("application/wasm"),
        _ => None,
    };
    let compressed = mime.and_then(|_| encoding(&headers));
    let asset = match compressed {
        Some((_, extension)) => format!("{path}.{extension}"),
        None => path,
    };
    let mut response = files::serve(
        app.config.assets.join(asset),
        headers,
        "no-cache",
        mime,
        None,
    )
    .await?;
    if mime.is_some() {
        response = response.with_header("vary", "Accept-Encoding");
    }
    if let Some((coding, _)) = compressed {
        response = response.with_header("content-encoding", coding);
    }
    Ok(response)
}

async fn media(
    Extension(app): Extension<App>,
    Param((id, kind)): Param<(String, String)>,
    headers: HeaderMap,
) -> Result<Response> {
    let (path, sum) = {
        let catalog = app.catalog.load();
        let track = catalog.get(&id).ok_or_else(Error::missing)?;
        match kind.as_str() {
            "audio" => (track.audio.clone(), track.audio_sha256.clone()),
            "cover" => (
                track.cover.clone().ok_or_else(Error::missing)?,
                track.cover_sha256.clone(),
            ),
            _ => return Err(Error::missing()),
        }
    };
    files::serve(path, headers, "private, max-age=86400", None, Some(sum)).await
}

#[derive(Deserialize)]
struct TextQuery {
    #[serde(default)]
    kind: String,
}

async fn text(
    Extension(app): Extension<App>,
    Param(id): Param<String>,
    Query(query): Query<TextQuery>,
) -> Result<Response> {
    let catalog = app.catalog.load_full();
    let track = catalog.get(&id).ok_or_else(Error::missing)?;
    let data = match query.kind.as_str() {
        "" | "lyrics" => json!({"id":id,"lyrics":track.text}),
        "prompt" => json!({"id":id,"prompt":track.prompt}),
        "timed_lyrics" => {
            let timing = if let Some(path) = track.timing.clone() {
                let raw = tokio::task::spawn_blocking(move || files::read(&path, 2 << 20))
                    .await
                    .map_err(anyhow::Error::from)??;
                if digest(&raw) != track.lyrics_timing_sha256 {
                    return Err(anyhow::anyhow!("timed lyrics changed").into());
                }
                serde_json::from_slice(&raw).map_err(anyhow::Error::from)?
            } else {
                Value::Null
            };
            json!({"id":id,"timed_lyrics":timing})
        }
        _ => return Err(Error::new(StatusCode::BAD_REQUEST, "unsupported text kind")),
    };
    Ok(Json(data).into_response())
}
