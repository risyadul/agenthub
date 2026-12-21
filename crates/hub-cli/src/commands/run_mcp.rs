use super::runtime::{text, Values};
use hub_core::{state::RuntimeSpec, Error};
use std::process::Command;

pub(super) fn launch(spec: RuntimeSpec, values: Values) -> Result<u8, Error> {
    let mut command = Command::new(spec.command.ok_or(Error::InvalidServer)?);
    command.args(spec.args).envs(&spec.env);
    if let Some(cwd) = spec.cwd {
        command.current_dir(cwd);
    }
    #[cfg(unix)]
    if !spec.env.contains_key("PATH") {
        use std::{env, path::PathBuf};
        let mut dirs = env::var_os("PATH")
            .map(|p| {
                env::split_paths(&p)
                    .filter(|p| p.is_absolute())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        for path in ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin"] {
            let path = PathBuf::from(path);
            if !dirs.contains(&path) {
                dirs.push(path);
            }
        }
        command.env(
            "PATH",
            env::join_paths(dirs).map_err(|_| Error::InvalidServer)?,
        );
    }
    // Command owns the child environment. Drop each zeroizing source before exec.
    for (key, value) in values {
        command.env(key, text(&value)?);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        Err(command.exec().into())
    }
    #[cfg(windows)]
    {
        // ExitCode::from(u8) would narrow a native DWORD. Supervise has
        // already dropped the job and all process handles before returning.
        let status = hub_core::win_job::supervise(command)?;
        std::process::exit(status)
    }
}
