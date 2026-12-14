//! ROLE: The program a process of Shotoshot starts (a capture, a message window): read again at
//! each start, since an update may have replaced it under a resident that keeps running.
//! INVARIANTS: Linux names a replaced program "<path> (deleted)"; the new one at that path, or
//! at the install path, is started instead.
use std::{
    ffi::OsStr,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};

/// Where `install.sh` puts the program, under the home folder.
const INSTALLED: &str = ".local/bin/shotoshot";

/// The program to start now.
pub fn path() -> std::io::Result<PathBuf> {
    let current = std::env::current_exe()?;
    let home = std::env::var_os("HOME").map(PathBuf::from);
    Ok(resolved(&current, home.as_deref(), &|p| p.is_file()))
}

/// `current` while it exists; else the program now at its path, then the installed one; else
/// `current`, whose start then fails and is reported.
fn resolved(current: &Path, home: Option<&Path>, exists: &dyn Fn(&Path) -> bool) -> PathBuf {
    if exists(current) {
        return current.to_path_buf();
    }
    let replaced = current
        .as_os_str()
        .as_bytes()
        .strip_suffix(b" (deleted)")
        .map(|bytes| PathBuf::from(OsStr::from_bytes(bytes)));
    replaced
        .into_iter()
        .chain(home.map(|home| home.join(INSTALLED)))
        .find(|path| exists(path))
        .unwrap_or_else(|| current.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resolve(current: &str, present: &[&str]) -> PathBuf {
        let exists = |p: &Path| present.iter().any(|q| Path::new(q) == p);
        resolved(Path::new(current), Some(Path::new("/home/me")), &exists)
    }

    #[test]
    fn a_replaced_program_starts_its_successor() {
        let bin = "/home/me/.local/bin/shotoshot";
        assert_eq!(resolve(bin, &[bin]), Path::new(bin));
        // Updated under the resident: the new program at the same path.
        let deleted = "/home/me/.local/bin/shotoshot (deleted)";
        assert_eq!(resolve(deleted, &[bin]), Path::new(bin));
        // Run from elsewhere, then removed: the installed one.
        let elsewhere = "/opt/shotoshot/shotoshot (deleted)";
        assert_eq!(resolve(elsewhere, &[bin]), Path::new(bin));
        // Nothing to start: the path as it is, so that the failure names it.
        assert_eq!(resolve(deleted, &[]), Path::new(deleted));
    }
}
