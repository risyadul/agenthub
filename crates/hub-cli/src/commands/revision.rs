//! Bind an authenticated confirmation to the inputs of its actual plan.
//! A process-local random salt makes the output opaque across UI restarts.
//! No native content or unkeyed credential fingerprints cross HTTP.
use super::*;
use hub_core::{eject::Policy, skills::State};
use sha2::{Digest, Sha256};
use std::sync::LazyLock;

static SALT: LazyLock<[u8; 32]> = LazyLock::new(|| {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).expect("OS random source unavailable");
    bytes
});

fn opaque(domain: &[u8], data: &[u8]) -> String {
    let mut hash = Sha256::new();
    hash.update(domain);
    hash.update(Sha256::digest(data));
    hash.update(*SALT);
    format!("{:x}", hash.finalize())
}

pub(super) fn handle(name: &str) -> String {
    format!("@{}", opaque(b"selector", name.as_bytes()))
}

pub(super) struct Version(Sha256);

impl Version {
    pub fn new(paths: &HostPaths, store: Option<&Store<'_>>, sync: bool) -> Result<Self, Error> {
        let mut version = Self(Sha256::new());
        version.add(&[sync as u8]);
        let empty = Default::default();
        let ledger = store.map_or(&empty, |s| &s.ledger);
        version.add(&serde_json::to_vec(ledger).map_err(|_| Error::InvalidState)?);
        let snapshot = store.map(Store::applied_snapshot).transpose()?.flatten();
        version.add(&serde_json::to_vec(&snapshot).map_err(|_| Error::InvalidState)?);
        version.file(&paths.config_dir().join("hub.toml"))?;
        if sync {
            version.file(&paths.config_dir().join("mcp.toml"))?;
        }
        Ok(version)
    }

    pub fn add(&mut self, bytes: &[u8]) {
        self.0.update(Sha256::digest(bytes));
    }

    fn file(&mut self, path: &std::path::Path) -> Result<(), Error> {
        self.add(path.as_os_str().as_encoded_bytes());
        match hub_core::adopt::read(path)? {
            Some(bytes) => {
                self.add(b"file");
                self.add(&bytes)
            }
            None => self.add(b"absent"),
        }
        Ok(())
    }

    pub fn skills(&mut self, state: &State) -> Result<(), Error> {
        self.add(&serde_json::to_vec(state).map_err(|_| Error::InvalidState)?);
        for path in state.codex_config.iter().chain(&state.gemini_config) {
            self.file(path)?;
        }
        let sources: BTreeSet<_> = state
            .links
            .values()
            .flat_map(|links| links.values().map(|link| &link.source))
            .collect();
        for source in sources {
            self.add(hub_core::skills::tree_hash::tree_hash(source)?.as_bytes());
        }
        Ok(())
    }

    pub fn eject(
        &mut self,
        paths: &HostPaths,
        store: &Store<'_>,
        server: Option<&str>,
        skills: Option<&hub_core::skills::Change>,
        policy: Policy,
    ) -> Result<(), Error> {
        for (path, owner) in &store.ledger.targets {
            if !hub_core::eject::targeted(owner, server)? {
                continue;
            }
            let adapter = adapter_for(owner.harness.ok_or(Error::UnverifiedOwnership)?)?;
            if adapter.target_path(paths)? != *path {
                return Err(Error::PathChanged);
            }
            self.file(path)?;
        }
        if let Some(change) = skills {
            // The frozen postimage contains the digest of each linked
            // source to be copied. Hash the very change that will be journaled.
            self.add(&serde_json::to_vec(change).map_err(|_| Error::InvalidState)?);
            for path in change
                .after
                .codex_config
                .iter()
                .chain(&change.after.gemini_config)
            {
                self.file(path)?;
            }
        }
        if policy == Policy::Plaintext {
            // Replacements of the private store invalidate prior consent.
            // Do not read any ambient environment variable.
            if let Some(mut bytes) = store.lock().read_private(paths, "secrets.json")? {
                self.add(&bytes);
                bytes.fill(0);
            }
        }
        Ok(())
    }

    pub fn finish(self, expected: Option<String>, dry: bool) -> Result<String, Error> {
        let current = opaque(b"revision", &self.0.finalize());
        if !dry && expected.as_ref() != Some(&current) {
            return Err(Error::ConcurrentWrite);
        }
        Ok(current)
    }
}
