use super::runtime::{text, Values};
use hub_core::Error;
use std::{
    collections::BTreeMap,
    io::{self, Write},
};

pub(super) fn emit(values: Values) -> Result<u8, Error> {
    let mut headers = BTreeMap::new();
    for (key, value) in &values {
        let value = text(value)?;
        if value.contains(['\r', '\n']) {
            return Err(Error::InvalidSecretStore);
        }
        headers.insert(key, value);
    }
    let mut out = io::stdout().lock();
    serde_json::to_writer(&mut out, &headers).map_err(|_| Error::InvalidSecretStore)?;
    writeln!(out)?;
    Ok(0)
}
