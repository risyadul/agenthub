use super::*;
use axum::body::Bytes;
use axum::{extract::State, http::Method};
use hub_core::config::validate_id;
use hub_secrets::{FileSecretStore, SecretStore, SecretValue};
use serde::{Deserialize, Deserializer};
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

pub(super) async fn change(State(app): State<App>, method: Method, body: Bytes) -> Reply {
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
            (Method::POST, Some(mut text)) if !text.contains('\0') => {
                store.set(&uri, SecretValue::new(std::mem::take(&mut *text))?)?
            }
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
