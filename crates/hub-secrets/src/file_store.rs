use crate::{uri, SecretStore, SecretValue};
use hub_core::{
    fs::{CasFileWriter, ProcessLock},
    Error, HostPaths,
};
use std::{collections::BTreeMap, path::Path};

const NAME: &str = "secrets.json";
type Secrets = BTreeMap<String, SecretValue>;

fn permissions(error: Error) -> Error {
    match error {
        Error::InsecurePermissions => Error::InsecureSecretStorePermissions,
        Error::Io(ref e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            Error::InsecureSecretStorePermissions
        }
        other => other,
    }
}

enum Lock<'a> {
    Owned(ProcessLock),
    Borrowed(&'a ProcessLock),
}

pub struct FileSecretStore<'a> {
    paths: &'a HostPaths,
    lock: Lock<'a>,
}

impl<'a> FileSecretStore<'a> {
    pub fn open(paths: &'a HostPaths) -> Result<Self, Error> {
        paths.check_secret_paths().map_err(permissions)?;
        let lock = ProcessLock::lock(paths).map_err(permissions)?;
        Ok(Self {
            paths,
            lock: Lock::Owned(lock),
        })
    }

    pub fn under_lock(paths: &'a HostPaths, lock: &'a ProcessLock) -> Self {
        Self {
            paths,
            lock: Lock::Borrowed(lock),
        }
    }

    fn lock(&self) -> &ProcessLock {
        match &self.lock {
            Lock::Owned(lock) => lock,
            Lock::Borrowed(lock) => lock,
        }
    }

    fn read(&self) -> Result<Secrets, Error> {
        self.paths.check_secret_paths().map_err(permissions)?;
        let bytes = self
            .lock()
            .read_private(self.paths, NAME)
            .map_err(permissions)?;
        let raw = bytes.map(SecretValue);
        decode(raw.as_ref().map(SecretValue::expose))
    }

    fn update(&self, mut edit: impl FnMut(&mut Secrets) -> Result<(), Error>) -> Result<(), Error> {
        self.paths.check_secret_paths().map_err(permissions)?;
        self.lock().verify(self.paths).map_err(permissions)?;
        CasFileWriter::update_data(self.paths, Path::new(NAME), |bytes| {
            let mut secrets = decode(bytes)?;
            edit(&mut secrets)?;
            // Only this persistence boundary may serialize plaintext.
            let values = secrets
                .iter()
                .map(|(k, v)| Ok((k, v.text()?)))
                .collect::<Result<BTreeMap<_, _>, Error>>()?;
            serde_json::to_vec(&values).map_err(|_| Error::InvalidSecretStore)
        })
        .map_err(permissions)
    }

    /// Recheck on every CAS retry. A prior import may have already
    /// installed the same values, but a different binding is user-owned.
    pub fn import(&mut self, values: &BTreeMap<String, SecretValue>) -> Result<(), Error> {
        self.update(|map| {
            for (key, value) in values {
                uri::validate(key)?;
                if map
                    .get(key)
                    .is_some_and(|prior| prior.expose() != value.expose())
                {
                    return Err(Error::InvalidCollision);
                }
                map.insert(key.clone(), SecretValue::new(value.expose())?);
            }
            Ok(())
        })
    }

    /// Insert a complete draft or nothing, including on CAS retries. This
    /// operation intentionally has no overwrite mode for existing live keys.
    pub fn create_many(&mut self, values: &BTreeMap<String, SecretValue>) -> Result<(), Error> {
        self.update(|map| {
            for (key, value) in values {
                uri::validate(key)?;
                if map.contains_key(key) {
                    return Err(Error::InvalidCollision);
                }
                map.insert(key.clone(), SecretValue::new(value.expose())?);
            }
            Ok(())
        })
    }

    /// Remove only untouched values installed by this caller. Check the
    /// current config again on every retry, while still holding process.lock.
    pub fn discard_draft(
        &mut self,
        values: &BTreeMap<String, SecretValue>,
        mut referenced: impl FnMut() -> Result<std::collections::BTreeSet<String>, Error>,
    ) -> Result<(), Error> {
        self.update(|map| {
            let keep = referenced()?;
            for (key, value) in values {
                if !keep.contains(key) && map.get(key).is_some_and(|v| v.expose() == value.expose())
                {
                    map.remove(key);
                }
            }
            Ok(())
        })
    }

    pub fn set_many(&mut self, values: &BTreeMap<String, SecretValue>) -> Result<(), Error> {
        self.update(|map| {
            for (key, value) in values {
                uri::validate(key)?;
                map.insert(key.clone(), SecretValue::new(value.expose())?);
            }
            Ok(())
        })
    }
}

fn decode(bytes: Option<&[u8]>) -> Result<Secrets, Error> {
    let Some(bytes) = bytes else {
        return Ok(Secrets::new());
    };
    let values: BTreeMap<String, String> =
        serde_json::from_slice(bytes).map_err(|_| Error::InvalidSecretStore)?;
    values
        .into_iter()
        .map(|(key, value)| {
            uri::validate(&key).map_err(|_| Error::InvalidSecretStore)?;
            Ok((key, SecretValue::new(value)?))
        })
        .collect()
}

impl SecretStore for FileSecretStore<'_> {
    fn get(&self, uri: &str) -> Result<SecretValue, Error> {
        uri::validate(uri)?;
        self.read()?.remove(uri).ok_or(Error::MissingSecret)
    }
    fn set(&mut self, uri: &str, value: SecretValue) -> Result<(), Error> {
        self.set_many(&BTreeMap::from([(uri.into(), value)]))
    }
    fn list(&self) -> Result<Vec<String>, Error> {
        Ok(self.read()?.into_keys().collect())
    }
    fn delete(&mut self, uri: &str) -> Result<(), Error> {
        uri::validate(uri)?;
        self.update(|map| {
            map.remove(uri);
            Ok(())
        })
    }
    fn delete_backup_prefix(&mut self, tx_id: &str) -> Result<(), Error> {
        let prefix = uri::backup_prefix(tx_id)?;
        if !self.read()?.keys().any(|k| k.starts_with(&prefix)) {
            return Ok(());
        }
        self.update(|map| {
            map.retain(|k, _| !k.starts_with(&prefix));
            Ok(())
        })
    }
}
