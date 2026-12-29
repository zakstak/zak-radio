//! Private, on-demand audio has no station, catalog or song-upload API.
mod storage;
pub(crate) mod yoto;

use crate::{
    App,
    api::{Error, Input, Result},
    digest, files,
    guard::Client,
    upload::{self, Owner},
};
use axum::{
    Extension,
    extract::{Path, Request},
    http::{HeaderMap, StatusCode},
};
use laravel::http::{IntoResponse, Json, Response};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::HashMap, time::Duration};
use tokio_util::sync::CancellationToken;

const MAX_TRACKS: usize = 100;
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Collection {
    playlists: Vec<Playlist>,
}
#[derive(Clone, Serialize, Deserialize)]
struct Playlist {
    owner: String,
    id: String,
    name: String,
    revision: u64,
    tracks: Vec<Recording>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    yoto: Option<yoto::Binding>,
}
#[derive(Clone, Serialize, Deserialize)]
struct Recording {
    id: String,
    title: String,
    request: String,
    link: String,
    sha: String,
    bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    seconds: Option<u32>,
}

pub fn routes(route: &mut laravel::routing::Router) {
    yoto::routes(route);
    route.get("/api/recordings", list);
    route.patch("/api/recordings", edit);
    route
        .post("/api/recordings/audio", add)
        .middleware(laravel::http::middleware::LimitUploads::megabytes(33))
        .middleware(laravel::http::middleware::Timeout::none());
    route.get("/recording-preview/{id}", preview);
    route.get("/private-stream", stream);
}

fn hex_id(value: &str, n: usize) -> bool {
    value.len() == n
        && value
            .bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}
fn title(s: &str) -> bool {
    !s.trim().is_empty()
        && s.chars().count() <= 120
        && !s.contains(char::is_control)
        && !s.contains(['\u{2028}', '\u{2029}'])
}
fn new_link() -> String {
    hex::encode(rand::random::<[u8; 32]>())
}
fn unavailable<T>(_: T) -> Error {
    Error::new(
        StatusCode::INTERNAL_SERVER_ERROR,
        "Recording storage unavailable. Try again.",
    )
}
fn stale() -> Error {
    Error::new(
        StatusCode::CONFLICT,
        "Playlist changed. Reload before editing again.",
    )
}
fn permit(app: &App) -> Result<tokio::sync::OwnedSemaphorePermit> {
    app.upload.clone().try_acquire_owned().map_err(|_| {
        Error::new(
            StatusCode::TOO_MANY_REQUESTS,
            "Another upload is in progress. Try again shortly.",
        )
        .header("retry-after", 5)
    })
}
impl Playlist {
    fn view(&self, app: &App) -> Value {
        let tracks: Vec<_> = self
            .tracks
            .iter()
            .map(|t| {
                json!({
                    "id":t.id,"title":t.title,"seconds":t.seconds,
                    "icon":self.yoto.as_ref().and_then(|b| b.icon(&t.id)),
                    "path":app.config.recording_lan.map(|_|format!("/listen/{}.mp3",t.link))
                })
            })
            .collect();
        json!({"id":self.id,"name":self.name,"revision":self.revision,"tracks":tracks,
            "cover":self.yoto.as_ref().and_then(yoto::Binding::cover),
            "yoto":app.yoto.status(self)})
    }
}
async fn list(Extension(app): Extension<App>, Owner(owner): Owner) -> Response {
    let lists: Vec<_> = app
        .recordings
        .load()
        .playlists
        .iter()
        .filter(|p| p.owner == owner)
        .map(|p| p.view(&app))
        .collect();
    Json(json!({"playlists":lists})).into_response()
}

async fn add(
    Extension(app): Extension<App>,
    Owner(owner): Owner,
    request: Request,
) -> Result<Response> {
    let permit = permit(&app)?;
    let mut fields = tokio::time::timeout(
        Duration::from_secs(120),
        upload::form::fields(request, true),
    )
    .await
    .map_err(|_| Error::new(StatusCode::REQUEST_TIMEOUT, "Upload timed out."))??;
    let audio = fields.remove("audio").unwrap_or_default();
    let field = |name: &str| {
        fields
            .get(name)
            .and_then(|v| std::str::from_utf8(v).ok())
            .unwrap_or("")
            .trim()
            .to_owned()
    };
    let (playlist, key, name, label) = (
        field("playlist"),
        field("request"),
        field("name"),
        field("title"),
    );
    let revision = field("revision").parse::<u64>().map_err(|_| stale())?;
    if !hex_id(&playlist, 32) || !hex_id(&key, 32) || !title(&name) || !title(&label) {
        return Err(Error::new(
            StatusCode::BAD_REQUEST,
            "Check playlist, request and titles.",
        ));
    }
    // Retries after a lost response return the committed entry, without
    // appending twice or undoing later changes (including link revocation).

    let cancel = CancellationToken::new();
    let _guard = cancel.clone().drop_guard();
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let mut data = (*app.recordings.load_full()).clone();
        let sha = digest(&audio);
        if app
            .catalog
            .load()
            .tracks
            .iter()
            .any(|s| s.audio_sha256 == sha)
        {
            return Err(Error::new(
                StatusCode::CONFLICT,
                "This file is already in the music library.",
            ));
        }
        let p = if let Some(p) = data.playlists.iter_mut().find(|p| p.id == playlist) {
            if p.owner != owner {
                return Err(Error::missing());
            }
            if let Some(t) = p.tracks.iter().find(|t| t.request == key) {
                if t.sha != sha {
                    return Err(stale());
                }
                return Ok(Json(p.view(&app)).into_response());
            }
            p
        } else {
            data.playlists.push(Playlist {
                owner,
                id: playlist,
                name,
                revision: 0,
                tracks: vec![],
                yoto: None,
            });
            data.playlists.last_mut().unwrap()
        };
        if p.revision != revision {
            return Err(stale());
        }
        if p.tracks.len() >= MAX_TRACKS {
            return Err(Error::new(
                StatusCode::CONFLICT,
                "A playlist holds up to 100 recordings.",
            ));
        }
        let duration = upload::validate(&audio, &cancel)?;
        let id = format!("r:{}", hex::encode(rand::random::<[u8; 16]>()));
        p.tracks.push(Recording {
            request: key,
            id: id.clone(),
            title: label,
            link: new_link(),
            sha,
            bytes: audio.len() as u64,
            seconds: Some(duration.round().max(1.) as u32),
        });
        p.revision += 1;
        let result = p.view(&app);
        data.publish(&app, Some((&id, &audio)))?;
        Ok(Json(result).with_status(StatusCode::CREATED))
    })
    .await
    .map_err(unavailable)?
}

#[derive(Deserialize)]
struct Edit {
    id: String,
    revision: u64,
    name: String,
    tracks: Vec<Label>,
    rotate: Option<String>,
}
#[derive(Deserialize)]
struct Label {
    id: String,
    title: String,
}

async fn edit(
    Extension(app): Extension<App>,
    Owner(owner): Owner,
    Input(edit): Input<Edit>,
) -> Result<Response> {
    let permit = permit(&app)?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let mut data = (*app.recordings.load_full()).clone();
        let p = data
            .playlists
            .iter_mut()
            .find(|p| p.id == edit.id && p.owner == owner)
            .ok_or_else(Error::missing)?;
        if p.revision != edit.revision {
            return Err(stale());
        }
        let invalid = || {
            Error::new(
                StatusCode::BAD_REQUEST,
                "Use each recording once and give every item a title.",
            )
        };
        let mut tracks: HashMap<_, _> = p.tracks.drain(..).map(|t| (t.id.clone(), t)).collect();
        if !title(&edit.name)
            || edit.tracks.len() != tracks.len()
            || edit
                .rotate
                .as_ref()
                .is_some_and(|id| !tracks.contains_key(id))
        {
            return Err(invalid());
        }
        for item in edit.tracks {
            let mut t = tracks.remove(&item.id).ok_or_else(invalid)?;
            if !title(&item.title) {
                return Err(invalid());
            }
            t.title = item.title.trim().into();
            if Some(&t.id) == edit.rotate.as_ref() {
                t.link = new_link();
            }
            p.tracks.push(t);
        }
        p.name = edit.name.trim().into();
        p.revision += 1;
        let result = p.view(&app);
        data.publish(&app, None)?;
        Ok(Json(result).into_response())
    })
    .await
    .map_err(unavailable)?
}

async fn preview(
    Extension(app): Extension<App>,
    Owner(owner): Owner,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Response> {
    let data = app.recordings.load_full();
    let t = data
        .playlists
        .iter()
        .filter(|p| p.owner == owner)
        .flat_map(|p| &p.tracks)
        .find(|t| t.id == id)
        .ok_or_else(Error::missing)?;
    play(&app, t, headers).await
}

// The gateway drops the original URL before forwarding. Only the dedicated
// LAN location sets this header, never the SSO or agent locations.
async fn stream(
    Extension(app): Extension<App>,
    Extension(client): Extension<Client>,
    headers: HeaderMap,
) -> Result<Response> {
    let single = |name: &str| {
        let mut values = headers.get_all(name).iter();
        let first = values.next()?.to_str().ok()?;
        values.next().is_none().then_some(first)
    };
    let ip = single("x-real-ip")
        .and_then(|s| s.parse::<std::net::Ipv4Addr>().ok())
        .ok_or_else(Error::missing)?;
    if !client.trusted
        || !app
            .config
            .recording_lan
            .is_some_and(|net| net.contains(&ip))
    {
        return Err(Error::missing());
    }
    let key = single("x-radio-link")
        .filter(|s| hex_id(s, 64))
        .ok_or_else(Error::missing)?;
    let data = app.recordings.load_full();
    let t = data
        .playlists
        .iter()
        .flat_map(|p| &p.tracks)
        .find(|t| t.link == key)
        .ok_or_else(Error::missing)?;
    play(&app, t, headers).await
}
async fn play(app: &App, t: &Recording, headers: HeaderMap) -> Result<Response> {
    files::serve(
        t.path(&app.config),
        headers,
        "private, no-store",
        Some("audio/mpeg"),
        Some(t.sha.clone()),
    )
    .await
}
