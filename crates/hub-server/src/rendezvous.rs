//! Owner-only filesystem IPC. The private metadata selects a generation,
//! never an HTTP peer. A fresh random request name must be answered by that
//! generation under the same pinned parent before the CLI trusts the port.
use crate::{
    browser::{self, Launch},
    security::random,
    App,
};
use hub_core::{
    permissions::ui::{Published, Runtime},
    Error, HostPaths,
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, time::Duration};

const META: &str = "ui.json";

#[derive(Serialize, Deserialize)]
struct Metadata {
    port: u16,
    generation: String,
}

fn valid(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

pub struct Instance {
    metadata: Published,
    prefix: String,
    answered: BTreeSet<String>,
}
impl Instance {
    pub fn publish(app: &App) -> Result<Self, Error> {
        let generation = random::<16>()?;
        let prefix = format!("ui-request-{generation}-");
        let record = serde_json::to_vec(&Metadata {
            port: app.port,
            generation,
        })
        .unwrap();
        let metadata = app.runtime.publish(&app.paths, META, &record)?;
        Ok(Self {
            metadata,
            prefix,
            answered: BTreeSet::new(),
        })
    }

    pub fn poll(&mut self, app: &App) {
        // A swapped directory or replaced metadata disables reuse. Existing
        // tabs still get heartbeat, expiry and handle-relative cleanup.
        if !self.metadata.current().unwrap_or(false) {
            return;
        }
        let Ok(names) = app.runtime.names() else {
            return;
        };
        let mut present = BTreeSet::new();
        for name in names {
            let Some(name) = name.to_str() else { continue };
            let Some(challenge) = name.strip_prefix(&self.prefix).filter(|s| valid(s)) else {
                continue;
            };
            present.insert(challenge.to_owned());
            if self.answered.contains(challenge) {
                continue;
            }
            let Ok(Some(bytes)) = app.runtime.read(name) else {
                continue;
            };
            let Ok(open) = serde_json::from_slice::<bool>(&bytes) else {
                continue;
            };
            // The reply name includes both generation and challenge. Its
            // lifetime is bounded by exchange or ticket expiration.
            let _ = browser::issue_for(app, open, Some(&format!("{name}.reply")));
        }
        self.answered = present;
    }
}

pub async fn reuse(
    runtime: &Runtime,
    paths: &HostPaths,
    open: bool,
) -> Result<(u16, Launch), Error> {
    let pause = Duration::from_millis(40);
    loop {
        if runtime.try_own()? {
            return Err(Error::LockBusy);
        }
        let Some(raw) = runtime.read(META)? else {
            tokio::time::sleep(pause).await;
            continue;
        };
        let Ok(meta) = serde_json::from_slice::<Metadata>(&raw) else {
            // A previous version's record can survive a crash.
            tokio::time::sleep(pause).await;
            continue;
        };
        if !valid(&meta.generation) || meta.port == 0 {
            return Err(Error::InvalidState);
        }
        let name = format!("ui-request-{}-{}", meta.generation, random::<16>()?);
        let request = runtime.publish(paths, &name, open.to_string().as_bytes())?;
        let reply = format!("{name}.reply");
        loop {
            tokio::time::sleep(pause).await;
            if runtime.try_own()? || !request.current()? {
                return Err(Error::PathChanged);
            }
            let response = runtime.read(&reply)?;
            if runtime.read(META)?.as_deref() != Some(raw.as_slice()) {
                break;
            }
            if let Some(bytes) = response {
                let (echo, port, launch): (String, u16, Launch) =
                    serde_json::from_slice(&bytes).map_err(|_| Error::InvalidState)?;
                if echo != reply || port != meta.port {
                    return Err(Error::PathChanged);
                }
                if runtime.try_own()? {
                    return Err(Error::LockBusy);
                }
                return Ok((meta.port, launch));
            }
        }
    }
}
