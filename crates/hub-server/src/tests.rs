use super::*;
use hub_core::HostEnv;
use serde_json::{json, Value};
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
    let _lock = paths.open_ui_lock().unwrap();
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
        control: security::random::<32>().unwrap(),
        auth: Arc::new(Mutex::new(security::Auth::new(None))),
        overview: |_| Ok(dto::Overview::default()),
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
            .header("content-type", "application/json")
            .header("authorization", format!("Bearer {session}"))
            .body(Body::from(r#"{"tab_id":"test"}"#))
            .unwrap();
        check(&app, req, 204).await;
    }
    let admin = Request::post("/api/v1/auth/bootstrap")
        .header("host", host)
        .header("origin", origin)
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {session}"))
        .body(Body::from("true"))
        .unwrap();
    check(&app, admin, 401).await;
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
