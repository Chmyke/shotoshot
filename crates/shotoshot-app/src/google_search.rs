//! Explicit image search only: annotated crop -> local page -> default browser -> Google Lens.
//! The browser sends the image itself, as Chrome's own Lens form does (`lens_form.ts`): Google
//! binds a visual search to the client that uploaded it, so a search uploaded by Shotoshot and
//! opened in the browser showed "Expired visual search" (2026-10-14). Shotoshot itself makes no
//! network request and leaves the clipboard alone; the page lives a minute in the temp folder.
//! PITFALL: Google refuses the form from another site's origin (HTTP 403), and a local server is
//! one; a page opened from a file posts with the origin `null`, which it accepts.
use shotoshot_ui::lens_page::{self, page_in};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use windows::{
    Win32::{
        Foundation::*,
        UI::{Shell::*, WindowsAndMessaging::SW_SHOWNORMAL},
    },
    core::*,
};

/// Started by `open`: waits `PAGE_LIFETIME`, then deletes the page it was given.
pub(crate) const FORGET_PAGE: &str = lens_page::FORGET_PAGE;

fn io(error: std::io::Error) -> Error {
    Error::new(E_FAIL, error.to_string())
}

fn folder() -> PathBuf {
    std::env::temp_dir().join("Shotoshot")
}

/// Writes the page for `image`; nothing leaves the machine until the browser opens it.
pub(crate) fn prepare(image: &crate::Image) -> Result<PathBuf> {
    let _com = crate::ComApartment::new()?;
    let png = crate::png_bytes(image)?;
    let folder = folder();
    std::fs::create_dir_all(&folder).map_err(io)?;
    lens_page::forget_stale(&folder, SystemTime::now());
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let path = folder.join(lens_page::page_name(std::process::id(), now.as_nanos()));
    let page = page_in(&png, now.as_millis(), shotoshot_text::language());
    std::fs::write(&path, page).map_err(io)?;
    Ok(path)
}

/// The program that opens https links: the `.html` association may be an editor.
fn browser() -> Option<PathBuf> {
    let mut buffer = [0u16; 1024];
    let mut size = buffer.len() as u32;
    let found = unsafe {
        AssocQueryStringW(
            ASSOCF_NOTRUNCATE,
            ASSOCSTR_EXECUTABLE,
            w!("https"),
            w!("open"),
            Some(PWSTR(buffer.as_mut_ptr())),
            &mut size,
        )
    };
    if found.is_err() {
        return None;
    }
    let end = buffer.iter().position(|c| *c == 0).unwrap_or(buffer.len());
    let path = PathBuf::from(String::from_utf16(&buffer[..end]).ok()?);
    path.is_file().then_some(path)
}

/// Opens `page` in the default browser and schedules its deletion; false if nothing opened.
pub(crate) fn open(owner: HWND, page: &Path) -> bool {
    let opened = unsafe {
        match browser() {
            Some(browser) => ShellExecuteW(
                Some(owner),
                w!("open"),
                &HSTRING::from(browser.as_os_str()),
                &HSTRING::from(format!("\"{}\"", page.display())),
                None,
                SW_SHOWNORMAL,
            ),
            None => ShellExecuteW(
                Some(owner),
                w!("open"),
                &HSTRING::from(page.as_os_str()),
                None,
                None,
                SW_SHOWNORMAL,
            ),
        }
    };
    if opened.0 as isize <= 32 {
        let _ = std::fs::remove_file(page);
        return false;
    }
    // The editor ends with its session: a process of its own deletes the page later. If it
    // cannot start, the next search removes the page.
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::process::Command::new(exe)
            .arg(FORGET_PAGE)
            .arg(page)
            .spawn();
    }
    true
}

/// `--forget-lens-page <page>`: deletes a page of ours once the browser has had time to read it.
pub(crate) fn forget_later(page: &Path) -> Result<()> {
    lens_page::forget_later(page, &folder()).map_err(|e| Error::new(E_INVALIDARG, e))
}

#[cfg(test)]
mod tests {
    use super::*;
    use shotoshot_ui::lens_page::{carried_png, decode_base64, is_page};
    #[test]
    fn the_forgetter_refuses_any_file_but_a_lens_page_of_ours() {
        for path in [
            folder().join("settings.txt"),
            std::env::temp_dir().join("lens-1-2.html"),
            PathBuf::from(r"C:\Windows\lens-1-2.html"),
        ] {
            assert!(forget_later(&path).is_err(), "{}", path.display());
        }
    }
    #[test]
    fn prepared_page_holds_the_capture_in_the_temp_folder() {
        let image = crate::Image::solid(3, 2, [0, 0, 255, 255]);
        let path = prepare(&image).unwrap();
        assert!(is_page(&path));
        assert_eq!(path.parent(), Some(folder().as_path()));
        let html = std::fs::read_to_string(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        let png = decode_base64(&carried_png(&html).unwrap());
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
    }
}
