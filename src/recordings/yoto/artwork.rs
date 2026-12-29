use super::*;
use axum::extract::{DefaultBodyLimit, FromRequest, Multipart};
use image::{ImageFormat, ImageReader};
use std::io::Cursor;

#[derive(Default)]
pub(super) struct Images {
    pub cover: Option<Vec<u8>>,
    pub icons: HashMap<String, Vec<u8>>,
}

// Only decoded pixels can leave the server. Never forward filenames, EXIF,
// trailing data, original uploads, paths or caller-supplied media URLs.
fn pixels(bytes: Vec<u8>, cover: bool) -> Result<Vec<u8>> {
    let bad = || {
        Error::new(
            StatusCode::BAD_REQUEST,
            if cover {
                "Choose a JPEG or PNG cover up to 2048 pixels."
            } else {
                "Choose a 16 × 16 PNG icon."
            },
        )
    };
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|_| bad())?;
    if !(reader.format() == Some(ImageFormat::Png)
        || cover && reader.format() == Some(ImageFormat::Jpeg))
    {
        return Err(bad());
    }
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(if cover { 2048 } else { 16 });
    limits.max_image_height = limits.max_image_width;
    limits.max_alloc = Some(32 << 20);
    reader.limits(limits);
    let img = reader.decode().map_err(|_| bad())?;
    let mut out = Cursor::new(Vec::new());
    if cover {
        img.to_rgb8()
            .write_to(&mut out, ImageFormat::Jpeg)
            .map_err(|_| bad())?
    } else {
        if img.width() != 16 || img.height() != 16 {
            return Err(bad());
        }
        img.to_rgba8()
            .write_to(&mut out, ImageFormat::Png)
            .map_err(|_| bad())?
    }
    Ok(out.into_inner())
}

pub(super) async fn read(mut req: Request, p: &Playlist) -> Result<(String, Images)> {
    DefaultBodyLimit::max(5 << 20).apply(&mut req);
    let mut form = Multipart::from_request(req, &())
        .await
        .map_err(|_| invalid())?;
    let mut files = Images::default();
    let mut ticket = None;
    while let Some(field) = form.next_field().await.map_err(|_| invalid())? {
        let key = field.name().unwrap_or_default().to_owned();
        let bytes = field.bytes().await.map_err(|_| invalid())?;
        match key.as_str() {
            "ticket" if ticket.is_none() && bytes.len() == 64 => {
                ticket = Some(String::from_utf8(bytes.to_vec()).map_err(|_| invalid())?)
            }
            "cover" if files.cover.is_none() && bytes.len() <= 3 << 20 => {
                files.cover = Some(bytes.to_vec())
            }
            id if p.tracks.iter().any(|t| t.id == id)
                && bytes.len() <= 16384
                && !files.icons.contains_key(id) =>
            {
                files.icons.insert(key, bytes.to_vec());
            }
            _ => return Err(invalid()),
        }
    }
    let ticket = ticket.ok_or_else(invalid)?;
    tokio::task::spawn_blocking(move || {
        files.cover = files.cover.map(|b| pixels(b, true)).transpose()?;
        for data in files.icons.values_mut() {
            *data = pixels(std::mem::take(data), false)?;
        }
        Ok((ticket, files))
    })
    .await
    .map_err(unavailable)?
}

#[test]
fn strips_trailing_bytes_and_rejects_audio_and_oversize_icons() {
    let mut b = Cursor::new(Vec::new());
    image::RgbaImage::new(16, 16)
        .write_to(&mut b, ImageFormat::Png)
        .unwrap();
    let mut bytes = b.into_inner();
    bytes.extend_from_slice(b"private-payload");
    let clean = pixels(bytes, false).unwrap();
    assert!(!clean.windows(15).any(|w| w == b"private-payload"));
    assert!(pixels(b"ID3".to_vec(), true).is_err());
    let mut b = Cursor::new(Vec::new());
    image::RgbaImage::new(17, 16)
        .write_to(&mut b, ImageFormat::Png)
        .unwrap();
    assert!(pixels(b.into_inner(), false).is_err());
}
