use crate::{
    dto::{Diagnostic, Doctor, Overview},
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
        Ok(Json(redacted_overview(&snapshot)))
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

// Give each masked assignment a stable label within this response. Detect
// masking after structural redaction, including context-sensitive array rules.
// Raw names are only lookup keys and never copied back into the output.
fn redacted_overview(snapshot: &Overview) -> Value {
    let mut output = redact::json(&json!(snapshot));
    let mut masked = std::collections::BTreeMap::new();
    for (i, row) in snapshot.harnesses.iter().enumerate() {
        for (field, names) in [
            ("servers", &row.servers),
            ("skills", &row.skills),
            ("pending", &row.pending),
        ] {
            for (j, name) in names.iter().enumerate() {
                let label = &mut output["harnesses"][i][field][j];
                if label.as_str() != Some(name) || name.starts_with(redact::MASK) {
                    let next = masked.len() + 1;
                    let index = masked.entry(name).or_insert(next);
                    *label = Value::String(format!("{}#{index}", redact::MASK));
                }
            }
        }
    }
    output
}
