use std::{
    env, fs, io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

#[derive(Debug, thiserror::Error)]
#[error("there is no private directory for this login in /run/user")]
pub struct NoRuntimeDir;

/// Where the app listens.
///
/// Some agents do not pass `XDG_RUNTIME_DIR` on, so without it the usual place is taken. A
/// directory that others could write to is never used, because they could answer there.
pub fn socket_path() -> Result<PathBuf, NoRuntimeDir> {
    let given = env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
    path_in(given.filter(|dir| dir.is_absolute())).map_err(|_| NoRuntimeDir)
}

/// Stands next to the socket after the user has quit the app. Until the user opens it again, no
/// agent may start it. The directory is emptied at the end of the session, and the mark with it.
pub fn quit_mark(socket: &Path) -> PathBuf {
    socket.with_file_name("closed-by-user")
}

fn path_in(given: Option<PathBuf>) -> io::Result<PathBuf> {
    let user = fs::metadata("/proc/self")?.uid();
    let dir = given.unwrap_or_else(|| Path::new("/run/user").join(user.to_string()));
    let found = fs::metadata(&dir)?;
    let is_private = found.is_dir() && found.uid() == user && found.mode() & 0o022 == 0;
    if !is_private {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(dir.join("query-pass").join("app.sock"))
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    #[test]
    fn only_a_private_directory_is_used() {
        let dir = tempfile::tempdir().unwrap();
        let ask = || path_in(Some(dir.path().to_owned()));

        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(ask().unwrap(), dir.path().join("query-pass/app.sock"));

        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o777)).unwrap();
        assert!(ask().is_err());
        assert!(
            path_in(Some(PathBuf::from("/usr"))).is_err(),
            "it is root's"
        );
        assert!(path_in(Some(dir.path().join("missing"))).is_err());
    }
}
