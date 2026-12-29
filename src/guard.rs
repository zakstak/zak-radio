//! Admit requests before routing, using only the immediate peer to establish trust.
use crate::{
    api::{self, Error},
    config::Config,
};
use axum::{
    body::Body,
    extract::{ConnectInfo, Request, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, uri::Authority},
    middleware::Next,
    response::Response,
};
use http_body::{Frame, SizeHint};
use ipnet::Ipv6Net;
use laravel::http::IntoResponse;
use parking_lot::Mutex;
use std::{
    collections::HashMap,
    net::{IpAddr, SocketAddr},
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
    time::{Duration, Instant},
};

#[derive(Clone)]
pub struct Client {
    pub address: String,
    pub trusted: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Kind {
    Assets,
    Media,
    Read,
    Write,
    Events,
}
impl Kind {
    fn limits(self) -> (usize, usize) {
        match self {
            Self::Assets => (128, 16),
            Self::Read => (64, 8),
            Self::Media => (64, 4),
            Self::Write => (32, 2),
            Self::Events => (64, 16),
        }
    }
}

#[derive(Default)]
struct Active {
    total: usize,
    clients: HashMap<String, usize>,
}

struct Window {
    until: Instant,
    requests: usize,
}

#[derive(Default)]
pub struct Limits {
    windows: Mutex<HashMap<(String, &'static str), Window>>,
    active: Mutex<HashMap<Kind, Active>>,
}

struct Permit(Arc<Limits>, Kind, String);

impl Drop for Permit {
    fn drop(&mut self) {
        let mut counts = self.0.active.lock();
        let Some(active) = counts.get_mut(&self.1) else {
            return;
        };
        let Some(count) = active.clients.get_mut(&self.2) else {
            return;
        };
        active.total -= 1;
        *count -= 1;
        if *count == 0 {
            active.clients.remove(&self.2);
        }
    }
}

// Keep admission until the body completes or is dropped, including when
// the response has no length. Forward frame boundaries and size estimates.
struct Admitted {
    body: Body,
    _permit: Permit,
}

impl http_body::Body for Admitted {
    type Data = axum::body::Bytes;
    type Error = axum::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        Pin::new(&mut self.body).poll_frame(cx)
    }

    fn size_hint(&self) -> SizeHint {
        self.body.size_hint()
    }

    fn is_end_stream(&self) -> bool {
        self.body.is_end_stream()
    }
}

fn busy() -> Error {
    Error::new(StatusCode::TOO_MANY_REQUESTS, "request capacity reached").header("retry-after", 1)
}

impl Limits {
    fn admit(self: &Arc<Self>, address: &str, kind: Kind, path: &str) -> api::Result<Permit> {
        let (key, limit, seconds) = match (kind, path) {
            (Kind::Events, _) => ("events", 24, 60),
            (Kind::Write, "/api/tracks" | "/api/recordings/audio") => ("upload", 20, 3600),
            (Kind::Write, "/api/song-upload/keys") => ("keys", 20, 3600),
            (Kind::Write, "/api/stations") => ("stations", 20, 3600),
            (Kind::Write, "/api/reader/playback") => ("progress", 240, 60),
            (Kind::Write, "/api/reaction") => ("reaction", 120, 60),
            (Kind::Write, "/api/control") => ("control", 120, 60),
            (Kind::Write, _) => ("other", 120, 60),
            _ => ("", 0, 0),
        };
        if limit != 0 {
            let now = Instant::now();
            let mut windows = self.windows.lock();
            let id = (address.to_owned(), key);
            if windows.len() >= 4096 && !windows.contains_key(&id) {
                windows.retain(|_, w| w.until > now);
                if windows.len() >= 4096 {
                    return Err(busy());
                }
            }
            let reset = || Window {
                until: now + Duration::from_secs(seconds),
                requests: 0,
            };
            let window = windows.entry(id).or_insert_with(reset);
            if window.until <= now {
                *window = reset();
            }
            if window.requests >= limit {
                return Err(busy().header("retry-after", (window.until - now).as_secs() + 1));
            }
            window.requests += 1;
        }
        let mut counts = self.active.lock();
        let active = counts.entry(kind).or_default();
        let (total, each) = kind.limits();
        if active.total >= total || active.clients.get(address).copied().unwrap_or(0) >= each {
            return Err(busy());
        }
        active.total += 1;
        *active.clients.entry(address.to_owned()).or_default() += 1;
        Ok(Permit(self.clone(), kind, address.to_owned()))
    }
}

fn loopback(host: &str) -> bool {
    host.parse::<Authority>().is_ok_and(|a| {
        let name = a.host().trim_matches(['[', ']']);
        name.eq_ignore_ascii_case("localhost")
            || name.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
    })
}

fn allowed(list: &[String], value: &str, host: &str) -> bool {
    list.iter().any(|s| {
        if s.trim() == "loopback" {
            loopback(host)
        } else {
            !value.is_empty() && s.trim().eq_ignore_ascii_case(value)
        }
    })
}

fn single<'a>(headers: &'a HeaderMap, name: &str) -> api::Result<Option<&'a str>> {
    let mut values = headers.get_all(name).iter();
    let invalid = || Error::new(StatusCode::BAD_REQUEST, "invalid header");
    let value = values
        .next()
        .map(|s| s.to_str().map(str::trim))
        .transpose()
        .map_err(|_| invalid())?;
    if values.next().is_some() {
        return Err(invalid());
    }
    Ok(value)
}

fn inspect(config: &Config, peer: IpAddr, req: &Request) -> api::Result<(Client, Kind)> {
    let headers = req.headers();
    let trusted = config.proxies.iter().any(|ip| ip.contains(&peer));
    let direct = single(headers, "host")?.unwrap_or_default();
    let host = if trusted {
        single(headers, "x-forwarded-host")?
            .filter(|s| !s.is_empty())
            .unwrap_or(direct)
    } else {
        direct
    };
    if !allowed(&config.allowed_hosts, host, host) {
        return Err(Error::new(
            StatusCode::MISDIRECTED_REQUEST,
            "unrecognized request host",
        ));
    }
    if !(config.ingress.iter().any(|ip| ip.contains(&peer))
        || peer.is_loopback() && loopback(direct) && loopback(host))
    {
        return Err(Error::new(StatusCode::FORBIDDEN, "unauthorized ingress"));
    }
    let path = req.uri().path();
    let method = req.method();
    let read = matches!(*method, Method::GET | Method::HEAD);
    let site = single(headers, "sec-fetch-site")?
        .unwrap_or("")
        .to_ascii_lowercase();
    let reject_origin = || Error::new(StatusCode::FORBIDDEN, "cross-origin request forbidden");
    // Android Custom Tabs mark app launches cross-site. Admit only the
    // top-level Folio document, never API calls, frames or mutations.
    let folio_launch = method == Method::GET
        && path == "/recordings"
        && req.uri().query() == Some("folio=1")
        && single(headers, "sec-fetch-mode")? == Some("navigate")
        && single(headers, "sec-fetch-dest")? == Some("document");
    if matches!(site.as_str(), "cross-site" | "same-site")
        && !folio_launch
        // Yoto returns the PKCE code in the query of this SSO-protected GET.
        // Only the same-origin POST with the original ticket can redeem it.
        && !(method == Method::GET && path == "/recordings/yoto")
        && !(read && matches!(path, "/ai.json" | "/.well-known/ai.json" | "/live"))
    {
        return Err(reject_origin());
    }
    if !read && let Some(origin) = single(headers, "origin")? {
        let Some((scheme, authority)) = origin.split_once("://") else {
            return Err(reject_origin());
        };
        if !matches!(scheme, "http" | "https")
            || !host.eq_ignore_ascii_case(authority)
            || !allowed(&config.allowed_origins, origin, host)
        {
            return Err(reject_origin());
        }
    }
    let scoped = headers.get_all("authorization").iter().any(|h| {
        let mut parts = h.to_str().unwrap_or("").split_whitespace();
        parts
            .next()
            .is_some_and(|v| v.eq_ignore_ascii_case("bearer"))
            && parts
                .next()
                .is_some_and(|v| v.get(..4).is_some_and(|v| v.eq_ignore_ascii_case("zru_")))
    });
    if scoped
        && !api::is_upload(method, path)
        && !matches!(path, "/ai.json" | "/.well-known/ai.json")
    {
        return Err(Error::coded(
            StatusCode::FORBIDDEN,
            "insufficient_scope",
            "Upload keys only authorize adding songs.",
        ));
    }
    if method == Method::HEAD && path.starts_with("/api") {
        return Err(
            Error::new(StatusCode::METHOD_NOT_ALLOWED, "method not allowed").header("allow", "GET"),
        );
    }
    if read
        && let Some(range) = single(headers, "range")?
        && (range.len() > 200 || range.contains(','))
        && !(path == "/private-stream"
            || path.starts_with("/recording-preview/")
            || path.starts_with("/reader-media/")
            || path.starts_with("/media/") && path.ends_with("/audio"))
    {
        return Err(Error::new(
            StatusCode::RANGE_NOT_SATISFIABLE,
            "only one byte range is supported",
        ));
    }
    let kind = if !read {
        Kind::Write
    } else if path == "/api/station/events" {
        Kind::Events
    } else if matches!(
        path,
        "/" | "/reader" | "/reader/" | "/library" | "/library/"
    ) || path.starts_with("/static/")
    {
        Kind::Assets
    } else if [
        "/media/",
        "/private-stream",
        "/recording-preview/",
        "/reader-media/",
        "/reader-source/",
        "/reader-image/",
    ]
    .iter()
    .any(|prefix| path.starts_with(prefix))
    {
        Kind::Media
    } else {
        Kind::Read
    };
    let addr = if trusted {
        single(headers, "x-real-ip")?
            .and_then(|s| s.parse().ok())
            .unwrap_or(peer)
    } else {
        peer
    };
    let address = match addr.to_canonical() {
        IpAddr::V4(ip) => ip.to_string(),
        IpAddr::V6(ip) => Ipv6Net::new(ip, config.client_ipv6_prefix)
            .expect("validated prefix")
            .trunc()
            .to_string(),
    };
    Ok((Client { address, trusted }, kind))
}

pub async fn handle(
    State(app): State<crate::App>,
    ConnectInfo(remote): ConnectInfo<SocketAddr>,
    mut req: Request,
    next: Next,
) -> Response {
    let upload = api::is_upload(req.method(), req.uri().path());
    let admitted =
        inspect(&app.config, remote.ip().to_canonical(), &req).and_then(|(client, kind)| {
            let permit = app.limits.admit(&client.address, kind, req.uri().path())?;
            Ok((client, permit))
        });
    let mut response = match admitted {
        Err(err) => err.for_path(upload).into_response().into_http(),
        Ok(_) if req.method() == Method::OPTIONS => {
            StatusCode::NO_CONTENT.into_response().into_http()
        }
        Ok((client, permit)) => {
            req.extensions_mut().insert(client);
            next.run(req).await.map(|body| {
                Body::new(Admitted {
                    body,
                    _permit: permit,
                })
            })
        }
    };
    if upload {
        let status = response.status();
        let code = match status {
            StatusCode::PAYLOAD_TOO_LARGE => Some(("payload_too_large", "request body too large")),
            StatusCode::METHOD_NOT_ALLOWED => Some(("method_not_allowed", "method not allowed")),
            _ => None,
        };
        if let Some((code, message)) = code {
            let mut err = Error::coded(status, code, message);
            if let Some(allow) = response
                .headers()
                .get("allow")
                .and_then(|v| v.to_str().ok())
            {
                err = err.header("allow", allow);
            }
            response = err.into_response().into_http();
        }
    }
    let h = response.headers_mut();
    h.entry("cache-control")
        .or_insert(HeaderValue::from_static("no-store"));
    h.entry("content-security-policy")
        .or_insert(HeaderValue::from_static(concat!(
            "default-src 'self'; img-src 'self' data: blob:; media-src 'self' blob:; ",
            "connect-src 'self' https://services.home.zakstak.com; ",
            "script-src 'self' 'wasm-unsafe-eval'; style-src 'self' 'unsafe-inline'; ",
            "object-src 'none'; base-uri 'none'; frame-ancestors 'none'"
        )));
    h.insert("referrer-policy", HeaderValue::from_static("no-referrer"));
    h.insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );
    h.insert("x-frame-options", HeaderValue::from_static("DENY"));
    response
}
