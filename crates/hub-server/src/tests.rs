use super::*;
use axum::{
    body::{to_bytes, Body},
    http::Request,
};
use hub_core::permissions::assert_private_file;
use hub_core::HostEnv;
use serde_json::{json, Value};
use std::fs;
use tower::ServiceExt;

async fn check(app: &App, request: Request<Body>, status: u16) -> String {
    let response = router(app.clone()).oneshot(request).await.unwrap();
    assert_eq!(response.status(), status);
    let headers = response.headers();
    assert!(!headers.contains_key("set-cookie"));
    assert!(!headers.contains_key("access-control-allow-origin"));
    assert!(headers["content-security-policy"]
        .to_str()
        .unwrap()
        .contains("default-src 'self'"));
    String::from_utf8(to_bytes(response.into_body(), 4096).await.unwrap().to_vec()).unwrap()
}

#[tokio::test]
async fn guarded_bootstrap_replay_expiry_and_private_launcher() {
    let home = tempfile::tempdir().unwrap();
    let paths = HostPaths::resolve(&HostEnv::isolated(home.path())).unwrap();
    let runtime = Arc::new(Runtime::open(&paths).unwrap());
    let run = paths.data_dir().join("run");
    assert!(!run.starts_with(paths.config_dir()));
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        assert_eq!(run.metadata().unwrap().mode() & 0o777, 0o700);
    }
    let app = App {
        paths: Arc::new(paths),
        port: 4012,
        runtime,
        auth: Arc::new(Mutex::new(security::Auth::new(None))),
        overview: |_| Ok(dto::Overview::default()),
        adopt: |_, _| Ok(Default::default()),
        transactions: |paths, _| {
            let _guard = hub_core::fs::ProcessLock::try_existing(paths)?;
            Ok(Default::default())
        },
    };
    let launch = browser::issue(&app, true).unwrap();
    let file = fs::read_dir(&run)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .find(|p| p.extension().is_some_and(|x| x == "html"))
        .unwrap();
    assert_private_file(&file).unwrap();
    let html = fs::read_to_string(&file).unwrap();
    let nonce = html
        .split_once("#nonce=")
        .unwrap()
        .1
        .split('"')
        .next()
        .unwrap();
    assert_eq!(nonce.len(), 32);
    launch.present(&run, 4012, |url| {
        assert!(!url.contains(nonce));
        assert!(url.starts_with("file:") && url.ends_with(".html"));
        true
    });
    let host = "127.0.0.1:4012";
    for bad in [
        "evil.attacker",
        "localhost:4012",
        "127.0.0.1:4013",
        "[::1]:80",
        "[::1]:4012",
    ] {
        check(
            &app,
            Request::get("/")
                .header("host", bad)
                .body(Body::empty())
                .unwrap(),
            421,
        )
        .await;
    }
    check(
        &app,
        Request::get("/api/v1/overview")
            .header("host", host)
            .body(Body::empty())
            .unwrap(),
        401,
    )
    .await;
    let exchange = |origin: &str, site: &str, mime: &str| {
        Request::post("/api/v1/auth/exchange")
            .header("host", host)
            .header("origin", origin)
            .header("sec-fetch-site", site)
            .header("x-agenthub-csrf", "1")
            .header("content-type", mime)
            .body(Body::from(json!({"nonce":nonce}).to_string()))
            .unwrap()
    };
    let origin = "http://127.0.0.1:4012";
    check(
        &app,
        exchange("http://[::1]:4012", "same-origin", "application/json"),
        403,
    )
    .await;
    let mut missing = exchange(origin, "same-origin", "application/json");
    missing.headers_mut().remove("origin");
    check(&app, missing, 403).await;
    let mut duplicate = exchange(origin, "same-origin", "application/json");
    duplicate
        .headers_mut()
        .append("host", "evil.attacker".parse().unwrap());
    check(&app, duplicate, 421).await;
    check(
        &app,
        exchange("https://evil.attacker", "same-origin", "application/json"),
        403,
    )
    .await;
    check(
        &app,
        exchange(origin, "cross-site", "application/json"),
        403,
    )
    .await;
    check(&app, exchange(origin, "same-site", "application/json"), 403).await;
    check(&app, exchange(origin, "same-origin", "text/plain"), 415).await;
    let valid = || exchange(origin, "same-origin", "application/json");
    let body: Value = serde_json::from_str(&check(&app, valid(), 200).await).unwrap();
    assert_eq!(body["session_token"].as_str().unwrap().len(), 64);
    let session = body["session_token"].as_str().unwrap();
    for path in ["heartbeat", "close"] {
        let req = Request::post(format!("/api/v1/auth/{path}"))
            .header("host", host)
            .header("origin", origin)
            .header("x-agenthub-csrf", "1")
            .header("content-type", "application/json")
            .header("authorization", format!("Bearer {session}"))
            .body(Body::from(r#"{"tab_id":"test"}"#))
            .unwrap();
        check(&app, req, 204).await;
    }
    let admin = Request::post("/api/v1/auth/bootstrap")
        .header("host", host)
        .header("origin", origin)
        .header("x-agenthub-csrf", "1")
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {session}"))
        .body(Body::from("true"))
        .unwrap();
    check(&app, admin, 405).await;
    assert!(!file.exists());
    check(&app, valid(), 401).await;
    browser::issue(&app, true).unwrap();
    let mut auth = app.auth.lock().unwrap();
    let deadline = auth.pending[0].expires;
    auth.expire(deadline);
    assert!(auth.pending.is_empty());
    assert!(!fs::read_dir(run)
        .unwrap()
        .flatten()
        .any(|e| e.path().extension().is_some_and(|x| x == "html")));
}

#[cfg(unix)]
#[test]
fn runtime_cannot_redirect_into_configuration() {
    let home = tempfile::tempdir().unwrap();
    let paths = HostPaths::resolve(&HostEnv::isolated(home.path())).unwrap();
    paths.create_config_dir().unwrap();
    paths.create_data_dir().unwrap();
    std::os::unix::fs::symlink(paths.config_dir(), paths.data_dir().join("run")).unwrap();
    assert!(paths.open_ui_lock().is_err());
    assert_eq!(fs::read_dir(paths.config_dir()).unwrap().count(), 0);
}

fn owner(home: &tempfile::TempDir) -> App {
    let paths = HostPaths::resolve(&HostEnv::isolated(home.path())).unwrap();
    let runtime = Runtime::open(&paths).unwrap();
    assert!(runtime.try_own().unwrap());
    App {
        paths: Arc::new(paths),
        port: 4012,
        runtime: Arc::new(runtime),
        auth: Arc::new(Mutex::new(security::Auth::new(None))),
        overview: |_| Ok(dto::Overview::default()),
        adopt: |_, _| Ok(Default::default()),
        transactions: |paths, _| {
            let _guard = hub_core::fs::ProcessLock::try_existing(paths)?;
            Ok(Default::default())
        },
    }
}

#[cfg(unix)]
#[test]
fn ticket_cleanup_stays_with_pinned_parent_and_published_inode() {
    let home = tempfile::tempdir().unwrap();
    let app = owner(&home);
    app.paths.create_config_dir().unwrap();
    let run = app.paths.data_dir().join("run");
    let moved = run.with_file_name("saved");
    for _ in 0..2 {
        browser::issue(&app, true).unwrap();
    }
    let html: Vec<_> = fs::read_dir(&run)
        .unwrap()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "html"))
        .map(|e| e.file_name())
        .collect();
    fs::rename(run.join(&html[0]), run.join("old")).unwrap();
    fs::write(run.join(&html[0]), b"replacement").unwrap();
    fs::rename(&run, &moved).unwrap();
    std::os::unix::fs::symlink(app.paths.config_dir(), &run).unwrap();
    for name in &html {
        fs::write(app.paths.config_dir().join(name), b"sentinel").unwrap();
    }
    app.auth.lock().unwrap().pending.clear();
    assert_eq!(fs::read(moved.join(&html[0])).unwrap(), b"replacement");
    assert!(!moved.join(&html[1]).exists());
    for name in &html {
        assert_eq!(
            fs::read(app.paths.config_dir().join(name)).unwrap(),
            b"sentinel"
        );
    }
}

#[tokio::test]
async fn reuse_retries_against_new_generation_and_launches_private_file() {
    let home = tempfile::tempdir().unwrap();
    let app = owner(&home);
    let stale = rendezvous::Instance::publish(&app).unwrap();
    let client = Runtime::open(&app.paths).unwrap();
    let requesting = || {
        app.runtime
            .names()
            .unwrap()
            .iter()
            .any(|n| n.to_string_lossy().starts_with("ui-request-"))
    };
    let publish = async {
        while !requesting() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let mut live = rendezvous::Instance::publish(&app).unwrap();
        drop(stale);
        while app.auth.lock().unwrap().pending.is_empty() {
            live.poll(&app);
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        live
    };
    let (_live, result) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(publish, rendezvous::reuse(&client, &app.paths, true))
    })
    .await
    .unwrap();
    let (port, launch) = result.unwrap();
    assert_eq!(port, app.port);
    let mut called = false;
    launch.present(&app.paths.data_dir().join("run"), port, |url| {
        let path = url::Url::parse(url).unwrap().to_file_path().unwrap();
        assert_private_file(&path).unwrap();
        called = true;
        true
    });
    assert!(called);
    app.auth.lock().unwrap().pending.clear();
    assert!(!requesting());
}

mod editor;
