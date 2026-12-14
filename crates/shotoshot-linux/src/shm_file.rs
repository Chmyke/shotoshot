//! ROLE: Anonymous shared memory for screenshots: a file the display server writes the screen
//! into (Wayland wl_shm, X11 MIT-SHM), read back with plain reads, so neither side needs a
//! socket copy of every pixel and this program needs no memory mapping of its own.
//! INVARIANTS: The file is unlinked as soon as it is open: nothing stays on disk, even after
//! a crash; it lives in `XDG_RUNTIME_DIR` (memory), else `/dev/shm`.
use std::{
    fs::{File, OpenOptions},
    io,
    os::unix::fs::{FileExt, OpenOptionsExt},
    path::PathBuf,
    sync::atomic::{AtomicU32, Ordering},
};

/// A new unlinked file of `len` zero bytes, readable and writable by this user only.
pub fn create(len: u64) -> io::Result<File> {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let folder = std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
        .unwrap_or_else(|| PathBuf::from("/dev/shm"));
    loop {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = folder.join(format!(".shotoshot-shm-{}-{n}", std::process::id()));
        let opened = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path);
        match opened {
            Ok(file) => {
                std::fs::remove_file(&path)?;
                file.set_len(len)?;
                return Ok(file);
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists && n < 1000 => continue,
            Err(e) => return Err(e),
        }
    }
}

/// The first `len` bytes of `file`, as the display server left them.
pub fn read(file: &File, len: usize) -> io::Result<Vec<u8>> {
    let mut bytes = vec![0; len];
    file.read_exact_at(&mut bytes, 0)?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shared_file_leaves_nothing_behind_and_reads_what_was_written() {
        let file = create(16).unwrap();
        file.write_all_at(b"pixels", 4).unwrap();
        assert_eq!(read(&file, 10).unwrap(), b"\0\0\0\0pixels");
        let folder = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .filter(|p| p.is_dir())
            .unwrap_or_else(|| PathBuf::from("/dev/shm"));
        let prefix = format!(".shotoshot-shm-{}-", std::process::id());
        let left = std::fs::read_dir(folder)
            .unwrap()
            .filter_map(Result::ok)
            .any(|e| e.file_name().to_string_lossy().starts_with(&prefix));
        assert!(!left, "the file is unlinked at once");
    }
}
