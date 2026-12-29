use super::*;
use crate::{Catalog, Radio, station::Stations};
use arc_swap::ArcSwap;
use axum::{
    Json as Body, Router,
    routing::{get, post},
};
use clap::Parser;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};

const ORIGIN: &str = "https://radio.example.test";

fn fixture_image(format: image::ImageFormat) -> Vec<u8> {
    let mut out = std::io::Cursor::new(Vec::new());
    image::RgbImage::new(16, 16)
        .write_to(&mut out, format)
        .unwrap();
    out.into_inner()
}

fn recording(i: u8) -> Recording {
    Recording {
        id: format!("r:{i:02}{}", "0".repeat(30)),
        title: format!("Book {i}"),
        request: format!("{i:032x}"),
        link: new_link(),
        sha: new_link(),
        bytes: 100,
        seconds: Some(20),
    }
}
fn fixture(root: &std::path::Path) -> App {
    let config = Config::parse_from([
        "radio",
        "--metadata-root",
        root.to_str().unwrap(),
        "--recording-lan",
        "192.168.4.0/22",
        "--allowed-origins",
        ORIGIN,
    ]);
    let db = rusqlite::Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!("../../../schema.sql"))
        .unwrap();
    let collection = Collection {
        playlists: vec![Playlist {
            owner: digest("owner"),
            id: "a".repeat(32),
            name: "Dad".into(),
            revision: 1,
            tracks: vec![recording(1), recording(2)],
            yoto: None,
        }],
    };
    let app = Arc::new(Radio {
        config,
        stations: Stations::new(&db).unwrap(),
        reader: Default::default(),
        catalog: ArcSwap::from_pointee(Catalog::default()),
        recordings: ArcSwap::from_pointee(Collection::default()),
        upload: Arc::new(tokio::sync::Semaphore::new(1)),
        checks: Default::default(),
        jobs: tokio::sync::mpsc::channel(1).0,
        stop: CancellationToken::new(),
        limits: Arc::default(),
        yoto: SyncState {
            settings: Some(Settings {
                playlist: "a".repeat(32),
                client_id: "public-fixture".into(),
                origin: ORIGIN.into(),
            }),
            ..Default::default()
        },
    });
    collection.publish(&app, None).unwrap();
    app
}
fn playlist(app: &App) -> Playlist {
    app.recordings.load().playlists[0].clone()
}
#[derive(Default)]
struct Provider {
    card: Mutex<Option<Value>>,
    writes: AtomicUsize,
    lose_reply: AtomicBool,
    refuse: Mutex<Option<StatusCode>>,
    fail_read: AtomicBool,
}
async fn provider(state: Arc<Provider>) -> Yoto {
    let mine = state.clone();
    let read = state.clone();
    let router = Router::new()
        .route(
            "/content/mine",
            get(async move || {
                let mut cards = vec![json!({"cardId":"unrelated","title":"Not Dad"})];
                cards.extend(mine.card.lock().iter().cloned());
                Body(json!({"cards":cards}))
            }),
        )
        .route(
            "/content/fixture",
            get(async move || {
                if read.fail_read.swap(false, SeqCst) {
                    return Err(StatusCode::BAD_GATEWAY);
                }
                Ok(Body(json!({"card":read.card.lock().clone()})))
            }),
        )
        .route(
            "/media/coverImage/user/me/upload",
            post(async |b: axum::body::Bytes| {
                assert_eq!(b.as_ref(), fixture_image(image::ImageFormat::Jpeg));
                Body(json!({"coverImage":{"mediaUrl":"https://images.example.test/cover"}}))
            }),
        )
        .route(
            "/media/displayIcons/user/me/upload",
            post(async |b: axum::body::Bytes| {
                assert_eq!(b.as_ref(), fixture_image(image::ImageFormat::Png));
                Body(json!({"displayIcon":{"mediaId":"icon"}}))
            }),
        )
        .route(
            "/content",
            post(async move |headers: HeaderMap, Body(mut c): Body<Value>| {
                assert_eq!(headers["authorization"], "Bearer test-only");
                assert_eq!(c["title"], "Dad");
                assert_eq!(c.get("cardId").is_none(), state.card.lock().is_none());
                if c.get("cardId").is_some() {
                    assert_eq!(c["cardId"], "fixture")
                }
                for ch in chapters(&c).unwrap() {
                    let track = &ch["tracks"][0];
                    assert_eq!(track["type"], "stream");
                    assert_eq!(track["format"], "mp3");
                    assert!(
                        track["trackUrl"]
                            .as_str()
                            .unwrap()
                            .starts_with(&format!("{ORIGIN}/listen/"))
                    );
                }
                state.writes.fetch_add(1, SeqCst);
                if let Some(status) = state.refuse.lock().take() {
                    return Err(status);
                }
                c["cardId"] = "fixture".into();
                *state.card.lock() = Some(c.clone());
                if state.lose_reply.swap(false, SeqCst) {
                    Ok(Body(Value::Null))
                } else {
                    Ok(Body(json!({"card":c})))
                }
            }),
        );
    let tcp = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", tcp.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(tcp, router).await.unwrap() });
    Yoto {
        http: Http::builder().no_proxy().build().unwrap(),
        base,
        token: "test-only".into(),
    }
}

#[tokio::test]
async fn only_dad_and_its_owner_can_start_and_tickets_are_single_use() {
    let tmp = tempfile::tempdir().unwrap();
    let app = fixture(tmp.path());
    let p = playlist(&app);
    let mut h = HeaderMap::new();
    h.insert("origin", ORIGIN.parse().unwrap());
    let client = Client {
        trusted: true,
        address: "192.168.5.8".into(),
    };
    assert!(authorize(&app, "other", &h, &client).is_err());
    assert!(authorize(&app, &p.owner, &HeaderMap::new(), &client).is_err());
    assert!(
        authorize(
            &app,
            &p.owner,
            &h,
            &Client {
                address: "203.0.113.4".into(),
                trusted: true
            }
        )
        .is_err()
    );
    assert!(authorize(&app, &p.owner, &h, &client).is_ok());
    let s = &app.yoto;
    let mut other = p.clone();
    other.id = "b".repeat(32);
    assert_eq!(s.status(&other), None);
    let ticket = s.issue(1, Stage::Approved("fixture".into()));
    assert!(s.take(&ticket, 2).is_err());
    assert!(s.take("not-the-ticket", 1).is_err());
    assert!(s.take(&ticket, 1).is_ok());
    assert!(s.take(&ticket, 1).is_err());
    let login = start(
        Extension(app.clone()),
        Owner(p.owner.clone()),
        Extension(client.clone()),
        h.clone(),
        Input(Start {
            id: p.id,
            revision: 1,
        }),
    )
    .await
    .unwrap()
    .into_http();
    let data: Value =
        serde_json::from_slice(&axum::body::to_bytes(login.into_body(), 4096).await.unwrap())
            .unwrap();
    let u = Url::parse(data["url"].as_str().unwrap()).unwrap();
    assert_eq!(u.origin().ascii_serialization(), LOGIN);
    let args: HashMap<_, _> = u.query_pairs().collect();
    assert_eq!(args["response_mode"], "query");
    assert_eq!(args["code_challenge_method"], "S256");
    assert!(!args["scope"].contains("offline_access"));
    assert!(!u.as_str().contains(data["ticket"].as_str().unwrap()));
    assert!(
        finish(
            Extension(app.clone()),
            Owner(p.owner),
            Extension(client),
            h,
            Input(Return {
                ticket: data["ticket"].as_str().unwrap().into(),
                state: "wrong".into(),
                code: "fixture".into()
            })
        )
        .await
        .is_err()
    );
    assert!(http().is_ok());
}

#[tokio::test]
async fn create_once_then_reorder_append_rotate_and_refuse_external_changes() {
    let tmp = tempfile::tempdir().unwrap();
    let app = fixture(tmp.path());
    let s = app.yoto.settings.as_ref().unwrap();
    let state = Arc::new(Provider::default());
    let api = provider(state.clone()).await;
    let p = playlist(&app);
    *state.card.lock() = Some(json!({"title":"Dad","cardId":"different"}));
    assert!(
        api.sync(&app, s, p.clone(), Images::default())
            .await
            .is_err()
    );
    *state.card.lock() = None;
    let files = Images {
        cover: Some(fixture_image(image::ImageFormat::Jpeg)),
        icons: HashMap::from([(
            p.tracks[0].id.clone(),
            fixture_image(image::ImageFormat::Png),
        )]),
    };
    assert_eq!(api.sync(&app, s, p, files).await.unwrap(), "created");
    let restored = Collection::load(&app.config, &app.catalog.load()).unwrap();
    app.recordings.store(Arc::new(restored));
    assert_eq!(
        api.sync(&app, s, playlist(&app), Images::default())
            .await
            .unwrap(),
        "verified"
    );
    assert_eq!(state.writes.load(SeqCst), 1);
    let mut data = (*app.recordings.load_full()).clone();
    let p = &mut data.playlists[0];
    p.tracks.swap(0, 1);
    p.tracks[1].title = "Renamed".into();
    p.tracks[1].link = new_link();
    p.tracks.push(recording(3));
    p.revision += 1;
    data.publish(&app, None).unwrap();
    assert_eq!(
        api.sync(&app, s, playlist(&app), Images::default())
            .await
            .unwrap(),
        "updated"
    );
    {
        let view = playlist(&app).view(&app);
        assert!(view["cover"].is_string());
        assert!(view["tracks"][0]["icon"].is_null());
        assert!(view["tracks"][2]["icon"].is_null());
        assert_eq!(
            view["tracks"][1]["icon"],
            base64::engine::general_purpose::STANDARD
                .encode(fixture_image(image::ImageFormat::Png))
        );
        let mut remote = state.card.lock();
        let c = remote.as_mut().unwrap();
        assert_eq!(
            c["metadata"]["cover"]["imageL"],
            "https://images.example.test/cover"
        );
        let cs = chapters(c).unwrap();
        assert_eq!(cs.len(), 3);
        assert_eq!(cs[1]["title"], "Renamed");
        assert_eq!(cs[1]["display"]["icon16x16"], "yoto:#icon");
        assert!(
            cs[1]["tracks"][0]["trackUrl"]
                .as_str()
                .unwrap()
                .contains(&playlist(&app).tracks[1].link)
        );
        c["content"]["chapters"][1]["title"] = "Changed elsewhere".into();
    }
    assert!(
        api.sync(&app, s, playlist(&app), Images::default())
            .await
            .is_err()
    );
    *state.card.lock() = None;
    assert!(
        api.sync(&app, s, playlist(&app), Images::default())
            .await
            .is_err()
    );
    assert_eq!(state.writes.load(SeqCst), 2);
}
#[tokio::test]
async fn lost_create_response_is_reconciled_without_a_second_post() {
    let tmp = tempfile::tempdir().unwrap();
    let app = fixture(tmp.path());
    let s = app.yoto.settings.as_ref().unwrap();
    let state = Arc::new(Provider::default());
    state.lose_reply.store(true, SeqCst);
    let api = provider(state.clone()).await;
    assert!(
        api.sync(&app, s, playlist(&app), Images::default())
            .await
            .is_err()
    );
    let saved = state.card.lock().take();
    assert!(
        api.sync(&app, s, playlist(&app), Images::default())
            .await
            .is_err()
    );
    *state.card.lock() = saved;
    assert_eq!(
        api.sync(&app, s, playlist(&app), Images::default())
            .await
            .unwrap(),
        "checked"
    );
    assert_eq!(state.writes.load(SeqCst), 1);
    assert_eq!(
        playlist(&app).yoto.unwrap().card.as_deref(),
        Some("fixture")
    );
}

#[tokio::test]
async fn explicit_rejections_restore_prior_binding_but_uncertain_writes_stay_pending() {
    for status in [400, 401, 403, 422, 429, 408, 500, 503] {
        let tmp = tempfile::tempdir().unwrap();
        let app = fixture(tmp.path());
        let s = app.yoto.settings.as_ref().unwrap();
        let state = Arc::new(Provider::default());
        *state.refuse.lock() = Some(StatusCode::from_u16(status).unwrap());
        let api = provider(state.clone()).await;
        assert!(
            api.sync(&app, s, playlist(&app), Images::default())
                .await
                .is_err()
        );
        let restored = Collection::load(&app.config, &app.catalog.load()).unwrap();
        app.recordings.store(Arc::new(restored));
        let retry = api.sync(&app, s, playlist(&app), Images::default()).await;
        if status == 408 || status >= 500 {
            assert!(retry.is_err());
            assert_eq!(state.writes.load(SeqCst), 1);
            assert_eq!(app.yoto.status(&playlist(&app)), Some("check"));
        } else {
            assert_eq!(retry.unwrap(), "created");
            assert_eq!(state.writes.load(SeqCst), 2);
            let mut data = (*app.recordings.load_full()).clone();
            data.playlists[0].tracks.reverse();
            data.playlists[0].revision += 1;
            data.publish(&app, None).unwrap();
            *state.refuse.lock() = Some(StatusCode::TOO_MANY_REQUESTS);
            assert!(
                api.sync(&app, s, playlist(&app), Images::default())
                    .await
                    .is_err()
            );
            assert_eq!(app.yoto.status(&playlist(&app)), Some("update"));
            assert_eq!(
                api.sync(&app, s, playlist(&app), Images::default())
                    .await
                    .unwrap(),
                "updated"
            );
        }
    }
}

#[tokio::test]
async fn failed_readback_keeps_the_id_and_requires_exact_verification() {
    let tmp = tempfile::tempdir().unwrap();
    let app = fixture(tmp.path());
    let s = app.yoto.settings.as_ref().unwrap();
    let state = Arc::new(Provider::default());
    state.fail_read.store(true, SeqCst);
    let api = provider(state.clone()).await;
    assert!(
        api.sync(&app, s, playlist(&app), Images::default())
            .await
            .is_err()
    );
    let restored = Collection::load(&app.config, &app.catalog.load()).unwrap();
    app.recordings.store(Arc::new(restored));
    let binding = playlist(&app).yoto.unwrap();
    assert_eq!(binding.card.as_deref(), Some("fixture"));
    assert!(binding.applied.is_none());
    let saved = state.card.lock().clone();
    state.card.lock().as_mut().unwrap()["title"] = "Changed".into();
    assert!(
        api.sync(&app, s, playlist(&app), Images::default())
            .await
            .is_err()
    );
    *state.card.lock() = saved;
    assert_eq!(
        api.sync(&app, s, playlist(&app), Images::default())
            .await
            .unwrap(),
        "checked"
    );
    assert_eq!(state.writes.load(SeqCst), 1);
}

#[tokio::test]
async fn display_only_confirmed_icons_across_interrupted_updates() {
    for accepted in [true, false] {
        let tmp = tempfile::tempdir().unwrap();
        let app = fixture(tmp.path());
        let s = app.yoto.settings.as_ref().unwrap();
        let state = Arc::new(Provider::default());
        let api = provider(state.clone()).await;
        api.sync(&app, s, playlist(&app), Images::default())
            .await
            .unwrap();
        if accepted {
            state.lose_reply.store(true, SeqCst);
        } else {
            *state.refuse.lock() = Some(StatusCode::SERVICE_UNAVAILABLE);
        }
        let p = playlist(&app);
        let mut files = Images::default();
        files.icons.insert(
            p.tracks[1].id.clone(),
            fixture_image(image::ImageFormat::Png),
        );
        assert!(api.sync(&app, s, p, files).await.is_err());
        let restored = Collection::load(&app.config, &app.catalog.load()).unwrap();
        app.recordings.store(Arc::new(restored));
        let pending = playlist(&app).view(&app);
        assert_eq!(pending["yoto"], "check");
        assert!(pending["tracks"][1]["icon"].is_null());
        assert_eq!(
            api.sync(&app, s, playlist(&app), Images::default())
                .await
                .unwrap(),
            "checked"
        );
        let after = playlist(&app).view(&app);
        assert_eq!(after["tracks"][1]["icon"].is_string(), accepted);
        assert_eq!(state.writes.load(SeqCst), 2);
    }
}

#[test]
fn original_binding_round_trips_without_new_fields() {
    let bytes = format!(
        r#"{{"card":"fixture","applied":"{}","pending":null}}"#,
        "c".repeat(64)
    );
    let binding: Binding = serde_json::from_str(&bytes).unwrap();
    assert!(binding.valid());
    assert_eq!(serde_json::to_string(&binding).unwrap(), bytes);
}
