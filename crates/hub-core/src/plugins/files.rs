//! Plugin reads use the same no-follow directory handles as the CAS writer.
//! Only a missing optional component means absence. Never canonicalize an
//! installation, manifest, or server file through a link.
use crate::{
    permissions::{
        self,
        platform::{file_identity, Parent},
    },
    Error, HostPaths,
};
use serde_json::Value;
use std::{
    fs,
    io::{self, Read},
    path::{Component, Path, PathBuf},
};

pub(super) struct Files<'a>(pub &'a HostPaths);

impl Files<'_> {
    // Normalize the host home itself (e.g. the macOS /var alias) once at
    // the trust boundary, leaving all plugin-controlled components intact.
    pub fn absolute(&self, path: &Path) -> Result<PathBuf, Error> {
        if !path.is_absolute() || !safe_components(path) {
            return Err(Error::InvalidDestination);
        }
        if let Ok(home) = self.0.home() {
            if let Ok(relative) = path.strip_prefix(home) {
                return Ok(fs::canonicalize(home)?.join(relative));
            }
        }
        Ok(path.into())
    }

    pub fn directory(&self, path: &Path) -> Result<Option<Parent>, Error> {
        let parent = match Parent::pin(path) {
            Err(Error::Io(e)) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            other => other?,
        };
        if permissions::overlaps(self.0.data_dir(), path)?
            || permissions::overlaps(self.0.config_dir(), path)?
        {
            return Err(Error::InvalidDestination);
        }
        Ok(Some(parent))
    }

    pub fn read(&self, path: &Path) -> Result<Option<String>, Error> {
        let dir = path.parent().ok_or(Error::InvalidDestination)?;
        let name = path.file_name().ok_or(Error::InvalidDestination)?;
        let Some(parent) = self.directory(dir)? else {
            return Ok(None);
        };
        let file = match parent.target(name, false) {
            Err(Error::Io(e)) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            other => other?,
        };
        let id = file_identity(&file)?;
        permissions::platform::require_single_link(&file)?;
        let mut raw = String::new();
        const LIMIT: u64 = 16 * 1024 * 1024;
        file.take(LIMIT + 1).read_to_string(&mut raw)?;
        if raw.len() as u64 > LIMIT {
            return Err(Error::UnsupportedTargetShape);
        }
        parent.verify(dir)?;
        if !parent.matches(name, id)? {
            return Err(Error::PathChanged);
        }
        Ok(Some(raw))
    }

    pub fn json(&self, path: &Path) -> Result<Option<Value>, Error> {
        self.read(path)?
            .map(|raw| {
                serde_json::from_str::<Value>(raw.trim_start_matches('\u{feff}'))
                    .ok()
                    .filter(Value::is_object)
                    .ok_or(Error::UnsupportedTargetShape)
            })
            .transpose()
    }
}

fn safe_components(path: &Path) -> bool {
    path.components().all(|part| match part {
        Component::ParentDir => false,
        Component::Normal(name) => {
            let text = name.to_string_lossy();
            !text.contains([':', '\\']) && !text.ends_with(['.', ' '])
        }
        _ => true,
    })
}

pub(super) fn relative(path: &Path) -> bool {
    path.file_name().is_some()
        && safe_components(path)
        && path
            .components()
            .all(|part| matches!(part, Component::Normal(_) | Component::CurDir))
}
