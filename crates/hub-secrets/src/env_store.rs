use crate::{SecretStore, SecretUri, SecretValue};
use hub_core::Error;
use std::collections::BTreeMap;

/// Environment credentials are read-only. Never enumerate the host environment.
#[derive(Default)]
pub struct EnvSecretStore(Option<BTreeMap<String, String>>);

impl EnvSecretStore {
    pub fn injected(values: BTreeMap<String, String>) -> Self {
        Self(Some(values))
    }
}

impl SecretStore for EnvSecretStore {
    fn get(&self, uri: &str) -> Result<SecretValue, Error> {
        let SecretUri::Env(name) = uri.parse()? else {
            return Err(Error::InvalidSecretStore);
        };
        let value = match &self.0 {
            Some(env) => env.get(&name).cloned(),
            None => std::env::var(name).ok(),
        };
        SecretValue::new(value.ok_or(Error::MissingSecret)?)
    }
    fn list(&self) -> Result<Vec<String>, Error> {
        Ok(Vec::new())
    }
    fn set(&mut self, _: &str, _: SecretValue) -> Result<(), Error> {
        Err(Error::InvalidSecretStore)
    }
    fn delete(&mut self, _: &str) -> Result<(), Error> {
        Err(Error::InvalidSecretStore)
    }
    fn delete_backup_prefix(&mut self, _: &str) -> Result<(), Error> {
        Err(Error::InvalidSecretStore)
    }
}
