use super::*;
use crate::dto::Adoption;
use axum::body::Bytes;
use axum::extract::State;
use serde_json::json;

pub(super) async fn preview(State(app): State<App>) -> Reply {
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
        output["servers"] = Value::Object(groups);
        Ok(output)
    })
    .await
}

pub(super) async fn apply(State(app): State<App>, body: Bytes) -> Reply {
    let input: Adoption = decode(&body)?;
    if !input.confirmed {
        return Err(StatusCode::BAD_REQUEST);
    }
    blocking(move || {
        (app.adopt)(&app.paths, Some(input))?;
        Ok(Value::Null)
    })
    .await
}
