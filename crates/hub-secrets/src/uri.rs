use hub_core::{
    config::{validate_id, SecretUri},
    Error,
};

pub fn validate(uri: &str) -> Result<(), Error> {
    if matches!(uri.parse(), Ok(SecretUri::Secret { .. })) {
        return Ok(());
    }
    if let Some(path) = uri.strip_prefix("secret://backup/") {
        let mut parts = path.split('/');
        if let (Some(tx), Some("claude" | "codex" | "antigravity"), Some(server), Some(key), None) = (
            parts.next(),
            parts.next(),
            parts.next(),
            parts.next(),
            parts.next(),
        ) {
            for id in [tx, server, key] {
                validate_id(id)?;
            }
            return Ok(());
        }
    }
    Err(Error::InvalidSecretStore)
}

pub fn backup_prefix(tx: &str) -> Result<String, Error> {
    validate_id(tx)?;
    Ok(format!("secret://backup/{tx}/"))
}
