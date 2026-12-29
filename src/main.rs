#![forbid(unsafe_code)]
mod api;
mod catalog;
mod config;
mod db;
mod files;
mod guard;
mod health;
mod reader;
mod recordings;
mod routes;
mod station;
mod upload;

use anyhow::{Context, Result};
use arc_swap::ArcSwap;
use axum::{Extension, extract::DefaultBodyLimit, middleware};
use laravel::Application;
use radio_shared::{mp3, search};
use rusqlite::Connection;
use sha2::{Digest, Sha256};
use std::{sync::Arc, time::Duration};
use tokio::{
    signal,
    sync::{Semaphore, mpsc, oneshot},
};
use tokio_util::sync::CancellationToken;

use catalog::Catalog;
use config::Config;

const RELEASE: &str = match option_env!("ZAK_RADIO_RELEASE") {
    Some(id) => id,
    None => "development",
};

fn digest(bytes: impl AsRef<[u8]>) -> String {
    hex::encode(Sha256::digest(bytes))
}

type Job = Box<dyn FnOnce(&mut Connection) + Send>;
type App = Arc<Radio>;

struct Radio {
    config: Config,
    catalog: ArcSwap<Catalog>,
    stations: station::Stations,
    reader: reader::Reader,
    recordings: ArcSwap<recordings::Collection>,
    yoto: recordings::yoto::SyncState,
    upload: Arc<Semaphore>,
    limits: Arc<guard::Limits>,
    checks: parking_lot::RwLock<health::Checks>,
    stop: CancellationToken,
    jobs: mpsc::Sender<Job>,
}

impl Radio {
    // One owner for the WAL connection. Each job may encompass a transaction;
    // no guard, borrowed statement or transaction survives an await.
    async fn db<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut Connection) -> api::Result<T> + Send + 'static,
    ) -> api::Result<T> {
        let (tx, rx) = oneshot::channel();
        self.jobs
            .send(Box::new(move |db| {
                if !tx.is_closed() {
                    let _ = tx.send(work(db));
                }
            }))
            .await
            .map_err(|_| anyhow::anyhow!("database worker unavailable"))?;
        rx.await.map_err(anyhow::Error::from)?
    }
}

fn main() -> Result<()> {
    let config = Config::load()?;
    if let Some(migration_source) = config.validation() {
        return health::validate_stopped(&config, migration_source);
    }
    config.prepare_identity()?;
    let _lock = config.lock()?;
    let listener = std::net::TcpListener::bind((config.host.as_str(), config.port))?;
    listener.set_nonblocking(true)?;
    files::cleanup(&config.db)?;
    files::budget(&config.root)?;
    let catalog = Catalog::load(&config)?;
    let recordings = recordings::Collection::load(&config, &catalog)?;
    let mut db = db::open(&config)?;
    reader::reconcile(&mut db, &config)?;
    db::validate(&db)?;
    db::finish_migration(&config)?;
    let (jobs, mut queue) = mpsc::channel(128);
    let app = Arc::new(Radio {
        stations: station::Stations::new(&db)?,
        reader: reader::Reader::default(),
        yoto: recordings::yoto::SyncState::load(&config, &recordings).unwrap_or_else(|_| {
            eprintln!("Yoto sync disabled. Check the private Yoto configuration and LAN settings.");
            Default::default()
        }),
        recordings: ArcSwap::from_pointee(recordings),
        catalog: ArcSwap::from_pointee(catalog),
        config,
        jobs,
        stop: CancellationToken::new(),
        limits: Arc::default(),
        upload: Arc::new(Semaphore::new(1)),
        checks: Default::default(),
    });
    station::init(&app, &mut db)?;
    let worker = std::thread::Builder::new()
        .name("sqlite".into())
        .spawn(move || {
            while let Some(job) = queue.blocking_recv() {
                job(&mut db);
            }
            db.close().map_err(|(_, err)| err)
        })?;
    let result = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(serve(listener, app));
    worker
        .join()
        .map_err(|_| anyhow::anyhow!("database worker panicked"))??;
    result
}

async fn serve(listener: std::net::TcpListener, app: App) -> Result<()> {
    let listener = tokio::net::TcpListener::from_std(listener)?;
    let web = Application::configure()
        .with_middleware(|middleware, _| {
            // The outer guard checks the exact host, proxy peer and origin together.
            // HTTP methods are literal, including on multipart requests.
            use laravel::http::middleware::{HandleCors, SpoofMethods, TrustHosts};
            middleware
                .remove::<TrustHosts>()
                .remove::<SpoofMethods>()
                .remove::<HandleCors>();
        })
        .with_routing(|routes, _| {
            routes
                .routes(routes::web)
                .routes(station::routes)
                .routes(reader::routes)
                .routes(recordings::routes)
                .routes(upload::routes);
        })
        .try_create()?;
    web.boot()
        .await
        .map_err(|e| anyhow::anyhow!("boot Laravel Rust: {e}"))?;
    let router = web
        .into_router()
        .layer(Extension(app.clone()))
        .layer(DefaultBodyLimit::max(33 << 20))
        .layer(middleware::from_fn_with_state(app.clone(), guard::handle));
    if !app.config.defer_startup_audit {
        health::refresh(&app, health::Audit::Full).await;
    }
    let checks = tokio::spawn(health::monitor(app.clone()));
    let engine = tokio::spawn(station::run(app.clone()));
    let result = listen(listener, router, &app).await;
    app.stop.cancel();
    engine.await??;
    checks.await?;
    result
}

async fn listen(listener: tokio::net::TcpListener, router: axum::Router, app: &App) -> Result<()> {
    use axum::extract::ConnectInfo;
    use hyper::server::conn::http1;
    use hyper_util::{
        rt::{TokioIo, TokioTimer},
        server::graceful::GracefulShutdown,
        service::TowerToHyperService,
    };
    use tower::Layer;

    let mut term = signal::unix::signal(signal::unix::SignalKind::terminate())?;
    let drain = GracefulShutdown::new();
    let mut http = http1::Builder::new();
    http.timer(TokioTimer::new())
        .header_read_timeout(Duration::from_secs(10));
    eprintln!(
        "Zak Radio {RELEASE} serving {} tracks on http://{}",
        app.catalog.load().tracks.len(),
        listener.local_addr()?
    );
    let interrupt = signal::ctrl_c();
    tokio::pin!(interrupt);
    loop {
        let accepted = tokio::select! {
            _ = &mut interrupt => break,
            _ = term.recv() => break,
            result = listener.accept() => result,
        };
        let (socket, peer) = match accepted {
            Ok(pair) => pair,
            Err(err) => {
                eprintln!("accept: {err}");
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            }
        };
        // Bound incomplete requests as well as requests admitted by the guard.
        if drain.count() >= 512 || socket.set_nodelay(true).is_err() {
            continue;
        }
        let mut socket = tokio_io_timeout::TimeoutStream::new(socket);
        socket.set_write_timeout(Some(Duration::from_secs(120)));
        let service = Extension(ConnectInfo(peer)).layer(router.clone());
        let conn = http.serve_connection(
            TokioIo::new(Box::pin(socket)),
            TowerToHyperService::new(service),
        );
        tokio::spawn(drain.watch(conn));
    }
    app.stop.cancel();
    tokio::time::timeout(Duration::from_secs(10), drain.shutdown())
        .await
        .context("draining HTTP connections")
}
