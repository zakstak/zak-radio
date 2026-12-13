//! Retained files and HTTP byte ranges use the same checked file handle.
use crate::api::{Error, Result};
use anyhow::{Context, ensure};
use axum::{
    body::Body,
    http::{HeaderMap, StatusCode},
};
use laravel::http::{IntoResponse, Response};
use regex::Regex;
use rustix::fs::{self, AtFlags, CWD, Mode, OFlags, ResolveFlags, StatxFlags};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    os::{fd::AsRawFd, unix::fs::MetadataExt},
    path::{Component, Path, PathBuf},
    sync::{LazyLock, OnceLock},
};
use tokio::io::AsyncReadExt;
use tokio_util::io::ReaderStream;

pub fn relative(path: &Path) -> bool {
    !path.as_os_str().is_empty() && path.components().all(|c| matches!(c, Component::Normal(_)))
}

// Only the one-shot stopped-volume validator accepts an inherited directory.
// Keep the directory open for the process lifetime. Never resolve it back to
// a pathname that could be replaced while the operator holds the volume lock.
static PIN: OnceLock<(PathBuf, File)> = OnceLock::new();

pub fn pin_volume(path: &Path) -> anyhow::Result<PathBuf> {
    let dir = File::from(fs::open(
        path,
        OFlags::DIRECTORY | OFlags::PATH | OFlags::CLOEXEC,
        Mode::empty(),
    )?);
    let root = PathBuf::from(format!("/proc/self/fd/{}/.", dir.as_raw_fd()));
    ensure!(
        PIN.set((root.clone(), dir)).is_ok(),
        "already validating a volume"
    );
    Ok(root)
}

pub fn pinned(path: &Path) -> bool {
    PIN.get().is_some_and(|(root, _)| path.starts_with(root))
}

fn open_checked(path: &Path, flags: OFlags) -> io::Result<File> {
    if !path.is_absolute() || path.components().any(|c| c == Component::ParentDir) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let flags = flags | OFlags::CLOEXEC;
    let resolve = ResolveFlags::NO_SYMLINKS;
    let fd = if let Some((root, dir)) = PIN.get()
        && let Ok(tail) = path.strip_prefix(root)
    {
        fs::openat2(
            dir,
            tail,
            flags,
            Mode::empty(),
            resolve | ResolveFlags::BENEATH,
        )?
    } else {
        fs::openat2(CWD, path, flags, Mode::empty(), resolve)?
    };
    Ok(File::from(fd))
}

pub fn directory(path: &Path) -> io::Result<File> {
    open_checked(path, OFlags::DIRECTORY | OFlags::PATH)
}

pub fn open(path: &Path) -> io::Result<File> {
    let file = open_checked(path, OFlags::RDONLY | OFlags::NONBLOCK)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.nlink() != 1 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(file)
}

pub fn read(path: &Path, max: u64) -> anyhow::Result<Vec<u8>> {
    let file = open(path).with_context(|| format!("opening {}", path.display()))?;
    let len = file.metadata()?.len();
    ensure!(len <= max, "{} exceeds {max} bytes", path.display());
    let mut data = Vec::with_capacity(len as usize);
    file.take(max + 1).read_to_end(&mut data)?;
    ensure!(data.len() as u64 <= max, "file grew during read");
    Ok(data)
}

pub fn hash(path: &Path) -> anyhow::Result<String> {
    hash_file(open(path)?)
}

pub fn matches(path: &Path, len: u64, sha: Option<&str>) -> anyhow::Result<bool> {
    let file = open(path)?;
    if file.metadata()?.len() != len {
        return Ok(false);
    }
    match sha {
        Some(expected) => Ok(hash_file(file)? == expected),
        None => Ok(true),
    }
}

fn hash_file(mut file: File) -> anyhow::Result<String> {
    let mut sha = Sha256::new();
    io::copy(&mut file, &mut sha)?;
    Ok(hex::encode(sha.finalize()))
}

fn mount_id(path: &Path) -> anyhow::Result<u64> {
    let stat = fs::statx(CWD, path, AtFlags::SYMLINK_NOFOLLOW, StatxFlags::MNT_ID)?;
    ensure!(
        stat.stx_mask & StatxFlags::MNT_ID.bits() != 0,
        "missing filesystem mount identity"
    );
    Ok(stat.stx_mnt_id)
}

pub fn budget(root: &Path) -> anyhow::Result<(u64, u64, usize)> {
    static BACKUP: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^.+\.(schema-v[0-9]+-[0-9a-f]{64}\.bak|migration-v[0-9]+\.backup-receipt)$")
            .unwrap()
    });
    let (mut product, mut backups, mut count) = (0, 0, 0);
    let mount = mount_id(root)?;
    for item in walkdir::WalkDir::new(root)
        .follow_root_links(false)
        .min_depth(1)
    {
        let item = item?;
        count += 1;
        ensure!(count <= 100_000, "retained volume exceeds 100000 entries");
        ensure!(
            mount_id(item.path())? == mount,
            "nested mount at {}",
            item.path().display()
        );
        if item.file_type().is_dir() {
            continue;
        }
        let meta = item.metadata()?;
        ensure!(
            meta.is_file() && meta.nlink() == 1,
            "unsupported retained entry {}",
            item.path().display()
        );
        if BACKUP.is_match(&item.file_name().to_string_lossy()) {
            backups += meta.len();
            ensure!(backups <= 1 << 30, "migration backup budget exceeded");
        } else {
            product += meta.len();
            ensure!(product <= 9 << 30, "retained product data exceeds 9 GiB");
        }
    }
    Ok((product, backups, count))
}

pub fn cleanup(db: &Path) -> anyhow::Result<()> {
    let dir = db.parent().context("database directory")?;
    let mut removed = false;
    for (i, entry) in dir.read_dir()?.enumerate() {
        ensure!(i < 100_000, "too many files");
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with(".zak-radio-migration-backup-")
            || name.starts_with(".zak-radio-migration-receipt-")
        {
            ensure!(entry.file_type()?.is_file(), "unsafe migration artifact");
            std::fs::remove_file(entry.path())?;
            removed = true;
        }
    }
    if removed {
        File::open(dir)?.sync_all()?;
    }
    Ok(())
}

// Return a half-open range. Empty suffixes and ranges past EOF are unsatisfiable.
fn range(value: &str, len: u64) -> Option<std::ops::Range<u64>> {
    if value.len() > 200 || len == 0 {
        return None;
    }
    let (a, b) = value.strip_prefix("bytes=")?.trim().split_once('-')?;
    let (start, end) = match (a.trim(), b.trim()) {
        ("", suffix) => (len.saturating_sub(suffix.parse().ok()?), len),
        (start, "") => (start.parse().ok()?, len),
        (start, end) => (
            start.parse().ok()?,
            end.parse::<u64>().ok()?.saturating_add(1).min(len),
        ),
    };
    (start < end).then_some(start..end)
}

pub async fn serve(
    path: PathBuf,
    headers: HeaderMap,
    cache: &'static str,
    mime: Option<&'static str>,
    digest: Option<String>,
) -> Result<Response> {
    tokio::task::spawn_blocking(move || {
        let file = open(&path).map_err(|_| Error::missing())?;
        serve_opened(file, path, headers, cache, mime, digest)
    })
    .await
    .map_err(anyhow::Error::from)?
}

// Run on a blocking worker so opening, seeking and reading a probe are one job.
pub fn serve_opened(
    mut file: File,
    path: PathBuf,
    headers: HeaderMap,
    cache: &'static str,
    mime: Option<&'static str>,
    digest: Option<String>,
) -> Result<Response> {
    let meta = file.metadata().map_err(anyhow::Error::from)?;
    let len = meta.len();
    // HTTP dates have second resolution. Validators apply to the complete
    // representation before evaluating any Range or If-Range.
    let timestamp = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| std::time::UNIX_EPOCH + std::time::Duration::from_secs(d.as_secs()));
    let modified = timestamp.map(httpdate::fmt_http_date);
    let etag = digest.map(|d| format!("\"sha256-{d}\""));
    let header = |name: &str| headers.get(name).and_then(|v| v.to_str().ok());
    let date = |name| header(name).and_then(|v| httpdate::parse_http_date(v).ok());
    let matches = |tags: &str, weak: bool| {
        tags.split(',').map(str::trim).any(|t| {
            let tag = if weak {
                t.strip_prefix("W/").unwrap_or(t)
            } else {
                t
            };
            tag == "*" || Some(tag) == etag.as_deref()
        })
    };
    let failed = match header("if-match") {
        Some(tags) => !matches(tags, false),
        None => timestamp
            .zip(date("if-unmodified-since"))
            .is_some_and(|(t, since)| t > since),
    };
    let unchanged = match header("if-none-match") {
        Some(tags) => matches(tags, true),
        None => timestamp
            .zip(date("if-modified-since"))
            .is_some_and(|(t, since)| t <= since),
    };
    let allow_range = header("if-range").is_none_or(|v| {
        Some(v) == etag.as_deref()
            || timestamp.is_some_and(|t| httpdate::parse_http_date(v).ok() == Some(t))
    });
    let mut response = if failed {
        StatusCode::PRECONDITION_FAILED.into_response()
    } else if unchanged {
        StatusCode::NOT_MODIFIED.into_response()
    } else {
        let partial = header("range").filter(|_| allow_range);
        let bytes = if let Some(raw) = partial {
            range(raw, len)
                .filter(|_| headers.get_all("range").iter().count() == 1)
                .ok_or_else(|| {
                    Error::new(StatusCode::RANGE_NOT_SATISFIABLE, "invalid byte range")
                        .header("content-range", format!("bytes */{len}"))
                })?
        } else {
            0..len
        };
        if bytes.start != 0 {
            file.seek(SeekFrom::Start(bytes.start))
                .map_err(anyhow::Error::from)?;
        }
        let size = bytes.end - bytes.start;
        const CHUNK: usize = 256 * 1024;
        let body = if size <= CHUNK as u64 {
            let mut block = vec![0; size as usize];
            file.read_exact(&mut block).map_err(anyhow::Error::from)?;
            Body::from(block)
        } else {
            let file = tokio::fs::File::from_std(file);
            Body::from_stream(ReaderStream::with_capacity(file.take(size), CHUNK))
        };
        let mut response = body.with_header("content-length", size).with_header(
            "content-type",
            mime.or_else(|| mime_guess::from_path(&path).first_raw())
                .unwrap_or("application/octet-stream"),
        );
        if partial.is_some() {
            response = response.with_status(206).with_header(
                "content-range",
                format!("bytes {}-{}/{len}", bytes.start, bytes.end - 1),
            );
        }
        response
    };
    if let Some(tag) = etag {
        response = response.with_header("etag", tag);
    }
    if let Some(date) = modified {
        response = response.with_header("last-modified", date);
    }
    Ok(response
        .with_header("cache-control", cache)
        .with_header("accept-ranges", "bytes")
        .with_header("cross-origin-resource-policy", "same-origin"))
}
