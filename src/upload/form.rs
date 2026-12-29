use std::collections::HashMap;

use axum::{
    extract::{DefaultBodyLimit, FromRequest, Multipart, Request, multipart::MultipartError},
    http::{HeaderValue, StatusCode, header},
};

use super::{MAX_AUDIO_BYTES, MAX_LYRICS_BYTES};
use crate::api::{Error, Result};

const MAX_REQUEST_BYTES: usize = MAX_AUDIO_BYTES + MAX_LYRICS_BYTES + (16 << 10);

pub(super) struct Song {
    pub title: String,
    pub artist: String,
    pub lyrics: String,
    pub audio: Vec<u8>,
}

pub(super) fn invalid(message: impl Into<String>) -> Error {
    Error::coded(StatusCode::BAD_REQUEST, "invalid_request", message)
}

fn too_large() -> Error {
    Error::coded(
        StatusCode::PAYLOAD_TOO_LARGE,
        "payload_too_large",
        "http: request body too large",
    )
}

fn read_error(error: MultipartError) -> Error {
    if error.status() == StatusCode::PAYLOAD_TOO_LARGE {
        too_large()
    } else {
        invalid(format!("read upload form: {}", error.body_text()))
    }
}

fn has_type(value: Option<&HeaderValue>, expected: &[u8]) -> bool {
    value
        .and_then(|v| v.as_bytes().split(|&b| b == b';').next())
        .is_some_and(|kind| kind.trim_ascii().eq_ignore_ascii_case(expected))
}

pub(crate) async fn fields(
    mut request: Request,
    recording: bool,
) -> Result<HashMap<String, Vec<u8>>> {
    let headers = request.headers();
    if !has_type(headers.get(header::CONTENT_TYPE), b"multipart/form-data") {
        return Err(invalid("choose an MP3 file and submit the upload form"));
    }
    if headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok()?.parse::<u64>().ok())
        .is_some_and(|len| len > MAX_REQUEST_BYTES as u64)
    {
        return Err(too_large());
    }
    DefaultBodyLimit::max(MAX_REQUEST_BYTES).apply(&mut request);
    let mut form = Multipart::from_request(request, &())
        .await
        .map_err(|_| invalid("the upload form is incomplete"))?;
    let mut fields = HashMap::new();
    while let Some(mut field) = form.next_field().await.map_err(read_error)? {
        if !has_type(
            field.headers().get(header::CONTENT_DISPOSITION),
            b"form-data",
        ) {
            return Err(invalid("the upload form contains an unsupported field"));
        }
        let name = field.name().unwrap_or_default().to_owned();
        if fields.contains_key(&name) {
            return Err(invalid(format!("only one {name} field is allowed")));
        }
        let file = field.file_name().unwrap_or_default();
        let limit = match (recording, name.as_str()) {
            (_, "title")
            | (false, "artist")
            | (true, "name" | "playlist" | "request" | "revision") => {
                if !file.is_empty() {
                    return Err(invalid("metadata must be text"));
                }
                512
            }
            (false, "lyrics") => MAX_LYRICS_BYTES,
            (_, "audio") => {
                if !file.to_ascii_lowercase().ends_with(".mp3") {
                    return Err(invalid("audio must be an MP3 file ending in .mp3"));
                }
                MAX_AUDIO_BYTES
            }
            _ => return Err(invalid("the upload form contains an unsupported field")),
        };
        let mut data = Vec::new();
        while let Some(chunk) = field.chunk().await.map_err(read_error)? {
            if data.len() + chunk.len() > limit {
                return Err(too_large());
            }
            data.extend_from_slice(&chunk);
        }
        fields.insert(name, data);
    }

    Ok(fields)
}

pub(super) async fn read(request: Request) -> Result<Song> {
    let mut fields = fields(request, false).await?;
    let text = |name: &str| {
        std::str::from_utf8(fields.get(name).map_or(&[], Vec::as_slice))
            .ok()
            .map(str::trim)
    };
    let one_line = |name| {
        text(name)
            .filter(|s| !s.is_empty() && s.chars().count() <= 120 && !s.contains(char::is_control))
            .map(str::to_owned)
            .ok_or_else(|| {
                invalid(format!(
                    "{name} is required and must contain 1–120 characters on one line"
                ))
            })
    };
    let title = one_line("title")?;
    let artist = one_line("artist")?;
    let lyrics = text("lyrics")
        .filter(|s| {
            !s.chars()
                .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\r' | '\t'))
        })
        .ok_or_else(|| invalid("lyrics must be UTF-8 text without control characters"))?
        .to_owned();
    let audio = fields
        .remove("audio")
        .filter(|data| !data.is_empty())
        .ok_or_else(|| invalid("choose a nonempty MP3 file, up to 32 MiB"))?;
    Ok(Song {
        title,
        artist,
        lyrics,
        audio,
    })
}
