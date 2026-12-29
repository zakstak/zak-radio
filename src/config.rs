use anyhow::{Context, Result, ensure};
use clap::{
    Parser,
    builder::{StringValueParser, TypedValueParser},
};
use ipnet::IpNet;
use nix::unistd::{self, Gid, Uid};
use std::{
    env,
    fs::{self, File},
    net::IpAddr,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

#[derive(Parser)]
#[command(name = "zak-radio", version)]
pub struct Config {
    #[arg(long, env = "ZAK_RADIO_HOST", default_value = "127.0.0.1")]
    pub host: String,
    #[arg(long, env = "ZAK_RADIO_PORT", default_value_t = 8793, value_parser = clap::value_parser!(u16).range(1..))]
    pub port: u16,
    #[arg(
        long = "metadata-root",
        env = "ZAK_RADIO_METADATA_ROOT",
        default_value = "/data/zak-radio"
    )]
    pub root: PathBuf,
    #[arg(long, env = "ZAK_RADIO_ARCHIVE", value_parser = StringValueParser::new().map(PathBuf::from), default_value = "")]
    pub archive: PathBuf,
    #[arg(long, env = "ZAK_RADIO_DB", value_parser = StringValueParser::new().map(PathBuf::from), default_value = "")]
    pub db: PathBuf,
    #[arg(
        long = "reader-library",
        env = "ZAK_RADIO_READER_LIBRARY",
        value_parser = StringValueParser::new().map(PathBuf::from), default_value = ""
    )]
    pub reader: PathBuf,
    #[arg(long = "static", env = "ZAK_RADIO_STATIC", default_value = "static")]
    pub assets: PathBuf,
    #[arg(long, env = "ZAK_RADIO_TIMED_LYRICS")]
    pub timed_lyrics: Option<PathBuf>,
    #[arg(
        long,
        env = "ZAK_RADIO_ALLOWED_HOSTS",
        default_value = "loopback",
        value_delimiter = ','
    )]
    pub allowed_hosts: Vec<String>,
    #[arg(
        long,
        env = "ZAK_RADIO_ALLOWED_ORIGINS",
        default_value = "loopback",
        value_delimiter = ','
    )]
    pub allowed_origins: Vec<String>,
    #[arg(long, env = "ZAK_RADIO_TRUSTED_PROXIES", default_value = "")]
    trusted_proxies: String,
    #[arg(long, env = "ZAK_RADIO_TRUSTED_INGRESS", default_value = "")]
    trusted_ingress: String,
    #[arg(skip)]
    pub proxies: Vec<IpNet>,
    #[arg(skip)]
    pub ingress: Vec<IpNet>,
    #[arg(long, env = "ZAK_RADIO_CLIENT_IPV6_PREFIX", default_value_t = 64)]
    pub client_ipv6_prefix: u8,
    #[arg(long, env = "ZAK_RADIO_UPLOAD_IDENTITY_HEADER", default_value = "")]
    pub upload_identity_header: String,
    #[arg(long, env = "ZAK_RADIO_RECORDING_LAN")]
    pub recording_lan: Option<ipnet::Ipv4Net>,
    #[arg(long, env = "ZAK_RADIO_DEFER_STARTUP_AUDIT", value_parser = clap::builder::BoolishValueParser::new())]
    pub defer_startup_audit: bool,
    #[arg(long, conflicts_with = "validate_migration_source_volume")]
    validate_volume: Option<PathBuf>,
    #[arg(long)]
    validate_migration_source_volume: Option<PathBuf>,
}

fn networks(raw: &str) -> Result<Vec<IpNet>> {
    if raw.is_empty() {
        return Ok(Vec::new());
    }
    raw.split(',')
        .map(|s| {
            let value = s.trim();
            value
                .parse::<IpAddr>()
                .map(IpNet::from)
                .or_else(|_| value.parse::<IpNet>())
                .with_context(|| format!("invalid network {value:?}"))
        })
        .collect()
}

fn absolute(path: &Path) -> Result<PathBuf> {
    let path = std::path::absolute(path)?;
    ensure!(
        !path
            .components()
            .any(|c| c == std::path::Component::ParentDir),
        "unexpected parent directory in {}",
        path.display()
    );
    Ok(path)
}

impl Config {
    pub fn load() -> Result<Self> {
        let mut c = Self::parse();
        let stopped = c
            .validate_volume
            .as_ref()
            .or(c.validate_migration_source_volume.as_ref());
        let root = absolute(stopped.unwrap_or(&c.root))?;
        let descriptor = stopped.is_some()
            && root
                .parent()
                .is_some_and(|p| p == Path::new("/proc/self/fd") || p == Path::new("/dev/fd"))
            && root
                .file_name()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.parse::<u32>().is_ok());
        c.root = if descriptor {
            crate::files::pin_volume(&root)?
        } else {
            ensure!(
                root.parent().is_some() && root.is_dir() && root.canonicalize()? == root,
                "invalid retained volume root"
            );
            root
        };
        // Stopped checks receive just the volume, without the deployment's
        // environment. Never let a second catalog mask the one Kiln serves.
        let mut archive = "music-library";
        if stopped.is_some() && c.root.join("suno-organized-2026-06-27").try_exists()? {
            ensure!(
                !c.root.join(archive).try_exists()?,
                "ambiguous retained archives"
            );
            archive = "suno-organized-2026-06-27";
        }
        for (path, default) in [
            (&mut c.archive, archive),
            (&mut c.db, "station.sqlite3"),
            (&mut c.reader, "reader-library"),
        ] {
            *path = if stopped.is_some() || path.as_os_str().is_empty() {
                c.root.join(default)
            } else {
                absolute(path)?
            };
            ensure!(
                path.starts_with(&c.root) && *path != c.root,
                "{default} must be beneath metadata root"
            );
            if descriptor {
                if default == "station.sqlite3" {
                    crate::files::open(path)?;
                } else {
                    crate::files::directory(path)?;
                }
                continue;
            }
            let check = if default == "station.sqlite3" && !path.try_exists()? {
                path.parent().context("no database parent")?
            } else {
                path.as_path()
            };
            ensure!(
                check.canonicalize()? == check,
                "symlinked retained data path"
            );
        }
        ensure!(
            c.reader.is_dir() && c.archive.is_dir(),
            "missing archive or reader directory"
        );
        let private = c.root.join("recordings");
        ensure!(
            [&c.archive, &c.reader, &c.db]
                .iter()
                .all(|p| !p.starts_with(&private)),
            "recordings must be separate from other retained data"
        );
        if stopped.is_some() {
            c.timed_lyrics = None;
            return Ok(c);
        }
        for path in std::iter::once(&mut c.assets).chain(&mut c.timed_lyrics) {
            *path = absolute(path)?;
            ensure!(
                path.is_dir()
                    && path.canonicalize()? == *path
                    && !path.starts_with(&c.root)
                    && !c.root.starts_with(&*path),
                "assets must be outside retained volume"
            );
        }
        c.proxies = networks(&c.trusted_proxies)?;
        c.ingress = if c.trusted_ingress == "*" {
            networks("0.0.0.0/0,::/0")?
        } else {
            networks(&c.trusted_ingress)?
        };
        if c.allowed_hosts.iter().any(|v| v.trim() != "loopback") {
            ensure!(
                !c.proxies.is_empty() && !c.ingress.is_empty(),
                "external hosts require trusted proxies and ingress"
            );
        }
        if c.client_ipv6_prefix == 0 {
            c.client_ipv6_prefix = 64;
        }
        ensure!(
            (48..=128).contains(&c.client_ipv6_prefix),
            "invalid IPv6 prefix"
        );
        let name = c.upload_identity_header.trim().to_ascii_lowercase();
        if !name.is_empty() {
            ensure!(
                !c.proxies.is_empty()
                    && name.starts_with("x-")
                    && name.len() <= 100
                    && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                    && !name.starts_with("x-forwarded-")
                    && !matches!(
                        name.as_str(),
                        "x-real-ip" | "x-kiln-ingress" | "x-radio-link"
                    ),
                "uploads require a dedicated X- identity header and trusted proxy"
            );
        }
        if let Some(net) = c.recording_lan {
            ensure!(
                !name.is_empty()
                    && net.network().is_private()
                    && net.broadcast().is_private()
                    && net.prefix_len() >= 16,
                "recording links require SSO and a private LAN prefix of /16 or narrower"
            );
        }
        c.upload_identity_header = name;
        Ok(c)
    }

    pub fn validation(&self) -> Option<bool> {
        self.validate_volume
            .as_ref()
            .map(|_| false)
            .or_else(|| self.validate_migration_source_volume.as_ref().map(|_| true))
    }

    // Called before Tokio creates any worker threads.
    pub fn prepare_identity(&self) -> Result<()> {
        let root = Uid::effective().is_root();
        if env::var("ZAK_RADIO_DROP_PRIVILEGES").as_deref() != Ok("1") {
            if root {
                let map = fs::read_to_string("/proc/self/uid_map")?;
                ensure!(
                    env::var("ZAK_RADIO_ALLOW_ROOTLESS_CONTAINER").as_deref() == Ok("1")
                        && map.lines().any(|l| {
                            let mut cols = l.split_whitespace();
                            cols.next() == Some("0")
                                && cols
                                    .next()
                                    .and_then(|s| s.parse::<u32>().ok())
                                    .is_some_and(|u| u > 0)
                        }),
                    "refusing host root"
                );
            }
            return Ok(());
        }
        ensure!(
            self.db == self.root.join("station.sqlite3")
                && self.archive == self.root.join("music-library")
                && self.reader == self.root.join("reader-library"),
            "expected canonical retained-volume layout"
        );
        const ID: u32 = 65532;
        for (path, mode) in [(&self.root, 0o700), (&self.db, 0o600)] {
            let meta = path.symlink_metadata()?;
            ensure!(
                meta.uid() == ID
                    && meta.gid() == ID
                    && meta.mode() & (mode | 0o027) == mode
                    && (path != &self.db || meta.is_file()),
                "retained volume requires private ownership by {ID}"
            );
        }
        if root {
            unistd::setgroups(&[Gid::from_raw(ID)])?;
            unistd::setgid(Gid::from_raw(ID))?;
            unistd::setuid(Uid::from_raw(ID))?;
        }
        ensure!(
            Uid::effective().as_raw() == ID && Gid::effective().as_raw() == ID,
            "wrong runtime identity"
        );
        Ok(())
    }

    pub fn lock(&self) -> Result<File> {
        let file = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o640)
            .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
            .open(self.root.join(".zak-radio-volume.lock"))?;
        let meta = file.metadata()?;
        ensure!(meta.is_file() && meta.nlink() == 1, "unsafe lifecycle lock");
        file.try_lock_shared().context("retained volume is busy")?;
        Ok(file)
    }
}
