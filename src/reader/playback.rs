use std::time::{SystemTime, UNIX_EPOCH};

use axum::{Extension, extract::Query, http::StatusCode};
use laravel::http::{IntoResponse, Json, Response};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};

use crate::{
    App,
    api::{Error, Input, Result},
    catalog::valid_id,
};

// Leave the same revision headroom as retained-volume admission.
const MAX_REVISION: i64 = 9_007_199_254_740_990 - 3;

#[derive(Deserialize)]
pub(super) struct Lookup {
    #[serde(default)]
    item_id: String,
}

#[derive(Serialize)]
struct Playback {
    item_id: String,
    segment_index: i64,
    position: f64,
    playing: bool,
    updated_at: f64,
    revision: i64,
}

impl Playback {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            item_id: row.get(0)?,
            segment_index: row.get(1)?,
            position: row.get(2)?,
            playing: row.get(3)?,
            updated_at: row.get(4)?,
            revision: row.get(5)?,
        })
    }
}

fn next_segment(db: &Connection, id: &str, after: i64) -> rusqlite::Result<Option<i64>> {
    db.query_row(
        "select segment_index from reader_segments
         where item_id=? and segment_index>? and status='ready' and duration>0
         order by segment_index limit 1",
        params![id, after],
        |row| row.get(0),
    )
    .optional()
}

// A stale bookmark still owns its revision. Only the position returned to
// the player changes here, so a GET or HEAD never creates or changes a row.
fn resume(db: &Connection, id: &str) -> Result<Playback> {
    let (mut state, duration) = db
        .query_row(
            "select i.id, coalesce(p.segment_index, -1), coalesce(p.position, 0),
                    coalesce(p.playing, 0), coalesce(p.updated_at, 0), coalesce(p.revision, 0),
                    s.duration
             from reader_items i
             left join reader_playback p on p.item_id=i.id
             left join reader_segments s on s.item_id=p.item_id and s.segment_index=p.segment_index
                 and s.status='ready' and s.duration>0 and p.position between 0 and s.duration
             where i.id=?",
            [id],
            |row| Ok((Playback::from_row(row)?, row.get::<_, Option<f64>>(6)?)),
        )
        .optional()?
        .ok_or_else(Error::missing)?;
    if duration.is_some_and(|end| state.position < end) {
        return Ok(state);
    }
    state.playing = false;
    if let Some(next) = next_segment(db, id, state.segment_index)? {
        state.segment_index = next;
        state.position = 0.0;
    } else if duration.is_none() {
        // Wrap a missing segment to the beginning. A finished book instead
        // stays at its final position until the user restarts it.
        state.segment_index = next_segment(db, id, -1)?
            .ok_or_else(|| Error::new(StatusCode::CONFLICT, "Reader item has no playable audio"))?;
        state.position = 0.0;
    }
    Ok(state)
}

pub(super) async fn get(
    Extension(app): Extension<App>,
    Query(lookup): Query<Lookup>,
) -> Result<Response> {
    if !valid_id(&lookup.item_id) {
        return Err(Error::new(StatusCode::BAD_REQUEST, "item_id required"));
    }
    let state = app.db(move |db| resume(db, &lookup.item_id)).await?;
    Ok(Json(state).into_response())
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Save {
    item_id: String,
    segment_index: i64,
    position: f64,
    playing: bool,
    base_revision: i64,
    writer_id: String,
    writer_sequence: i64,
}

impl Save {
    fn validate(&self) -> Result<()> {
        let valid_writer = self.writer_id.is_empty()
            || (matches!(self.writer_id.len(), 12 | 32)
                && self
                    .writer_id
                    .bytes()
                    .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
                && self.writer_sequence > 0);
        if !valid_id(&self.item_id)
            || !valid_writer
            || self.writer_sequence < 0
            || self.base_revision < 0
            || self.segment_index < 0
            || !self.position.is_finite()
            || self.position < 0.0
        {
            return Err(Error::new(
                StatusCode::BAD_REQUEST,
                "invalid Reader playback position",
            ));
        }
        Ok(())
    }

    fn store(mut self, db: &mut Connection) -> Result<Playback> {
        let tx = db.transaction()?;
        let duration = tx
            .query_row(
                "select duration from reader_segments
                 where item_id=? and segment_index=? and status='ready' and duration>0 and duration>=?",
                params![self.item_id, self.segment_index, self.position],
                |row| row.get::<_, f64>(0),
            )
            .optional()?
            .ok_or_else(|| {
                Error::new(
                    StatusCode::BAD_REQUEST,
                    "Reader segment is not playable at that position",
                )
            })?;
        if self.position == duration {
            if let Some(index) = next_segment(&tx, &self.item_id, self.segment_index)? {
                self.segment_index = index;
                self.position = 0.0;
            } else {
                self.playing = false;
            }
        }

        let current = tx
            .query_row(
                "select item_id, segment_index, position, playing, updated_at, revision,
                        writer_id, writer_sequence
                 from reader_playback where item_id=?",
                [&self.item_id],
                |row| {
                    Ok((
                        Playback::from_row(row)?,
                        row.get::<_, String>(6)?,
                        row.get::<_, i64>(7)?,
                    ))
                },
            )
            .optional()?;
        let revision = current.as_ref().map_or(0, |(state, _, _)| state.revision);
        // Saves from one tab can arrive out of order. Its sequence supersedes
        // the base revision only while it remains the most recent writer.
        if let Some((state, writer, sequence)) = current
            && !writer.is_empty()
            && writer == self.writer_id
        {
            if self.writer_sequence <= sequence {
                return Ok(state);
            }
        } else if self.base_revision != revision {
            return Err(Error::new(
                StatusCode::CONFLICT,
                "Reader playback changed in another session",
            ));
        }
        if revision >= MAX_REVISION {
            return Err(Error::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "reader storage unavailable",
            ));
        }
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs_f64();
        let state = tx.query_row(
            "insert into reader_playback
                (item_id, segment_index, position, playing, updated_at, revision, writer_id, writer_sequence)
             values (?, ?, ?, ?, ?, 1, ?, ?)
             on conflict(item_id) do update set
                segment_index=excluded.segment_index, position=excluded.position, playing=excluded.playing,
                updated_at=excluded.updated_at, revision=revision+1,
                writer_id=excluded.writer_id, writer_sequence=excluded.writer_sequence
             returning item_id, segment_index, position, playing, updated_at, revision",
            params![self.item_id, self.segment_index, self.position, self.playing, now,
                    self.writer_id, self.writer_sequence], Playback::from_row,
        )?;
        tx.commit()?;
        Ok(state)
    }
}

pub(super) async fn save(
    Extension(app): Extension<App>,
    Input(request): Input<Save>,
) -> Result<Response> {
    request.validate()?;
    let saved = app.db(move |db| request.store(db)).await?;
    Ok(Json(saved).into_response())
}

#[test]
fn delayed_save_cannot_rewind_an_advance_and_fallback_keeps_its_revision() -> Result<()> {
    let mut db = Connection::open_in_memory()?;
    db.execute_batch(include_str!("../schema.sql"))?;
    db.execute_batch(
        "insert into reader_items (id,title,source_type,source_hash,uploaded_at,storage_dir,
            source_path,normalized_text_path,manifest_path,extractor_version)
         values ('book','Test','text','',1,'','','','','1');
         insert into reader_segments (item_id,segment_index,kind,text,char_start,char_end,duration,status)
         values ('book',0,'text','A',0,1,10,'ready'), ('book',1,'text','B',1,2,0,'pending'),
                ('book',2,'text','C',2,3,5,'ready');",
    )?;
    let save = |writer_sequence, position| Save {
        item_id: "book".into(),
        writer_id: "a".repeat(32),
        writer_sequence,
        position,
        playing: true,
        ..Save::default()
    };
    assert_eq!(resume(&db, "book")?.revision, 0);
    save(1, 4.0).store(&mut db)?;
    let next = save(3, 10.0).store(&mut db)?;
    assert_eq!(
        (next.segment_index, next.position, next.playing),
        (2, 0.0, true)
    );
    let late = save(2, 6.0).store(&mut db)?;
    assert_eq!((late.segment_index, late.revision), (2, 2));
    db.execute(
        "update reader_segments set status='pending' where segment_index=2",
        [],
    )?;
    let fallback = resume(&db, "book")?;
    assert_eq!(
        (fallback.segment_index, fallback.revision, fallback.playing),
        (0, 2, false)
    );
    Ok(())
}
