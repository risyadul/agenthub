//! Credential values never participate in general-purpose serialization.
mod env_store;
mod file_store;
mod uri;

pub use env_store::EnvSecretStore;
pub use file_store::FileSecretStore;
pub use hub_core::config::SecretUri;
use hub_core::{redact::MASK, Error};
use std::{collections::BTreeMap, fmt};

pub struct SecretValue(Vec<u8>);

impl SecretValue {
    pub fn new(bytes: impl Into<Vec<u8>>) -> Result<Self, Error> {
        let value = Self(bytes.into());
        if value.0.is_empty() {
            return Err(Error::MissingSecret);
        }
        Ok(value)
    }

    pub fn expose(&self) -> &[u8] {
        &self.0
    }

    fn text(&self) -> Result<&str, Error> {
        std::str::from_utf8(self.expose()).map_err(|_| Error::InvalidSecretStore)
    }
}

impl Drop for SecretValue {
    fn drop(&mut self) {
        for byte in &mut self.0 {
            // SAFETY: each byte is exclusively borrowed and initialized.
            unsafe { std::ptr::write_volatile(byte, 0) };
        }
        std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
    }
}

impl fmt::Debug for SecretValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(MASK)
    }
}
impl fmt::Display for SecretValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(MASK)
    }
}

pub trait SecretStore {
    fn get(&self, uri: &str) -> Result<SecretValue, Error>;
    fn set(&mut self, uri: &str, value: SecretValue) -> Result<(), Error>;
    fn list(&self) -> Result<Vec<String>, Error>;
    fn delete(&mut self, uri: &str) -> Result<(), Error>;
    fn delete_backup_prefix(&mut self, tx_id: &str) -> Result<(), Error>;
}

#[derive(Default)]
pub struct InMemoryMockStore(BTreeMap<String, SecretValue>);

impl SecretStore for InMemoryMockStore {
    fn get(&self, uri: &str) -> Result<SecretValue, Error> {
        uri::validate(uri)?;
        SecretValue::new(self.0.get(uri).ok_or(Error::MissingSecret)?.expose())
    }
    fn set(&mut self, uri: &str, value: SecretValue) -> Result<(), Error> {
        uri::validate(uri)?;
        self.0.insert(uri.into(), value);
        Ok(())
    }
    fn list(&self) -> Result<Vec<String>, Error> {
        Ok(self.0.keys().cloned().collect())
    }
    fn delete(&mut self, uri: &str) -> Result<(), Error> {
        uri::validate(uri)?;
        self.0.remove(uri);
        Ok(())
    }
    fn delete_backup_prefix(&mut self, tx_id: &str) -> Result<(), Error> {
        let prefix = uri::backup_prefix(tx_id)?;
        self.0.retain(|key, _| !key.starts_with(&prefix));
        Ok(())
    }
}

#[cfg(test)]
mod tests;
