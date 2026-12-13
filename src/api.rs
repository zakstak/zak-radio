//! The wire contract shared by the browser and upload clients.
use axum::{
    body,
    extract::{FromRequest, Request},
    http::{HeaderMap, HeaderValue, StatusCode},
};
use laravel::http::{IntoResponse, Json, Response};
use serde::de::DeserializeOwned;
use serde_json::json;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug)]
pub struct Error {
    status: StatusCode,
    message: String,
    code: Option<String>,
    duplicate: Option<String>,
    headers: Option<Box<HeaderMap>>,
}

impl Error {
    pub fn new(status: StatusCode, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
            code: None,
            duplicate: None,
            headers: None,
        }
    }

    pub fn coded(status: StatusCode, code: &str, message: impl Into<String>) -> Self {
        Self {
            code: Some(code.into()),
            ..Self::new(status, message)
        }
    }

    pub fn duplicate(id: &str, title: &str) -> Self {
        Self {
            duplicate: Some(id.into()),
            ..Self::coded(
                StatusCode::CONFLICT,
                "duplicate_audio",
                format!("this audio file is already in the library as {title:?}"),
            )
        }
    }

    pub fn header(mut self, name: &'static str, value: impl ToString) -> Self {
        if let Ok(v) = HeaderValue::from_str(&value.to_string()) {
            self.headers.get_or_insert_default().insert(name, v);
        }
        self
    }

    pub fn for_path(mut self, upload: bool) -> Self {
        if upload && self.code.is_none() {
            self.code = Some(
                self.status
                    .canonical_reason()
                    .unwrap_or("error")
                    .to_ascii_lowercase()
                    .replace(' ', "_"),
            );
        }
        self
    }

    pub fn missing() -> Self {
        Self::new(StatusCode::NOT_FOUND, "not found")
    }
}

impl IntoResponse for Error {
    fn into_response(self) -> Response {
        let mut response = if let Some(code) = self.code {
            let mut data = json!({"error":{"code":code,"message":self.message}});
            if let Some(id) = self.duplicate {
                data["existing_track_id"] = id.into();
            }
            Json(data).with_status(self.status)
        } else {
            (self.status, self.message).into_response()
        };
        if let Some(headers) = self.headers {
            response.headers_mut().extend(*headers);
        }
        response
    }
}

impl From<anyhow::Error> for Error {
    fn from(e: anyhow::Error) -> Self {
        eprintln!("request failed: {e:#}");
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, "internal service error")
    }
}
impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        anyhow::Error::from(e).into()
    }
}

pub fn is_upload(method: &axum::http::Method, path: &str) -> bool {
    (path == "/api/tracks" && method == axum::http::Method::POST)
        || path == "/api/song-upload"
        || path.starts_with("/api/song-upload/")
}

pub struct Input<T>(pub T);

impl<T: DeserializeOwned> FromRequest<()> for Input<T> {
    type Rejection = axum::response::Response;

    async fn from_request(req: Request, _: &()) -> std::result::Result<Self, Self::Rejection> {
        let path = req.uri().path();
        let empty_ok = path == "/api/stations";
        let upload = is_upload(req.method(), path);
        let reject = |status, message| {
            Error::new(status, message)
                .for_path(upload)
                .into_response()
                .into_http()
        };
        if !req
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| {
                v.split(';')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .eq_ignore_ascii_case("application/json")
            })
        {
            return Err(reject(
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "Content-Type must be application/json",
            ));
        }
        let data = tokio::time::timeout(
            std::time::Duration::from_secs(15),
            body::to_bytes(req.into_body(), 64 * 1024),
        )
        .await
        .map_err(|_| reject(StatusCode::REQUEST_TIMEOUT, "request body timed out"))?
        .map_err(|_| reject(StatusCode::PAYLOAD_TOO_LARGE, "request body too large"))?;
        let raw = if empty_ok && data.iter().all(u8::is_ascii_whitespace) {
            b"{}".as_slice()
        } else {
            &data
        };
        if raw.trim_ascii_start().first() != Some(&b'{') {
            return Err(reject(StatusCode::BAD_REQUEST, "expected one JSON object"));
        }
        serde_json::from_slice(raw)
            .map(Self)
            .map_err(|_| reject(StatusCode::BAD_REQUEST, "invalid JSON"))
    }
}
