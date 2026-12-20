//! Loopback-only Relay dashboard. The instance lock lives independently of
//! the transaction lock so opening a tab never holds up a CLI sync.
mod browser;
pub mod dto;
mod lifecycle;
mod routes {
    pub(crate) mod overview;
}
mod security;
#[cfg(test)]
mod ui_index;

use axum::{
    body::{to_bytes, Body},
    extract::DefaultBodyLimit,
    http::{header, Request, StatusCode, Uri},
    middleware,
    response::{IntoResponse, Response},
    routing::{get, post},
    Router,
};
use hub_core::{fs::CasFileWriter, permissions::assert_private_file, Error, HostPaths};
use hyper_util::rt::TokioIo;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::net::{TcpListener, TcpStream};

pub type OverviewReader = fn(&HostPaths) -> Result<dto::Overview, Error>;

pub struct Options {
    pub browser: Option<String>,
    pub idle: Option<Duration>,
}

#[derive(Clone)]
struct App {
    paths: Arc<HostPaths>,
    port: u16,
    control: String,
    auth: Arc<Mutex<security::Auth>>,
    overview: OverviewReader,
}

#[cfg(not(feature = "headless-no-ui"))]
async fn asset(uri: Uri) -> Response {
    static FILES: include_dir::Dir = include_dir::include_dir!("$CARGO_MANIFEST_DIR/ui-dist");
    let path = match uri.path() {
        "/" => "index.html",
        path => &path[1..],
    };
    let Some(file) = FILES.get_file(path) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let mime = match path.rsplit('.').next() {
        Some("html") => "text/html; charset=utf-8",
        Some("js") => "text/javascript",
        Some("css") => "text/css",
        Some("woff") => "font/woff",
        Some("woff2") => "font/woff2",
        Some("svg") => "image/svg+xml",
        _ => "application/octet-stream",
    };
    ([(header::CONTENT_TYPE, mime)], file.contents()).into_response()
}

#[cfg(feature = "headless-no-ui")]
async fn asset(_: Uri) -> Response {
    StatusCode::NOT_FOUND.into_response()
}

fn router(app: App) -> Router {
    Router::new()
        .route("/api/v1/auth/bootstrap", post(browser::bootstrap))
        .route("/api/v1/auth/exchange", post(security::exchange))
        .route("/api/v1/auth/heartbeat", post(security::heartbeat))
        .route("/api/v1/auth/close", post(security::close))
        .route("/api/v1/overview", get(routes::overview::overview))
        .route("/api/v1/doctor", get(routes::overview::doctor))
        .fallback_service(get(asset))
        .layer(DefaultBodyLimit::max(4096))
        .layer(middleware::from_fn_with_state(app.clone(), security::guard))
        .with_state(app)
}

#[derive(Serialize, Deserialize)]
struct Metadata {
    port: u16,
    control: String,
}

const META: &str = "run/ui.json";

struct Instance {
    _lock: fs::File,
    metadata: PathBuf,
}

impl Drop for Instance {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.metadata);
    }
}

// The private control token may only mint one-time codes. It never reaches
// the browser. Connect directly to loopback without proxies or redirects.
async fn reuse(paths: &HostPaths, open: bool) -> Result<(u16, browser::Launch), Error> {
    // A concurrent first invocation may still be publishing its metadata.
    let file = paths.destination(Path::new(META))?;
    if file != paths.data_dir().join(META) {
        return Err(Error::PathChanged);
    }
    while !file.try_exists()? {
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_private_file(&file)?;
    let meta: Metadata =
        serde_json::from_slice(&fs::read(file)?).map_err(|_| Error::InvalidState)?;
    let host = format!("127.0.0.1:{}", meta.port);
    let stream = TcpStream::connect(("127.0.0.1", meta.port)).await?;
    let (mut client, conn) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
        .await
        .map_err(|_| Error::InvalidState)?;
    tokio::spawn(conn);
    let req = Request::post("/api/v1/auth/bootstrap")
        .header(header::HOST, &host)
        .header(header::ORIGIN, format!("http://{host}"))
        .header(header::AUTHORIZATION, format!("Bearer {}", meta.control))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(open.to_string()))
        .map_err(|_| Error::InvalidState)?;
    let response = client
        .send_request(req)
        .await
        .map_err(|_| Error::InvalidState)?;
    if !response.status().is_success() {
        return Err(Error::InvalidState);
    }
    let bytes = to_bytes(Body::new(response.into_body()), 1024)
        .await
        .map_err(|_| Error::InvalidState)?;
    let launch = serde_json::from_slice(&bytes).map_err(|_| Error::InvalidState)?;
    Ok((meta.port, launch))
}

pub fn run(paths: HostPaths, options: Options, overview: OverviewReader) -> Result<(), Error> {
    if cfg!(feature = "headless-no-ui") {
        return Err(std::io::Error::other("This build does not include the dashboard").into());
    }
    tokio::runtime::Runtime::new()?.block_on(serve(paths, options, overview))
}

async fn serve(paths: HostPaths, options: Options, overview: OverviewReader) -> Result<(), Error> {
    let run = paths.data_dir().join("run");
    let open = options.browser.as_deref() != Some("none");
    let launcher = move |url: &str| browser::launch(options.browser.as_deref(), url);
    let lock = paths.open_ui_lock()?;
    match lock.try_lock() {
        Ok(()) => (),
        Err(fs::TryLockError::WouldBlock) => {
            let (port, launch) = tokio::time::timeout(Duration::from_secs(3), reuse(&paths, open))
                .await
                .map_err(|_| Error::LockBusy)??;
            launch.present(&run, port, launcher);
            return Ok(());
        }
        Err(fs::TryLockError::Error(e)) => return Err(e.into()),
    }
    let _instance = Instance {
        _lock: lock,
        metadata: paths.data_dir().join(META),
    };
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let port = listener.local_addr()?.port();
    let app = App {
        paths: Arc::new(paths),
        port,
        control: security::random::<32>()?,
        auth: Arc::new(Mutex::new(security::Auth::new(options.idle))),
        overview,
    };
    let metadata = serde_json::to_vec(&Metadata {
        port,
        control: app.control.clone(),
    })
    .unwrap();
    CasFileWriter::update_data(&app.paths, Path::new(META), |_| Ok(metadata.clone()))?;
    let launch = browser::issue(&app, open)?;
    // Browser lookup can block. Keep serving requests and expiring tickets
    // even if the OS launcher has not returned yet.
    std::thread::spawn(move || launch.present(&run, port, launcher));
    let server = axum::serve(listener, router(app.clone()));
    let mut timer = tokio::time::interval(Duration::from_millis(250));
    // Drop the listener on expiry even when a client keeps a connection open.
    tokio::select! {
        result = server => result?,
        result = tokio::signal::ctrl_c() => result?,
        _ = async {
            loop {
                timer.tick().await;
                if app.auth.lock().unwrap().expire(Instant::now()) { break; }
            }
        } => (),
    }
    Ok(())
}

#[cfg(test)]
mod tests;
