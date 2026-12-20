mod adopt;
mod eject;
mod mcp;
pub(crate) mod overview;
mod secrets;
mod skills;
mod sync;

use crate::App;
use axum::{
    http::StatusCode,
    routing::{get, post},
    Json, Router,
};
use hub_core::{
    adopt::Document, config::Kind, fs::ProcessLock, state::HarnessId, Error, HostPaths,
};
use serde_json::Value;
use std::collections::BTreeSet;
use toml_edit::{Array, Item, TableLike};

pub(super) fn editor() -> Router<App> {
    // A complete collision batch must fit in a single atomic review.
    let batch = axum::extract::DefaultBodyLimit::max(128 * 1024);
    Router::new()
        .route("/api/v1/sync/preview", post(sync::preview).layer(batch))
        .route("/api/v1/sync/apply", post(sync::apply).layer(batch))
        .route("/api/v1/sync/rollback", post(sync::rollback))
        .route("/api/v1/eject", post(eject::run))
        .route(
            "/api/v1/mcp",
            get(mcp::list)
                .post(mcp::change)
                .put(mcp::change)
                .delete(mcp::change),
        )
        .route(
            "/api/v1/secrets",
            post(secrets::change).delete(secrets::change),
        )
        .route("/api/v1/skills", get(skills::list).patch(skills::change))
        .route("/api/v1/adopt", get(adopt::preview).post(adopt::apply))
}

type Reply = Result<Json<Value>, StatusCode>;

// Never use a parser's diagnostic as an HTTP response. Even field names
// and malformed JSON may contain accidentally pasted credentials.
fn decode<T: serde::de::DeserializeOwned>(body: &[u8]) -> Result<T, StatusCode> {
    serde_json::from_slice(body).map_err(|_| StatusCode::BAD_REQUEST)
}

async fn blocking(work: impl FnOnce() -> Result<Value, Error> + Send + 'static) -> Reply {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .map(Json)
        .map_err(|err| match err {
            Error::LockBusy
            | Error::ConcurrentWrite
            | Error::InvalidCollision
            | Error::SkillConflict => StatusCode::CONFLICT,
            _ => StatusCode::UNPROCESSABLE_ENTITY,
        })
}

struct Configs {
    hub: Document,
    mcp: Document,
    enabled: BTreeSet<HarnessId>,
    guard: Option<ProcessLock>,
}
impl Configs {
    fn open(paths: &HostPaths, write: bool) -> Result<Self, Error> {
        paths.check_secret_paths()?;
        let mut hub = Document::load(paths.config_dir(), Kind::Hub)?;
        hub_adapters::skills::guard_config(paths, &hub.config)?;
        let guard = if write {
            Some(ProcessLock::try_lock(paths)?)
        } else {
            ProcessLock::try_existing(paths)?
        };
        hub.verify()?;
        let mcp = Document::load(paths.config_dir(), Kind::Mcp)?;
        let enabled = hub_core::adopt::enabled(&mut hub.config, &mcp.config)?;
        Ok(Self {
            hub,
            mcp,
            enabled,
            guard,
        })
    }

    fn save(&self, paths: &HostPaths) -> Result<Value, Error> {
        paths.create_config_dir()?;
        self.hub.verify()?;
        self.mcp.verify()?;
        self.hub.save()?;
        self.mcp.save()?;
        Ok(Value::Null)
    }
}

fn targets(ids: &[HarnessId]) -> Item {
    toml_edit::value(ids.iter().map(|id| id.name()).collect::<Array>())
}

// Preserve inline comments, whitespace, original quotes and array layout
// whenever a field does not change.
fn set(table: &mut dyn TableLike, key: &str, mut next: Item) {
    if let Some(old) = table.get_mut(key) {
        if let (Some(a), Some(b)) = (old.as_value(), next.as_value_mut()) {
            if a.as_str().is_some() && a.as_str() == b.as_str()
                || a.as_bool().is_some() && a.as_bool() == b.as_bool()
                || a.as_array().zip(b.as_array()).is_some_and(|(x, y)| {
                    x.iter()
                        .map(|v| v.as_str())
                        .eq(y.iter().map(|v| v.as_str()))
                })
            {
                return;
            }
            *b.decor_mut() = a.decor().clone();
        }
        *old = next;
    } else {
        table.insert(key, next);
    }
}

// TableLike::insert converts a table to an inline value when its parent is
// inline. The generic entry API would leave an unserializable child there.
fn child<'a>(parent: &'a mut dyn TableLike, key: &str) -> &'a mut dyn TableLike {
    if !parent.contains_key(key) {
        parent.insert(key, Item::Table(toml_edit::Table::new()));
    }
    parent
        .get_mut(key)
        .and_then(Item::as_table_like_mut)
        .expect("validated configuration table")
}

/// The UI edits the enabled portion of the selection. Leave inherited lists
/// and exclusions alone on a no-op, including their spelling and trivia.
fn retarget(
    table: &mut dyn TableLike,
    before: &BTreeSet<HarnessId>,
    enabled: &BTreeSet<HarnessId>,
    selection: &[HarnessId],
) {
    let added: Vec<_> = selection
        .iter()
        .filter(|id| enabled.contains(id) && !before.contains(id))
        .copied()
        .collect();
    let removed: Vec<_> = before
        .intersection(enabled)
        .filter(|id| !selection.contains(id))
        .copied()
        .collect();
    if added.is_empty() && removed.is_empty() {
        return;
    }
    let remove = |list: &mut Array, ids: &[HarnessId]| {
        for index in (0..list.len()).rev() {
            if ids
                .iter()
                .any(|id| Some(id.name()) == list.get(index).and_then(|v| v.as_str()))
            {
                list.remove(index);
            }
        }
    };
    if let Some(list) = table.get_mut("exclude").and_then(Item::as_array_mut) {
        remove(list, &added);
    }
    if let Some(list) = table.get_mut("harnesses").and_then(Item::as_array_mut) {
        remove(list, &removed);
        for id in added {
            if !list.iter().any(|v| v.as_str() == Some(id.name())) {
                list.push(id.name());
            }
        }
    } else {
        let next: Vec<_> = before
            .iter()
            .filter(|id| !removed.contains(id))
            .copied()
            .chain(added)
            .collect();
        set(table, "harnesses", targets(&next));
    }
}
