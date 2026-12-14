//! ROLE: Where this user's resident announces itself: the runtime folder of the session, its
//! lock (one resident at a time) and the socket that asks it to quit (`--quit`).
//! INVARIANTS: The folder is the session's `XDG_RUNTIME_DIR`; without one, a folder of this
//! user in the temporary folder, refused unless it is this user's own, private, real folder.
use std::{
    io,
    os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
};

/// The lock a resident holds for as long as it runs.
pub const LOCK: &str = "shotoshot.lock";
/// The socket a resident listens on; `QUIT` written there makes it quit.
pub const SOCKET: &str = "shotoshot.sock";
pub const QUIT: &[u8] = b"quit\n";

/// The runtime folder of this user, created private when it is the fallback.
pub fn folder() -> io::Result<PathBuf> {
    let uid = std::fs::metadata("/proc/self")?.uid();
    match chosen(
        std::env::var_os("XDG_RUNTIME_DIR"),
        uid,
        &std::env::temp_dir(),
    ) {
        Chosen::Session(folder) => Ok(folder),
        Chosen::Fallback(folder) => private(&folder, uid).map(|()| folder),
    }
}

#[derive(Debug, PartialEq)]
enum Chosen {
    Session(PathBuf),
    Fallback(PathBuf),
}

/// The session's folder when it names one, else `shotoshot-<uid>` in `temp`.
fn chosen(runtime: Option<std::ffi::OsString>, uid: u32, temp: &Path) -> Chosen {
    match runtime.filter(|r| !r.is_empty()) {
        Some(runtime) => Chosen::Session(PathBuf::from(runtime)),
        None => Chosen::Fallback(temp.join(format!("shotoshot-{uid}"))),
    }
}

/// Creates `folder` for this user alone, or checks that the one there is: a folder another
/// user made (or a link to elsewhere) in a shared temporary folder could take the lock.
fn private(folder: &Path, uid: u32) -> io::Result<()> {
    match std::fs::DirBuilder::new().mode(0o700).create(folder) {
        Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
        _ => {}
    }
    let found = std::fs::symlink_metadata(folder)?;
    let safe = found.is_dir() && found.uid() == uid && found.permissions().mode() & 0o077 == 0;
    if safe {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("{} is not a private folder of this user", folder.display()),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn the_session_folder_wins_and_its_absence_falls_back_per_user() {
        let temp = Path::new("/tmp");
        assert_eq!(
            chosen(Some("/run/user/1000".into()), 1000, temp),
            Chosen::Session("/run/user/1000".into())
        );
        for missing in [None, Some("".into())] {
            assert_eq!(
                chosen(missing, 1000, temp),
                Chosen::Fallback("/tmp/shotoshot-1000".into())
            );
        }
    }

    #[test]
    fn the_fallback_is_private_or_refused() {
        let uid = std::fs::metadata("/proc/self").unwrap().uid();
        let root =
            std::env::temp_dir().join(format!("shotoshot-runtime-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let made = root.join("made");
        private(&made, uid).unwrap();
        let mode = std::fs::metadata(&made).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
        // Found again: accepted as it is.
        private(&made, uid).unwrap();
        let open = root.join("open");
        std::fs::create_dir(&open).unwrap();
        std::fs::set_permissions(&open, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(private(&open, uid).is_err());
        let link = root.join("link");
        symlink(&made, &link).unwrap();
        assert!(private(&link, uid).is_err());
        assert!(private(&made, uid + 1).is_err());
        std::fs::remove_dir_all(&root).unwrap();
    }
}
