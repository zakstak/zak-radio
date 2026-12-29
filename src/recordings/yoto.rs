//! Only the pinned, SSO-owned Dad playlist can enter this flow. Yoto grants
//! account-wide permissions, so no request accepts a card ID or a stream URL.
mod artwork;
mod remote;

use super::*;
use crate::Config;
use axum::http::header;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use parking_lot::Mutex;
use sha2::{Digest, Sha256};
use std::{sync::Arc, time::Instant};
use url::Url;

const LOGIN: &str = "https://login.yotoplay.com";
const API: &str = "https://api.yotoplay.com";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    playlist: String,
    client_id: String,
    origin: String,
}
#[derive(Clone, Default, Serialize, Deserialize, PartialEq)]
pub(super) struct Binding {
    card: Option<String>,
    applied: Option<String>,
    pending: Option<String>,
    // Omit empty fields so existing indexes still serialize identically.
    #[serde(default, skip_serializing_if = "artwork::Previews::empty")]
    previews: artwork::Previews,
    #[serde(default, skip_serializing_if = "artwork::Previews::empty")]
    pending_previews: artwork::Previews,
}
impl Binding {
    pub(super) fn cover(&self) -> Option<&str> {
        self.previews.cover.as_deref()
    }

    pub(super) fn icon(&self, id: &str) -> Option<&str> {
        self.previews.icons.get(id).map(String::as_str)
    }

    fn reconcile(&mut self, hash: String) {
        if self.pending.as_ref() == Some(&hash) {
            self.previews
                .merge(std::mem::take(&mut self.pending_previews));
        } else {
            // A read after a lost response confirmed the previous playlist.
            self.pending_previews = Default::default();
        }
        self.applied = Some(hash);
        self.pending = None;
    }

    pub(super) fn valid(&self) -> bool {
        self.card.as_deref().is_none_or(safe_id)
            && (self.applied.is_none() || self.card.is_some())
            && (self.applied.is_some() || self.pending.is_some())
            && (self.pending.is_some() || self.pending_previews.empty())
            && (self.applied.is_some() || self.previews.empty())
            && self
                .applied
                .iter()
                .chain(&self.pending)
                .all(|h| hex_id(h, 64))
    }
}
fn safe_id(s: &str) -> bool {
    (1..=128).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

struct Ticket {
    secret: String,
    revision: u64,
    until: Instant,
    stage: Stage,
}
enum Stage {
    Authorizing { state: String, verifier: String },
    Approved(String),
}

#[derive(Default)]
pub(crate) struct SyncState {
    settings: Option<Settings>,
    ticket: Arc<Mutex<Option<Ticket>>>,
}
impl SyncState {
    pub(crate) fn load(config: &Config, collection: &Collection) -> anyhow::Result<Self> {
        let path = config.root.join("recordings/yoto.json");
        if !path.try_exists()? {
            return Ok(Self::default());
        }
        let settings: Settings = serde_json::from_slice(&files::read(&path, 4096)?)
            .map_err(|_| anyhow::anyhow!("invalid Yoto configuration"))?;
        let origin = Url::parse(&settings.origin).ok();
        anyhow::ensure!(
            config.recording_lan.is_some()
                && safe_id(&settings.client_id)
                && settings.client_id.len() >= 8
                && config.allowed_origins.contains(&settings.origin)
                && origin.is_some_and(|u| u.scheme() == "https"
                    && u.origin().ascii_serialization() == settings.origin)
                && collection
                    .playlists
                    .iter()
                    .any(|p| p.id == settings.playlist)
                && collection
                    .playlists
                    .iter()
                    .all(|p| p.yoto.is_none() || p.id == settings.playlist),
            "Yoto requires the pinned Dad playlist, trusted HTTPS origin and LAN streaming"
        );
        Ok(Self {
            settings: Some(settings),
            ..Default::default()
        })
    }
    pub(super) fn status(&self, p: &Playlist) -> Option<&'static str> {
        self.settings
            .as_ref()
            .filter(|s| s.playlist == p.id && p.name == "Dad")?;
        Some(match &p.yoto {
            None => "create",
            Some(b) if b.pending.is_some() => "check",
            Some(_) => "update",
        })
    }
    fn issue(&self, revision: u64, stage: Stage) -> String {
        let secret = new_link();
        let expiry = Instant::now() + Duration::from_secs(600);
        *self.ticket.lock() = Some(Ticket {
            secret: secret.clone(),
            revision,
            until: expiry,
            stage,
        });
        let slot = Arc::downgrade(&self.ticket);
        tokio::spawn(async move {
            tokio::time::sleep_until(expiry.into()).await;
            if let Some(slot) = slot.upgrade() {
                let mut active = slot.lock();
                if active.as_ref().is_some_and(|t| t.until <= Instant::now()) {
                    *active = None;
                }
            }
        });
        secret
    }
    fn take(&self, secret: &str, revision: u64) -> Result<Stage> {
        let mut slot = self.ticket.lock();
        if slot.as_ref().is_some_and(|t| {
            t.secret == secret && t.revision == revision && Instant::now() < t.until
        }) {
            return Ok(slot.take().unwrap().stage);
        }
        Err(expired())
    }
}
fn expired() -> Error {
    Error::new(
        StatusCode::CONFLICT,
        "Sign in to Yoto again. The session expired or Dad changed.",
    )
}
fn invalid() -> Error {
    Error::new(StatusCode::BAD_REQUEST, "Invalid Yoto request.")
}
fn changed() -> Error {
    Error::new(
        StatusCode::CONFLICT,
        "Dad is missing or changed on Yoto. Check the playlist before syncing.",
    )
}
fn upstream() -> Error {
    Error::new(
        StatusCode::BAD_GATEWAY,
        "Couldn’t verify the Yoto response. Check Dad before retrying.",
    )
}
fn authorize<'a>(
    app: &'a App,
    owner: &str,
    headers: &HeaderMap,
    client: &Client,
) -> Result<(&'a Settings, Playlist)> {
    let s = app.yoto.settings.as_ref().ok_or_else(Error::missing)?;
    let p = app
        .recordings
        .load()
        .playlists
        .iter()
        .find(|p| p.id == s.playlist && p.owner == owner && p.name == "Dad")
        .cloned()
        .ok_or_else(Error::missing)?;
    // The playback allowlist can be a single player. Management uses the
    // trusted SSO owner on the private gateway, never the player’s address.
    if headers.get(header::ORIGIN).and_then(|h| h.to_str().ok()) != Some(&s.origin)
        || !client.trusted
        || !client
            .address
            .parse::<std::net::Ipv4Addr>()
            .is_ok_and(|ip| ip.is_private())
    {
        return Err(Error::new(
            StatusCode::FORBIDDEN,
            "Use the configured Zak Radio address on your home network.",
        ));
    }
    Ok((s, p))
}

pub(super) fn routes(route: &mut laravel::routing::Router) {
    route.post("/api/recordings/yoto/start", start);
    route.post("/api/recordings/yoto/return", finish);
    route
        .post("/api/recordings/yoto/sync", sync)
        .middleware(laravel::http::middleware::LimitUploads::megabytes(5))
        .middleware(laravel::http::middleware::Timeout::none());
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Start {
    id: String,
    revision: u64,
}
async fn start(
    Extension(app): Extension<App>,
    Owner(owner): Owner,
    Extension(client): Extension<Client>,
    headers: HeaderMap,
    Input(input): Input<Start>,
) -> Result<Response> {
    let (s, p) = authorize(&app, &owner, &headers, &client)?;
    if p.id != input.id || p.revision != input.revision {
        return Err(stale());
    }
    let state = new_link();
    let verifier = new_link();
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let url = Url::parse_with_params(
        &format!("{LOGIN}/authorize"),
        &[
            ("client_id", s.client_id.as_str()),
            ("audience", API),
            ("response_type", "code"),
            ("response_mode", "query"),
            ("redirect_uri", &format!("{}/recordings/yoto", s.origin)),
            (
                "scope",
                "user:content:manage user:content:view user:icons:manage",
            ),
            ("code_challenge_method", "S256"),
            ("code_challenge", &challenge),
            ("state", &state),
        ],
    )
    .map_err(|_| invalid())?;
    let secret = app
        .yoto
        .issue(p.revision, Stage::Authorizing { state, verifier });
    Ok(Json(json!({"url":url.as_str(),"ticket":secret})).into_response())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Return {
    ticket: String,
    state: String,
    code: String,
}
async fn finish(
    Extension(app): Extension<App>,
    Owner(owner): Owner,
    Extension(client): Extension<Client>,
    headers: HeaderMap,
    Input(input): Input<Return>,
) -> Result<Response> {
    let (s, p) = authorize(&app, &owner, &headers, &client)?;
    let Stage::Authorizing { state, verifier } = app.yoto.take(&input.ticket, p.revision)? else {
        return Err(expired());
    };
    if input.state != state || input.code.is_empty() || input.code.len() > 2048 {
        return Err(expired());
    }
    let token = remote::exchange(s, &input.code, &verifier).await?;
    let ticket = app.yoto.issue(p.revision, Stage::Approved(token));
    Ok(Json(json!({"ticket":ticket,"id":p.id,"revision":p.revision})).into_response())
}

async fn sync(
    Extension(app): Extension<App>,
    Owner(owner): Owner,
    Extension(client): Extension<Client>,
    req: Request,
) -> Result<Response> {
    let (s, p) = authorize(&app, &owner, req.headers(), &client)?;
    let (ticket, images) = tokio::time::timeout(Duration::from_secs(45), artwork::read(req, &p))
        .await
        .map_err(|_| invalid())??;
    if !app
        .recordings
        .load()
        .playlists
        .iter()
        .any(|i| i.id == p.id && i.revision == p.revision && i.yoto == p.yoto)
    {
        return Err(stale());
    }
    let Stage::Approved(token) = app.yoto.take(&ticket, p.revision)? else {
        return Err(expired());
    };
    let remote = remote::Yoto::new(token)?;
    let result = tokio::time::timeout(Duration::from_secs(90), remote.sync(&app, s, p, images))
        .await
        .map_err(|_| upstream())??;
    Ok(Json(json!({"result":result})).into_response())
}
