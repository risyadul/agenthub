use crate::{
    dto::{Diagnostic, Doctor},
    App,
};
use axum::{extract::State, http::StatusCode, Json};
use hub_core::{doctor, redact};
use serde_json::{json, Value};

type Reply = Result<Json<Value>, StatusCode>;

pub(crate) async fn overview(State(app): State<App>) -> Reply {
    tokio::task::spawn_blocking(move || {
        let snapshot = (app.overview)(&app.paths).map_err(|err| match err {
            hub_core::Error::LockBusy => StatusCode::SERVICE_UNAVAILABLE,
            _ => StatusCode::CONFLICT,
        })?;
        Ok(Json(redact::json(&json!(snapshot))))
    })
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
}

pub(crate) async fn doctor(State(app): State<App>) -> Reply {
    tokio::task::spawn_blocking(move || {
        let report = doctor::inspect(&app.paths);
        let result = Doctor {
            clean: report.clean(),
            diagnostics: report
                .diagnostics
                .into_iter()
                .map(|d| Diagnostic {
                    code: d.code.into(),
                    source: d.source,
                    message: d.message.into(),
                    hint: d.hint,
                })
                .collect(),
        };
        Json(redact::json(&json!(result)))
    })
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}
