use axum::{
    Extension,
    extract::{FromRequestParts, Path},
    http::{HeaderMap, StatusCode, header::AUTHORIZATION, request::Parts},
};
use chrono::Utc;
use laravel::http::{IntoResponse, Json, Response};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::json_response;
use crate::{
    App,
    api::{Error, Input, Result},
    digest,
    guard::Client,
};

const MAX_KEYS: i64 = 1_000;
const MAX_USER_KEYS: i64 = 5;
const SCOPE: &str = "songs:write";
const PREFIX: &str = "zru_";

fn storage_error(_: Error) -> Error {
    Error::coded(
        StatusCode::INTERNAL_SERVER_ERROR,
        "storage_unavailable",
        "Key storage is unavailable.",
    )
}

fn single_header<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    let mut values = headers.get_all(name).iter();
    let value = values.next()?;
    if values.next().is_some() {
        return None;
    }
    std::str::from_utf8(value.as_bytes()).ok().map(str::trim)
}

// An explicit Authorization header always takes precedence over proxy credentials,
// even when its token is malformed, revoked or expired.
fn identity<'a>(app: &App, client: &Client, headers: &'a HeaderMap) -> Option<&'a str> {
    let name = &app.config.upload_identity_header;
    if name.is_empty() || !client.trusted || headers.contains_key(AUTHORIZATION) {
        return None;
    }
    single_header(headers, name).filter(|user| {
        !user.is_empty() && user.len() <= 256 && !user.contains([',', '\r', '\n', '\0'])
    })
}

fn bearer(headers: &HeaderMap) -> Option<&str> {
    let mut fields = single_header(headers, AUTHORIZATION.as_str())?.split_whitespace();
    if !fields.next()?.eq_ignore_ascii_case("Bearer") {
        return None;
    }
    let token = fields.next()?;
    let secret = token.strip_prefix(PREFIX)?;
    (fields.next().is_none()
        && secret.len() == 64
        && secret
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
    .then_some(token)
}

#[derive(Default)]
pub(super) struct Access {
    pub can_manage_keys: bool,
    pub can_upload: bool,
}

pub(super) async fn access(app: &App, client: &Client, headers: &HeaderMap) -> Result<Access> {
    if identity(app, client, headers).is_some() {
        return Ok(Access {
            can_manage_keys: true,
            can_upload: true,
        });
    }
    let Some(token) = bearer(headers).filter(|_| !app.config.upload_identity_header.is_empty())
    else {
        return Ok(Access::default());
    };
    let hash = digest(token);
    let can_upload = app
        .db(move |db| {
            Ok(db.query_row(
                "select exists(select 1 from song_upload_keys where token_hash=? and expires_at>?)",
                params![hash, Utc::now().timestamp()],
                |row| row.get(0),
            )?)
        })
        .await
        .map_err(storage_error)?;
    Ok(Access {
        can_manage_keys: false,
        can_upload,
    })
}

// Key management requires a trusted sign-in before the body is read. Handlers
// only receive the owner hash, including when they query another user's key ID.
pub(super) struct Owner(String);

impl FromRequestParts<()> for Owner {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, _: &()) -> std::result::Result<Self, Response> {
        let app = parts.extensions.get::<App>();
        let client = parts.extensions.get::<Client>();
        app.zip(client)
            .and_then(|(app, client)| identity(app, client, &parts.headers))
            .map(|user| Self(digest(user)))
            .ok_or_else(|| {
                Error::coded(
                    StatusCode::UNAUTHORIZED,
                    "sign_in_required",
                    "Sign in to create, list, or revoke upload keys.",
                )
                .into_response()
            })
    }
}

#[derive(Serialize)]
struct Key {
    id: String,
    name: String,
    scope: &'static str,
    created_at: i64,
    expires_at: i64,
}

pub(super) async fn list(Extension(app): Extension<App>, Owner(owner): Owner) -> Result<Response> {
    let keys = app
        .db(move |db| {
            let mut query = db.prepare(
                "select id,name,created_at,expires_at from song_upload_keys
             where owner_hash=? and expires_at>? order by created_at desc,id",
            )?;
            let rows = query.query_map(params![owner, Utc::now().timestamp()], |row| {
                Ok(Key {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    scope: SCOPE,
                    created_at: row.get(2)?,
                    expires_at: row.get(3)?,
                })
            })?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
        .map_err(storage_error)?;
    Ok(json_response(Json(
        json!({"keys": keys, "max_keys": MAX_USER_KEYS}),
    )))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CreateKey {
    name: Option<String>,
    expires_in_days: Option<i64>,
}

pub(super) async fn create(
    Extension(app): Extension<App>,
    Owner(owner): Owner,
    Input(request): Input<CreateKey>,
) -> Result<Response> {
    let days = request.expires_in_days.unwrap_or(30);
    let name = request.name.as_deref().unwrap_or_default().trim();
    if name.is_empty()
        || name.chars().count() > 80
        || name.contains(char::is_control)
        || !(1..=90).contains(&days)
    {
        return Err(Error::coded(
            StatusCode::BAD_REQUEST,
            "invalid_key_request",
            "Use a name of 1–80 characters and an expiry of 1–90 days.",
        ));
    }
    let name = name.to_owned();
    let created = app
        .db(move |db| {
            let tx = db.transaction()?;
            let now = Utc::now().timestamp();
            tx.execute("delete from song_upload_keys where expires_at<=?", [now])?;
            let (total, own): (i64, i64) = tx.query_row(
                "select count(*), coalesce(sum(owner_hash=?),0) from song_upload_keys",
                [&owner],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
            if total >= MAX_KEYS || own >= MAX_USER_KEYS {
                return Ok(None);
            }
            let token = format!("{PREFIX}{}", hex::encode(rand::random::<[u8; 32]>()));
            let key = Key {
                id: hex::encode(rand::random::<[u8; 16]>()),
                name,
                scope: SCOPE,
                created_at: now,
                expires_at: now + days * 86_400,
            };
            tx.execute(
                "insert into song_upload_keys(id,token_hash,owner_hash,name,created_at,expires_at)
             values(?,?,?,?,?,?)",
                params![
                    key.id,
                    digest(&token),
                    owner,
                    key.name,
                    key.created_at,
                    key.expires_at
                ],
            )?;
            tx.commit()?;
            Ok(Some((key, token)))
        })
        .await
        .map_err(storage_error)?;
    let (key, token) = created.ok_or_else(|| {
        Error::coded(
            StatusCode::TOO_MANY_REQUESTS,
            "key_limit",
            "upload key limit reached; revoke an existing key before creating another",
        )
    })?;
    Ok(json_response(Json(json!({"key": key, "token": token}))).with_status(StatusCode::CREATED))
}

pub(super) async fn revoke(
    Extension(app): Extension<App>,
    Owner(owner): Owner,
    Path(id): Path<String>,
) -> Result<Response> {
    let missing = || {
        Error::coded(
            StatusCode::NOT_FOUND,
            "key_not_found",
            "Upload key not found.",
        )
    };
    if id.len() != 32 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(missing());
    }
    let revoked = app
        .db(move |db| {
            let count = db.execute(
                "delete from song_upload_keys where id=? and owner_hash=?",
                [&id, &owner],
            )?;
            Ok((count != 0).then_some(id))
        })
        .await
        .map_err(storage_error)?
        .ok_or_else(missing)?;
    Ok(json_response(Json(json!({"revoked": true, "id": revoked}))))
}
