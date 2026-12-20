use super::*;
use axum::{body::Bytes, extract::State};
use hub_core::eject::Policy;
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Eject {
    dry_run: bool,
    server: Option<String>,
    secrets_policy: Option<String>,
    #[serde(default)]
    copy_skills: bool,
    #[serde(default)]
    confirmed: bool,
    revision: Option<String>,
    #[serde(default)]
    confirm_plaintext: bool,
}

pub(super) async fn run(State(app): State<App>, body: Bytes) -> Reply {
    let input: Eject = decode(&body)?;
    let policy = match input.secrets_policy.as_deref() {
        None | Some("env-placeholders") => Policy::Environment,
        Some("omit") => Policy::Omit,
        Some("materialize-plaintext") => Policy::Plaintext,
        _ => return Err(StatusCode::BAD_REQUEST),
    };
    if (!input.dry_run && !input.confirmed)
        || input.confirm_plaintext != (!input.dry_run && policy == Policy::Plaintext)
    {
        return Err(StatusCode::BAD_REQUEST);
    }
    sync::execute(
        app,
        crate::dto::Operation::Eject {
            dry: input.dry_run,
            revision: input.revision,
            server: input.server,
            copy: input.copy_skills,
            policy,
        },
    )
    .await
}
