use std::collections::HashSet;

use axum::{Extension, extract::Path};
use laravel::http::{IntoResponse, Json, Response};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::json;
use subtle::ConstantTimeEq;

use super::{
    Error, Result, Session, Station, StatusCode, invalid, lower_hex, missing, program::Definition,
    store::List, unavailable, valid_private_id, with_session,
};
use crate::{App, api::Input, digest, guard::Client};

const CAPACITY: &str = "temporary station capacity reached";

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Create {
    track_id: String,
    idempotency_key: String,
    owner_token: String,
    name: String,
    source_type: String,
    filter_mode: String,
    filter_query: String,
    random_mode: String,
    track_ids: Vec<String>,
    skip_disliked: bool,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Update {
    owner_token: String,
    name: Option<String>,
    source_type: Option<String>,
    filter_mode: Option<String>,
    filter_query: Option<String>,
    random_mode: Option<String>,
    skip_disliked: Option<bool>,
    track_ids: Option<Vec<String>>,
    add_track_id: String,
    remove_track_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Delete {
    #[serde(default)]
    owner_token: String,
}

#[derive(Serialize)]
struct Created {
    station_id: String,
    owner_token: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    expires_at: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    station: Option<Definition>,
}

impl Definition {
    fn apply(&mut self, edit: Update) {
        if let Some(value) = edit.name {
            self.name = value;
        }
        if let Some(value) = edit.source_type {
            self.source_type = value;
        }
        if let Some(value) = edit.filter_mode {
            self.filter_mode = value;
        }
        if let Some(value) = edit.filter_query {
            self.filter_query = value;
        }
        if let Some(value) = edit.random_mode {
            self.random_mode = value;
        }
        if let Some(value) = edit.skip_disliked {
            self.skip_disliked = value;
        }
        if let Some(value) = edit.track_ids {
            self.track_ids = value;
        }
        if !edit.add_track_id.is_empty() {
            self.source_type = "list".into();
            self.track_ids.push(edit.add_track_id);
        }
        if !edit.remove_track_id.is_empty() {
            self.track_ids.retain(|id| *id != edit.remove_track_id);
        }
    }

    fn validate(&mut self, session: &Session<'_>) -> Result<()> {
        self.name = self.name.trim().into();
        self.filter_query = self.filter_query.trim().into();
        if self.name.is_empty() || self.name.len() > 80 || self.name.contains('\0') {
            return Err(invalid("station name must be 1 to 80 characters"));
        }
        if !matches!(self.source_type.as_str(), "list" | "filter") {
            return Err(invalid("source_type must be filter or list"));
        }
        if self.random_mode.is_empty() {
            self.random_mode = "deck".into();
        }
        if !matches!(self.random_mode.as_str(), "deck" | "true_random") {
            return Err(invalid("random_mode must be true_random or deck"));
        }
        if self.source_type == "list" {
            self.filter_mode = "all".into();
            self.filter_query.clear();
            if self
                .track_ids
                .iter()
                .any(|id| !session.catalog.index.contains_key(id))
            {
                return Err(invalid("unknown station track"));
            }
            let mut seen = HashSet::new();
            self.track_ids
                .retain(|id| seen.insert(session.catalog.index[id]));
            if self.track_ids.len() > 5000 {
                return Err(invalid("station track list is too large"));
            }
        } else {
            if self.filter_mode.is_empty() {
                self.filter_mode = "all".into();
            }
            if !matches!(
                self.filter_mode.as_str(),
                "all" | "liked" | "covers" | "recent"
            ) {
                return Err(invalid("unsupported station filter"));
            }
            if self.filter_query.len() > 160 || self.filter_query.contains('\0') {
                return Err(invalid("station search is too long"));
            }
            self.track_ids.clear();
        }
        Ok(())
    }

    fn write(&self, tx: &Transaction<'_>) -> rusqlite::Result<()> {
        tx.execute(
            "insert into station_definitions(station_id, name, source_type, filter_mode,
                filter_query, random_mode, skip_disliked, created_at, updated_at)
             values (?,?,?,?,?,?,?,?,?)
             on conflict(station_id) do update set name=excluded.name, source_type=excluded.source_type,
                filter_mode=excluded.filter_mode, filter_query=excluded.filter_query,
                random_mode=excluded.random_mode, skip_disliked=excluded.skip_disliked,
                updated_at=excluded.updated_at",
            params![self.station_id, self.name, self.source_type, self.filter_mode, self.filter_query,
                self.random_mode, self.skip_disliked, self.created_at, self.updated_at],
        )?;
        List::Tracks.replace(tx, &self.station_id, &self.track_ids)
    }
}

fn check_capacity(db: &Connection, creator: &str, now: f64) -> Result<()> {
    // Saved stations count toward both quotas but never free a slot on a timer.
    for (scope, limit, bucket) in [("service", 100, None), ("creator", 5, Some(creator))] {
        let (count, earliest): (usize, Option<f64>) = db.query_row(
            "select count(*), min(case when d.station_id is null then s.expires_at end)
             from stations s left join station_definitions d on d.station_id=s.id
             where kind='temporary' and (?1 is null or creator_bucket=?1)",
            [bucket],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if count >= limit {
            let status = StatusCode::TOO_MANY_REQUESTS;
            let err = match earliest {
                Some(time) => Error::new(status, CAPACITY)
                    .header("retry-after", (time - now).ceil().max(1.0) as u64),
                None => Error::new(status, format!("{CAPACITY} by saved stations")),
            };
            return Err(err
                .header("x-station-limit", limit)
                .header("x-station-limit-scope", scope));
        }
    }
    Ok(())
}

impl Session<'_> {
    fn create(&self, db: &mut Connection, request: Create, creator: String) -> Result<Created> {
        let mut def = if !request.name.is_empty() || !request.source_type.is_empty() {
            let mut def = Definition {
                name: request.name,
                source_type: request.source_type,
                filter_mode: request.filter_mode,
                filter_query: request.filter_query,
                random_mode: request.random_mode,
                skip_disliked: request.skip_disliked,
                track_ids: request.track_ids,
                created_at: self.now,
                updated_at: self.now,
                ..Definition::default()
            };
            def.validate(self)?;
            Some(def)
        } else {
            if !request.track_id.is_empty() && !self.catalog.index.contains_key(&request.track_id) {
                return Err(invalid("unknown track"));
            }
            None
        };
        let key = request.idempotency_key;
        let token = request.owner_token;
        if !(32..=128).contains(&key.len())
            || !lower_hex(&key)
            || token.len() != 48
            || !lower_hex(&token)
        {
            return Err(invalid(
                "idempotency_key and owner_token must be bounded lowercase hex",
            ));
        }
        let expires = self.expiry().map_err(unavailable)?;
        self.delete_expired(db)?;
        let key_hash = digest(key);
        let owner = digest(&token);
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let existing: Option<(String, String, f64)> = tx
            .query_row(
                "select k.station_id, k.owner_hash, s.expires_at from station_creation_keys k
             join stations s on s.id=k.station_id where k.key_hash=?",
                [&key_hash],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        if let Some((id, hash, expires)) = existing {
            if !bool::from(hash.as_bytes().ct_eq(owner.as_bytes())) {
                return Err(invalid("idempotency key was reused"));
            }
            if def.is_some() {
                def = Some(Definition::read(&tx, &id).optional()?.ok_or_else(missing)?);
            }
            return Ok(Created {
                station_id: id,
                owner_token: token,
                expires_at: def.is_none().then_some(expires),
                station: def,
            });
        }
        check_capacity(&tx, &creator, self.now)?;
        let id = hex::encode(rand::random::<[u8; 16]>());
        if let Some(saved) = &mut def {
            saved.station_id.clone_from(&id);
        }
        let first = &self.catalog.tracks[0].id;
        let track_id = match &def {
            Some(def) => self
                .eligible(&tx, def)?
                .into_iter()
                .next()
                .unwrap_or_else(|| first.clone()),
            None if request.track_id.is_empty() => first.clone(),
            None => request.track_id,
        };
        tx.execute(
            "insert into stations(id, kind, owner_hash, track_id, shuffle, created_at, updated_at,
                track_changed_at, expires_at, creator_bucket)
             values (?1,'temporary',?2,?3,?4,?5,?5,?5,?6,?7)",
            params![
                id,
                owner,
                track_id,
                def.is_some(),
                self.now,
                expires,
                creator
            ],
        )
        .map_err(|err| {
            if err.to_string().contains(CAPACITY) {
                Error::new(StatusCode::TOO_MANY_REQUESTS, CAPACITY)
            } else {
                err.into()
            }
        })?;
        tx.execute(
            "insert into station_creation_keys(key_hash,station_id,owner_hash,created_at) values (?,?,?,?)",
            params![key_hash, id, owner, self.now],
        )?;
        if let Some(saved) = &def {
            saved.write(&tx)?;
            let station = Station::read(&tx, &id, self.now)?.ok_or_else(missing)?;
            self.ensure_rotation(&tx, &station, saved)?;
        }
        tx.commit()?;
        Ok(Created {
            station_id: id,
            owner_token: token,
            expires_at: def.is_none().then_some(expires),
            station: def,
        })
    }
}

pub(super) async fn create(
    Extension(app): Extension<App>,
    Extension(client): Extension<Client>,
    Input(request): Input<Create>,
) -> Result<Response> {
    let creator = digest(client.address);
    let created = with_session(&app, move |session, db| {
        session.create(db, request, creator)
    })
    .await?;
    Ok(Json(created).with_status(StatusCode::CREATED))
}

pub(super) async fn list(Extension(app): Extension<App>) -> Result<Response> {
    #[derive(Serialize)]
    struct Listing {
        stations: Vec<Definition>,
    }
    with_session(&app, |session, db| {
        let mut query = db.prepare(
            "select station_id from station_definitions order by station_id<>'main', lower(name), station_id"
        )?;
        let mut stations = Vec::new();
        for id in query.query_map([], |r| r.get::<_, String>(0))? {
            let mut def = Definition::read(db, &id?)?;
            def.remaining_count = def.remaining(db)?;
            def.eligible_count = session.eligible_count(db, &def)?;
            stations.push(def);
        }
        Ok(Json(Listing { stations }).into_response())
    }).await
}

fn check_private_id(id: &str) -> Result<()> {
    if valid_private_id(id) {
        Ok(())
    } else {
        Err(Error::new(
            StatusCode::BAD_REQUEST,
            "invalid saved station id",
        ))
    }
}

pub(super) async fn update(
    Extension(app): Extension<App>,
    Path(id): Path<String>,
    Input(edit): Input<Update>,
) -> Result<Response> {
    check_private_id(&id)?;
    with_session(&app, move |session, db| {
        let tx = db.transaction()?;
        let mut station = Station::read(&tx, &id, session.now)?
            .filter(|s| s.saved)
            .ok_or_else(missing)?;
        station.authorize(&edit.owner_token)?;
        let mut def = Definition::read(&tx, &id)?;
        def.apply(edit);
        def.validate(session)?;
        def.updated_at = session.now;
        def.write(&tx)?;
        session.reset_rotation(&tx, &mut station, &def, false)?;
        session.commit(tx, station).map_err(unavailable)?;
        Ok(Json(json!({"station": def})).into_response())
    })
    .await
}

pub(super) async fn delete(
    Extension(app): Extension<App>,
    Path(id): Path<String>,
    Input(request): Input<Delete>,
) -> Result<Response> {
    check_private_id(&id)?;
    with_session(&app, move |session, db| {
        let tx = db.transaction()?;
        Station::controlled(&tx, &id, &request.owner_token, session.now)?;
        tx.execute("delete from stations where id=?", [&id])?;
        tx.commit()?;
        session.stations.programs.lock().forget(&id);
        session.stations.events.expire(&id);
        Ok(Json(json!({"deleted": true, "station_id": id})).into_response())
    })
    .await
}
