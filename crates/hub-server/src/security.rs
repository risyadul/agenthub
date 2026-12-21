use crate::{
    browser::Ticket,
    dto::{Exchange, Session, Tab},
    lifecycle::Lifecycle,
    App,
};
use axum::{
    extract::{Request, State},
    http::{header, HeaderMap, Method, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
    Json,
};
use std::time::{Duration, Instant};
use subtle::ConstantTimeEq;

pub(crate) struct Auth {
    pub pending: Vec<Ticket>,
    pub sessions: Vec<String>,
    pub previews: std::collections::BTreeMap<usize, (String, hub_core::adopt::Review)>,
    pub life: Lifecycle,
}

impl Auth {
    pub fn new(idle: Option<Duration>) -> Self {
        Self {
            pending: vec![],
            sessions: vec![],
            previews: Default::default(),
            life: Lifecycle::new(Instant::now(), idle),
        }
    }

    pub fn expire(&mut self, now: Instant) -> bool {
        self.pending.retain(|t| now < t.expires);
        self.life.expired(now)
    }
}

pub(crate) fn random<const N: usize>() -> Result<String, hub_core::Error> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).map_err(|_| std::io::Error::other("Randomness unavailable"))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

fn single<'a>(headers: &'a HeaderMap, key: &str) -> Result<Option<&'a str>, StatusCode> {
    let mut values = headers.get_all(key).iter();
    let first = values
        .next()
        .map(|v| v.to_str())
        .transpose()
        .map_err(|_| StatusCode::FORBIDDEN)?;
    if values.next().is_some() {
        return Err(StatusCode::FORBIDDEN);
    }
    Ok(first)
}

#[derive(Clone, Copy)]
pub(crate) struct SessionIndex(pub usize);

fn authorize(app: &App, req: &mut Request) -> Result<(), StatusCode> {
    let headers = req.headers();
    let host = single(headers, "host")
        .ok()
        .flatten()
        .ok_or(StatusCode::MISDIRECTED_REQUEST)?;
    let authority = format!("127.0.0.1:{}", app.port);
    if host != authority {
        return Err(StatusCode::MISDIRECTED_REQUEST);
    }
    if req.uri().authority().is_some_and(|a| a.as_str() != host) {
        return Err(StatusCode::MISDIRECTED_REQUEST);
    }
    let path = req.uri().path();
    if !path.starts_with("/api/") {
        return Ok(());
    }
    let origin = single(headers, "origin")?;
    let write = !matches!(*req.method(), Method::GET | Method::HEAD);
    if single(headers, "sec-fetch-site")?.is_some_and(|s| s != "same-origin")
        || origin.is_some_and(|s| s != format!("http://{authority}"))
        || (write && origin.is_none())
    {
        return Err(StatusCode::FORBIDDEN);
    }
    if write
        && !single(headers, "content-type")?.is_some_and(|s| {
            s.split(';')
                .next()
                .unwrap_or_default()
                .trim()
                .eq_ignore_ascii_case("application/json")
        })
    {
        return Err(StatusCode::UNSUPPORTED_MEDIA_TYPE);
    }
    if write && single(headers, "x-agenthub-csrf")? != Some("1") {
        return Err(StatusCode::FORBIDDEN);
    }
    if path == "/api/v1/auth/exchange" {
        return Ok(());
    }
    let bearer = single(headers, "authorization")?
        .and_then(|h| h.strip_prefix("Bearer "))
        .ok_or(StatusCode::UNAUTHORIZED)?;
    let matches = |token: &str| bool::from(token.as_bytes().ct_eq(bearer.as_bytes()));
    let mut auth = app.auth.lock().unwrap();
    let session = auth
        .sessions
        .iter()
        .position(|s| matches(s))
        .ok_or(StatusCode::UNAUTHORIZED)?;
    if !path.starts_with("/api/v1/auth/") {
        auth.life.interact(Instant::now());
    }
    req.extensions_mut().insert(SessionIndex(session));
    Ok(())
}

pub(crate) async fn guard(State(app): State<App>, mut req: Request, next: Next) -> Response {
    let mut response = match authorize(&app, &mut req) {
        Ok(()) => next.run(req).await,
        Err(code) => code.into_response(),
    };
    let h = response.headers_mut();
    h.insert(header::CONTENT_SECURITY_POLICY, "default-src 'self'; object-src 'none'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'".parse().unwrap());
    h.insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    h.insert(header::REFERRER_POLICY, "no-referrer".parse().unwrap());
    h.insert(header::X_CONTENT_TYPE_OPTIONS, "nosniff".parse().unwrap());
    response
}

pub(crate) async fn exchange(
    State(app): State<App>,
    Json(input): Json<Exchange>,
) -> Result<Json<Session>, StatusCode> {
    let mut auth = app.auth.lock().unwrap();
    let now = Instant::now();
    let index = auth
        .pending
        .iter()
        .position(|t| {
            now < t.expires && bool::from(t.nonce.as_bytes().ct_eq(input.nonce.as_bytes()))
        })
        .ok_or(StatusCode::UNAUTHORIZED)?;
    drop(auth.pending.swap_remove(index));
    let session_token = random::<32>().map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    auth.sessions.push(session_token.clone());
    auth.life.opening(now);
    Ok(Json(Session { session_token }))
}

pub(crate) async fn heartbeat(State(app): State<App>, Json(tab): Json<Tab>) -> StatusCode {
    if tab.tab_id.is_empty() || tab.tab_id.len() > 128 {
        return StatusCode::BAD_REQUEST;
    }
    app.auth
        .lock()
        .unwrap()
        .life
        .heartbeat(tab.tab_id, Instant::now());
    StatusCode::NO_CONTENT
}

pub(crate) async fn close(State(app): State<App>, Json(tab): Json<Tab>) -> StatusCode {
    app.auth
        .lock()
        .unwrap()
        .life
        .close(&tab.tab_id, Instant::now());
    StatusCode::NO_CONTENT
}
