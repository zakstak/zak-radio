use super::*;
use axum::extract::{DefaultBodyLimit, FromRequest, Multipart};
use base64::engine::general_purpose::STANDARD;
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader};
use std::{collections::BTreeMap, io::Cursor};

// Stable key order is required by the byte-for-byte index comparison on write.
#[derive(Clone, Default, Serialize, Deserialize, PartialEq)]
pub(super) struct Previews {
    pub cover: Option<String>,
    pub icons: BTreeMap<String, String>,
}

impl Previews {
    pub fn empty(&self) -> bool {
        self.cover.is_none() && self.icons.is_empty()
    }

    pub fn merge(&mut self, updates: Self) {
        if updates.cover.is_some() {
            self.cover = updates.cover;
        }
        self.icons.extend(updates.icons);
    }
}

#[derive(Default)]
pub(super) struct Images {
    pub cover: Option<Vec<u8>>,
    pub icons: HashMap<String, Vec<u8>>,
}

impl Images {
    // Keep the sanitized icons at native size and bound the cover independently
    // of the original upload. The owner can see these without contacting Yoto.
    pub fn previews(&self) -> Result<Previews> {
        let cover = self
            .cover
            .as_deref()
            .map(|jpeg| {
                let image = image::load_from_memory_with_format(jpeg, ImageFormat::Jpeg)
                    .map_err(|_| invalid())?;
                let mut bytes = Cursor::new(Vec::new());
                image
                    .thumbnail(288, 288)
                    .write_to(&mut bytes, ImageFormat::Jpeg)
                    .map_err(|_| invalid())?;
                Ok::<_, Error>(STANDARD.encode(bytes.into_inner()))
            })
            .transpose()?;
        let icons = self
            .icons
            .iter()
            .map(|(id, png)| (id.clone(), STANDARD.encode(png)))
            .collect();
        Ok(Previews { cover, icons })
    }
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
    let mut decoder = reader.into_decoder().map_err(|_| bad())?;
    let orientation = decoder.orientation().map_err(|_| bad())?;
    let mut img = DynamicImage::from_decoder(decoder).map_err(|_| bad())?;
    img.apply_orientation(orientation);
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

#[test]
fn rotates_portrait_cover_before_removing_exif() {
    let mut jpeg = Cursor::new(Vec::new());
    image::RgbImage::new(18, 12)
        .write_to(&mut jpeg, ImageFormat::Jpeg)
        .unwrap();
    let mut bytes = jpeg.into_inner();
    // APP1 with a little-endian TIFF orientation tag set to 6 (90°).
    let exif = b"\xff\xe1\x00\x22Exif\0\0II\x2a\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0";
    bytes.splice(2..2, exif.iter().copied());
    let clean = pixels(bytes, true).unwrap();
    assert!(!clean.windows(4).any(|w| w == b"Exif"));
    let image = image::load_from_memory(&clean).unwrap();
    assert_eq!((image.width(), image.height()), (12, 18));
}
