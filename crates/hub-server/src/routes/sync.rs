use super::*;
use crate::dto::{Decision, Operation};
use axum::{body::Bytes, extract::State};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Sync {
    #[serde(default)]
    confirmed: bool,
    revision: Option<String>,
    #[serde(default)]
    resolutions: Vec<Decision>,
}

pub(super) async fn preview(State(app): State<App>, body: Bytes) -> Reply {
    sync(app, body, true).await
}
pub(super) async fn apply(State(app): State<App>, body: Bytes) -> Reply {
    sync(app, body, false).await
}

async fn sync(app: App, body: Bytes, dry: bool) -> Reply {
    let input: Sync = decode(&body)?;
    if !dry && !input.confirmed {
        return Err(StatusCode::BAD_REQUEST);
    }
    execute(
        app,
        Operation::Sync {
            dry,
            revision: input.revision,
            decisions: input.resolutions,
        },
    )
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rollback {
    confirmed: bool,
    transaction_id: Option<String>,
    secrets_policy: Option<String>,
    #[serde(default)]
    confirm_plaintext: bool,
}

pub(super) async fn rollback(State(app): State<App>, body: Bytes) -> Reply {
    let input: Rollback = decode(&body)?;
    let plaintext = match input.secrets_policy.as_deref() {
        None | Some("env-placeholders") => false,
        Some("materialize-plaintext") => true,
        _ => return Err(StatusCode::BAD_REQUEST),
    };
    if !input.confirmed || input.confirm_plaintext != plaintext {
        return Err(StatusCode::BAD_REQUEST);
    }
    execute(
        app,
        Operation::Rollback {
            tx: input.transaction_id,
            plaintext,
        },
    )
    .await
}

pub(super) async fn execute(app: App, operation: Operation) -> Reply {
    let plaintext = matches!(
        operation,
        Operation::Rollback {
            plaintext: true,
            ..
        } | Operation::Eject {
            policy: hub_core::eject::Policy::Plaintext,
            ..
        }
    );
    let eject = matches!(operation, Operation::Eject { .. });
    blocking(move || {
        let mut result = (app.transactions)(&app.paths, operation)?;
        if plaintext {
            result.notices.push("Plaintext requires restricted files (0600 or current user only). Future backups may contain credentials. Protect backups and rotate exposed credentials.".into());
        }
        if eject {
            result.notices.push("GUI apps may not inherit shell exports. Set variables in the OS user environment or launch the harness from that terminal.".into());
        }
        Ok(serde_json::json!(result))
    }).await
}
