//! Listener uploads. Authentication and admission precede reading any song bytes.
pub(crate) mod form;
pub(crate) use keys::Owner;
mod keys;
mod storage;

use std::{panic, time::Duration};

use axum::{
    Extension,
    extract::Request,
    http::{HeaderMap, StatusCode},
};
use laravel::http::{IntoResponse, Json, Response};
use serde_json::json;
use symphonia::{
    core::{
        codecs::{CODEC_TYPE_MP3, CodecParameters, Decoder},
        formats::Packet,
    },
    default::codecs::MpaDecoder,
};
use tokio_util::sync::CancellationToken;

use crate::{
    App,
    api::{Error, Result},
    guard::Client,
    mp3,
};

pub(crate) const MAX_AUDIO_BYTES: usize = 32 << 20;
const MAX_LYRICS_BYTES: usize = 64 << 10;
const SCHEMA_URL: &str = "/api/song-upload/openapi.json";

pub fn routes(route: &mut laravel::routing::Router) {
    route.get("/ai.json", guide);
    route.get("/.well-known/ai.json", guide);
    route.get(SCHEMA_URL, schema);
    route.get("/api/song-upload", access);
    route.get("/api/song-upload/keys", keys::list);
    route.post("/api/song-upload/keys", keys::create);
    route.delete("/api/song-upload/keys/{id}", keys::revoke);
    route
        .post("/api/tracks", add_song)
        .middleware(laravel::http::middleware::LimitUploads::megabytes(33))
        .middleware(laravel::http::middleware::Timeout::none());
}

fn json_response(body: impl IntoResponse) -> Response {
    body.with_header("content-type", "application/json; charset=utf-8")
        .with_header("cache-control", "no-store")
}

async fn guide() -> Result<Response> {
    Ok(json_response(include_str!("upload/ai.json")))
}

async fn schema() -> Result<Response> {
    Ok(json_response(include_str!(
        "upload/song_upload_openapi.json"
    )))
}

async fn access(
    Extension(app): Extension<App>,
    Extension(client): Extension<Client>,
    headers: HeaderMap,
) -> Result<Response> {
    let access = keys::access(&app, &client, &headers).await?;
    Ok(json_response(Json(json!({
        "can_manage_keys": access.can_manage_keys,
        "schema_url": SCHEMA_URL,
        "enabled": !app.config.upload_identity_header.is_empty(),
        "can_upload": access.can_upload,
        "max_audio_bytes": MAX_AUDIO_BYTES,
        "max_lyrics_bytes": MAX_LYRICS_BYTES,
        "max_duration_seconds": mp3::MAX_DURATION_SECONDS,
    }))))
}

async fn add_song(
    Extension(app): Extension<App>,
    Extension(client): Extension<Client>,
    request: Request,
) -> Result<Response> {
    if !keys::access(&app, &client, request.headers())
        .await?
        .can_upload
    {
        return Err(Error::coded(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "Sign in or provide a valid upload API key.",
        )
        .header("www-authenticate", r#"Bearer realm="song-uploads""#));
    }
    let permit = app.upload.clone().try_acquire_owned().map_err(|_| {
        Error::coded(
            StatusCode::TOO_MANY_REQUESTS,
            "upload_busy",
            "Another song is being added. Try again shortly.",
        )
        .header("retry-after", 5)
    })?;
    let song = tokio::time::timeout(Duration::from_secs(120), form::read(request))
        .await
        .map_err(|_| form::invalid("read song form: timeout"))??;

    // The worker retains the permit if a client disconnects during decoding.
    // Keep the expensive decode and catalog rebuild off the station's DB worker.
    let cancel = CancellationToken::new();
    let _guard = cancel.clone().drop_guard();
    let worker = app.clone();
    let (permit, pending) = tokio::task::spawn_blocking(move || {
        let duration = validate(&song.audio, &cancel)?;
        storage::prepare(&worker, song, duration).map(|pending| (permit, pending))
    })
    .await
    .map_err(storage::unavailable)??;

    let state = app.clone();
    let track = app
        .db(move |_| {
            let _permit = permit;
            pending.publish(&state)
        })
        .await?;
    let location = format!("/media/{}/audio", track.id);
    Ok(json_response(Json(json!({"track": track})))
        .with_status(StatusCode::CREATED)
        .with_header("location", location))
}

pub(crate) fn validate(audio: &[u8], cancel: &CancellationToken) -> Result<f64> {
    panic::catch_unwind(|| decode(audio, cancel))
        .ok()
        .flatten()
        .ok_or_else(invalid_audio)
}

fn invalid_audio() -> Error {
    Error::coded(
        StatusCode::BAD_REQUEST,
        "invalid_audio",
        "audio must be a complete, playable MP3 (MPEG-1 or MPEG-2 Layer III), up to 20 minutes",
    )
}

fn decode(audio: &[u8], cancel: &CancellationToken) -> Option<f64> {
    // Reject oversize durations and incomplete tails before spending CPU on
    // decoding. Feed the exact frames to avoid demuxer resync or gapless trims.
    mp3::duration(audio)?;
    let mut decoder = MpaDecoder::try_new(
        CodecParameters::new().for_codec(CODEC_TYPE_MP3),
        &Default::default(),
    )
    .ok()?;
    let mut timestamp = 0;
    mp3::for_each_frame(audio, |frame, count| {
        if cancel.is_cancelled() {
            return None;
        }
        let packet = Packet::new_from_slice(0, timestamp, count as u64, frame);
        timestamp += count as u64;
        (decoder.decode(&packet).ok()?.frames() == count).then_some(())
    })
}

#[test]
fn rejects_a_corrupt_final_frame_even_with_valid_headers() {
    // Three silent 128 kbps MPEG-1 frames at 44.1 kHz.
    let mut frame = [0; 417];
    frame[..4].copy_from_slice(&[0xff, 0xfb, 0x90, 0]);
    let mut song = frame.repeat(3);
    let cancel = CancellationToken::new();
    let duration = decode(&song, &cancel).unwrap();
    song[2 * frame.len() + 4..].fill(0xfe);
    assert_eq!(mp3::duration(&song), Some(duration));
    assert_eq!(decode(&song, &cancel), None);
}
