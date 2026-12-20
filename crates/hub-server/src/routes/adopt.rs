use super::*;
use crate::dto::Adoption;
use crate::security::{random, SessionIndex};
use axum::body::Bytes;
use axum::{extract::State, Extension};
use serde_json::json;

pub(super) async fn preview(
    State(app): State<App>,
    Extension(session): Extension<SessionIndex>,
) -> Reply {
    blocking(move || {
        let _guard = ProcessLock::try_existing(&app.paths)?;
        let plan = (app.adopt)(&app.paths, None)?;
        // The keys of this validated map are exact server names. They may
        // themselves be called "env" or "headers", so redact each group separately.
        let mut output = hub_core::redact::json(
            &json!({"skills":plan.skills,"dangling":plan.dangling,"rotate":plan.rotate}),
        );
        let mut groups = serde_json::Map::new();
        for (name, rows) in plan.servers {
            groups.insert(name, hub_core::redact::json(&json!(rows)));
        }
        let id = random::<16>()?;
        output["preview_id"] = json!(id);
        app.auth
            .lock()
            .unwrap()
            .previews
            .insert(session.0, (id, plan.review));
        output["servers"] = Value::Object(groups);
        Ok(output)
    })
    .await
}

pub(super) async fn apply(
    State(app): State<App>,
    Extension(session): Extension<SessionIndex>,
    body: Bytes,
) -> Reply {
    let mut input: Adoption = decode(&body)?;
    if !input.confirmed
        || (input.servers.is_empty() && input.skills.is_empty() && input.cleanup.is_empty())
    {
        return Err(StatusCode::BAD_REQUEST);
    }
    {
        let mut auth = app.auth.lock().unwrap();
        if auth
            .previews
            .get(&session.0)
            .is_none_or(|(id, _)| id != &input.preview_id)
        {
            return Err(StatusCode::CONFLICT);
        }
        input.review = auth.previews.remove(&session.0).unwrap().1;
    }
    blocking(move || {
        // Check before the first possible disk write, even lock creation.
        {
            let _guard = ProcessLock::try_existing(&app.paths)?;
            let current = (app.adopt)(&app.paths, None).map_err(|_| Error::ConcurrentWrite)?;
            if current.review != input.review {
                return Err(Error::ConcurrentWrite);
            }
        }
        (app.adopt)(&app.paths, Some(input))?;
        Ok(Value::Null)
    })
    .await
}
