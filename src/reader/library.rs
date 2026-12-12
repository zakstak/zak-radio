use axum::{
    Extension,
    extract::{Path, Query},
    http::StatusCode,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use laravel::http::{IntoResponse, Json, Response};
use rusqlite::{OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};

use super::check_id;
use crate::{
    App,
    api::{Error, Result},
    catalog::valid_id,
};

const PAGE_SIZE: usize = 100;
const MAX_OFFSET: usize = 10_000;

#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct Page {
    limit: String,
    offset: String,
    cursor: String,
}

impl Page {
    fn bounds(&self) -> Result<(usize, usize)> {
        let limit = if self.limit.is_empty() {
            PAGE_SIZE
        } else {
            self.limit
                .parse()
                .ok()
                .filter(|n| (1..=PAGE_SIZE).contains(n))
                .ok_or_else(|| Error::new(StatusCode::BAD_REQUEST, "invalid pagination limit"))?
        };
        let offset = if self.offset.is_empty() {
            0
        } else {
            self.offset
                .parse()
                .ok()
                .filter(|&n| n <= MAX_OFFSET)
                .ok_or_else(|| Error::new(StatusCode::BAD_REQUEST, "invalid pagination offset"))?
        };
        Ok((limit, offset))
    }
}

// The old service used an unpadded base64url timestamp and id separated by a
// newline. The id breaks ties between imports with the same timestamp.
fn decode_cursor(value: &str) -> Option<(f64, String)> {
    let bytes = URL_SAFE_NO_PAD.decode(value).ok()?;
    let (uploaded, id) = std::str::from_utf8(&bytes).ok()?.split_once('\n')?;
    let uploaded: f64 = uploaded.parse().ok()?;
    ((0.0..=1e11).contains(&uploaded) && valid_id(id)).then(|| (uploaded, id.to_owned()))
}

const ITEM_COLUMNS: &str = "
    i.id, i.title, i.source_url, i.source_type, i.author, i.published_at,
    i.uploaded_at, i.generated_at, i.status, i.voice, i.tts_backend, i.tts_speed,
    i.total_duration, i.segment_count, i.audio_bytes, i.quality_score,
    i.quality_warnings, i.cleanup_after";

#[derive(Serialize)]
struct Item {
    id: String,
    title: String,
    source_url: Option<String>,
    source_type: String,
    author: Option<String>,
    published_at: Option<String>,
    uploaded_at: f64,
    generated_at: Option<f64>,
    status: String,
    voice: String,
    tts_backend: String,
    tts_speed: Option<f64>,
    total_duration: f64,
    segment_count: i64,
    audio_bytes: i64,
    quality_score: Option<f64>,
    quality_warnings: Vec<String>,
    cleanup_after: Option<f64>,
}

impl Item {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            id: row.get("id")?,
            title: row.get("title")?,
            source_url: row.get("source_url")?,
            source_type: row.get("source_type")?,
            author: row.get("author")?,
            published_at: row.get("published_at")?,
            uploaded_at: row.get("uploaded_at")?,
            generated_at: row.get("generated_at")?,
            status: row.get("status")?,
            voice: row.get("voice")?,
            tts_backend: row.get("tts_backend")?,
            tts_speed: row.get("tts_speed")?,
            total_duration: row.get("total_duration")?,
            segment_count: row.get("segment_count")?,
            audio_bytes: row.get("audio_bytes")?,
            quality_score: row.get("quality_score")?,
            quality_warnings: string_list(row, "quality_warnings")?,
            cleanup_after: row.get("cleanup_after")?,
        })
    }
}

fn string_list(row: &Row<'_>, column: &str) -> rusqlite::Result<Vec<String>> {
    Ok(serde_json::from_str(&row.get::<_, String>(column)?).unwrap_or_default())
}

#[derive(Serialize)]
struct ListedItem {
    #[serde(flatten)]
    item: Item,
    ready_segment_count: i64,
    listened_seconds: Option<f64>,
    listened_at: Option<f64>,
}

#[derive(Serialize)]
struct ItemPage {
    items: Vec<ListedItem>,
    #[serde(skip_serializing_if = "Option::is_none")]
    next_cursor: Option<String>,
}

pub(super) async fn items(
    Extension(app): Extension<App>,
    Query(page): Query<Page>,
) -> Result<Response> {
    let (limit, mut offset) = page.bounds()?;
    let cursor = if page.cursor.is_empty() {
        None
    } else {
        offset = 0;
        Some(
            decode_cursor(&page.cursor)
                .ok_or_else(|| Error::new(StatusCode::BAD_REQUEST, "invalid pagination cursor"))?,
        )
    };
    let (time, id) = cursor.unzip();
    let items = app
        .db(move |db| {
            let mut query = db.prepare_cached(&format!(
                "select {ITEM_COLUMNS},
                    (select count(*) from reader_segments s
                     where s.item_id=i.id and s.status='ready') as ready_segment_count,
                    p.position + coalesce((select sum(s.duration) from reader_segments s
                        where s.item_id=i.id and s.status='ready' and s.duration>0
                          and s.segment_index<p.segment_index), 0) as listened_seconds,
                    p.updated_at as listened_at
                 from reader_items i left join reader_playback p on p.item_id=i.id
                 where ?1 is null or i.uploaded_at < ?1 or (i.uploaded_at=?1 and i.id>?2)
                 order by i.uploaded_at desc, i.id limit ?3 offset ?4"
            ))?;
            let rows = query.query_map(params![time, id, limit, offset], |row| {
                Ok(ListedItem {
                    item: Item::from_row(row)?,
                    ready_segment_count: row.get("ready_segment_count")?,
                    listened_seconds: row.get("listened_seconds")?,
                    listened_at: row.get("listened_at")?,
                })
            })?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await?;
    let next_cursor = items
        .last()
        .filter(|_| items.len() == limit)
        .map(|last| URL_SAFE_NO_PAD.encode(format!("{}\n{}", last.item.uploaded_at, last.item.id)));
    Ok(Json(ItemPage { items, next_cursor }).into_response())
}

pub(super) async fn item(
    Extension(app): Extension<App>,
    Path(id): Path<String>,
) -> Result<Response> {
    check_id(&id)?;
    let item = app
        .db(move |db| {
            db.query_row(
                &format!("select {ITEM_COLUMNS} from reader_items i where id=?"),
                [id],
                Item::from_row,
            )
            .optional()?
            .ok_or_else(Error::missing)
        })
        .await?;
    Ok(Json(serde_json::json!({ "item": item })).into_response())
}

#[derive(Serialize)]
struct Segment {
    segment_index: i64,
    heading_path: Vec<String>,
    kind: String,
    text: String,
    char_start: i64,
    char_end: i64,
    duration: f64,
    audio_bytes: i64,
    audio_sha256: String,
    status: String,
}

#[derive(Serialize)]
struct SegmentPage {
    item_id: String,
    segments: Vec<Segment>,
    #[serde(skip_serializing_if = "Option::is_none")]
    next_offset: Option<usize>,
}

pub(super) async fn segments(
    Extension(app): Extension<App>,
    Path(id): Path<String>,
    Query(page): Query<Page>,
) -> Result<Response> {
    check_id(&id)?;
    let data = app
        .db(move |db| {
            if !db
                .prepare_cached("select 1 from reader_items where id=?")?
                .exists([&id])?
            {
                return Err(Error::missing());
            }
            let (limit, offset) = page.bounds()?;
            let mut query = db.prepare_cached(
                "select segment_index, heading_path, kind, text, char_start, char_end,
                        duration, audio_bytes, audio_sha256, status
                 from reader_segments where item_id=? order by segment_index limit ? offset ?",
            )?;
            let rows = query.query_map(params![id, limit, offset], |row| {
                Ok(Segment {
                    segment_index: row.get("segment_index")?,
                    heading_path: string_list(row, "heading_path")?,
                    kind: row.get("kind")?,
                    text: row.get("text")?,
                    char_start: row.get("char_start")?,
                    char_end: row.get("char_end")?,
                    duration: row.get("duration")?,
                    audio_bytes: row.get("audio_bytes")?,
                    audio_sha256: row.get("audio_sha256")?,
                    status: row.get("status")?,
                })
            })?;
            let segments = rows.collect::<rusqlite::Result<Vec<_>>>()?;
            let next_offset = (segments.len() == limit).then_some(offset + limit);
            Ok(SegmentPage {
                item_id: id,
                segments,
                next_offset,
            })
        })
        .await?;
    Ok(Json(data).into_response())
}
