use super::*;
use axum::body::Bytes;
use axum::{
    extract::State,
    http::{Method, Uri},
};
use hub_core::config::validate_id;
use hub_secrets::{FileSecretStore, SecretStore, SecretValue};
use serde::{Deserialize, Deserializer};
use std::collections::BTreeMap;
use zeroize::Zeroizing;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Credential {
    id: String,
    key: String,
    #[serde(default, deserialize_with = "private")]
    value: Option<Zeroizing<String>>,
}

// Install the drop guard before deserializing any subsequent field.
fn private<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Zeroizing<String>>, D::Error> {
    String::deserialize(d).map(Zeroizing::new).map(Some)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Stage {
    editor: super::mcp::Editor,
    create: bool,
    replacements: Vec<Replacement>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Replacement {
    key: String,
    #[serde(deserialize_with = "private")]
    value: Option<Zeroizing<String>>,
}

pub(super) async fn change(State(app): State<App>, method: Method, uri: Uri, body: Bytes) -> Reply {
    if let Some(query) = uri.query() {
        if method != Method::POST || query != "stage" {
            return Err(StatusCode::BAD_REQUEST);
        }
        let stage: Stage = decode(&Zeroizing::new(Vec::from(body)))?;
        if stage.replacements.is_empty() {
            return Err(StatusCode::BAD_REQUEST);
        }
        let method = if stage.create {
            Method::POST
        } else {
            Method::PUT
        };
        return blocking(move || {
            let mut replacements = BTreeMap::new();
            for input in stage.replacements {
                let mut text = input.value.ok_or(Error::InvalidServer)?;
                if text.contains('\0') || replacements.contains_key(&input.key) {
                    return Err(Error::InvalidServer);
                }
                replacements.insert(input.key, SecretValue::new(std::mem::take(&mut *text))?);
            }
            super::mcp::commit(
                &app.paths,
                method,
                stage.editor.id.clone(),
                Some(stage.editor),
                false,
                replacements,
            )
        })
        .await;
    }
    let Credential { id, key, value } = decode(&Zeroizing::new(Vec::from(body)))?;
    blocking(move || {
        validate_id(&id)?;
        validate_id(&key)?;
        let paths = &app.paths;
        paths.check_secret_paths()?;
        let hub = Document::load(paths.config_dir(), Kind::Hub)?;
        hub_adapters::skills::guard_config(paths, &hub.config)?;
        let lock = ProcessLock::try_lock(paths)?;
        hub.verify()?;
        let mut store = FileSecretStore::under_lock(paths, &lock);
        let uri = format!("secret://{id}/{key}");
        match (method, value) {
            (Method::POST, Some(mut text)) if !text.contains('\0') => store.create_many(
                &BTreeMap::from([(uri, SecretValue::new(std::mem::take(&mut *text))?)]),
            )?,
            (Method::DELETE, None) => store.delete(&uri)?,
            _ => return Err(Error::InvalidServer),
        }
        Ok(Value::Null)
    })
    .await
}

#[test]
fn deserialized_credentials_have_zeroizing_storage() {
    use zeroize::Zeroize;
    let mut input: Credential =
        decode(br#"{"id":"test","key":"API","value":"fixture-private-value"}"#).unwrap();
    let value: &mut Zeroizing<String> = input.value.as_mut().unwrap();
    value.zeroize();
    assert!(value.is_empty());
}
