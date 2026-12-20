//! Loopback-only Relay dashboard. The instance lock lives independently of
//! the transaction lock so opening a tab never holds up a CLI sync.
mod browser;
pub mod dto;
mod lifecycle;
mod rendezvous;
mod routes;
mod security;
#[cfg(test)]
mod ui_index;

use axum::{
    extract::DefaultBodyLimit,
    http::{StatusCode, Uri},
    middleware,
    response::{IntoResponse, Response},
    routing::{get, post},
    Router,
};
use hub_core::{permissions::ui::Runtime, Error, HostPaths};
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::net::TcpListener;

pub type Transactions = fn(&HostPaths, dto::Operation) -> Result<dto::Review, Error>;
pub type Adopter = fn(&HostPaths, Option<dto::Adoption>) -> Result<hub_core::adopt::Preview, Error>;
pub type OverviewReader = fn(&HostPaths) -> Result<dto::Overview, Error>;

pub struct Options {
    pub browser: Option<String>,
    pub idle: Option<Duration>,
}

#[derive(Clone)]
struct App {
    paths: Arc<HostPaths>,
    port: u16,
    runtime: Arc<Runtime>,
    auth: Arc<Mutex<security::Auth>>,
    overview: OverviewReader,
    adopt: Adopter,
    transactions: Transactions,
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
    ([(axum::http::header::CONTENT_TYPE, mime)], file.contents()).into_response()
}

#[cfg(feature = "headless-no-ui")]
async fn asset(_: Uri) -> Response {
    StatusCode::NOT_FOUND.into_response()
}

fn router(app: App) -> Router {
    routes::editor()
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

pub fn run(
    paths: HostPaths,
    options: Options,
    overview: OverviewReader,
    adopt: Adopter,
    transactions: Transactions,
) -> Result<(), Error> {
    if cfg!(feature = "headless-no-ui") {
        return Err(std::io::Error::other("This build does not include the dashboard").into());
    }
    tokio::runtime::Runtime::new()?.block_on(serve(paths, options, overview, adopt, transactions))
}

async fn serve(
    paths: HostPaths,
    options: Options,
    overview: OverviewReader,
    adopt: Adopter,
    transactions: Transactions,
) -> Result<(), Error> {
    let run = paths.data_dir().join("run");
    let open = options.browser.as_deref() != Some("none");
    let launcher = move |url: &str| browser::launch(options.browser.as_deref(), url);
    let runtime = Arc::new(Runtime::open(&paths)?);
    if !runtime.try_own()? {
        let (port, launch) = tokio::time::timeout(
            Duration::from_secs(3),
            rendezvous::reuse(&runtime, &paths, open),
        )
        .await
        .map_err(|_| Error::LockBusy)??;
        launch.present(&run, port, launcher);
        return Ok(());
    }
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let port = listener.local_addr()?.port();
    let app = App {
        paths: Arc::new(paths),
        port,
        runtime,
        auth: Arc::new(Mutex::new(security::Auth::new(options.idle))),
        overview,
        adopt,
        transactions,
    };
    let mut instance = rendezvous::Instance::publish(&app)?;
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
                instance.poll(&app);
                if app.auth.lock().unwrap().expire(Instant::now()) { break; }
            }
        } => (),
    }
    Ok(())
}

#[cfg(test)]
mod tests;
