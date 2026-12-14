//! ROLE: Google Lens on Linux, as on Windows: the annotated crop goes into a local page that the
//! default browser opens, and the browser sends it to Google Lens (`shotoshot_ui::lens_page`).
//! OWNER: The editor prepares and opens the page on a thread of its own, on the user's click.
//! INVARIANTS: Shotoshot makes no network request: only the browser does, after the click
//! (law 4). The page lives in this user's private runtime folder and is deleted a minute later
//! by a detached `shotoshot --forget-lens-page <page>`.
//! PITFALL: the page is opened through the portal's `OpenURI.OpenFile` (a descriptor, so a
//! sandboxed browser can be handed the file), else `xdg-open`; neither was tried with a snap or
//! Flatpak browser.
use crate::{png_io, portal, runtime};
use shotoshot_text::{Key, Text};
use shotoshot_ui::{Image, lens_page};
use std::{
    collections::HashMap,
    error::Error,
    os::unix::{fs::DirBuilderExt, process::CommandExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use zbus::{
    blocking::{Connection, Proxy},
    zvariant::{Fd, OwnedObjectPath, Value},
};

/// How long the portal may take to accept the page.
const OPEN_LIMIT: Duration = Duration::from_secs(5);

/// How a search ended.
#[derive(Debug, PartialEq, Eq)]
pub enum Searched {
    /// The browser has the page.
    Opened,
    /// Nothing could open it.
    NoBrowser,
    /// The page could not be made: why, for the message.
    Failed(String),
}

/// The folder of the pages: private to this user, in the session's runtime folder.
fn folder() -> std::io::Result<PathBuf> {
    let folder = runtime::folder()?.join("shotoshot-lens");
    match std::fs::DirBuilder::new().mode(0o700).create(&folder) {
        Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => Err(e),
        _ => Ok(folder),
    }
}

/// The PNG Google Lens is sent: the annotated crop, refused above Google's limit.
fn png(image: &Image) -> Result<Vec<u8>, Box<dyn Error>> {
    let png = png_io::encode(image)?;
    if png.len() > lens_page::MAX_PNG {
        return Err(crate::failure::visible(Text::new(Key::ErrorLensTooLarge)).into());
    }
    Ok(png)
}

/// Writes the page for `image` in `folder`; nothing leaves the machine until a browser opens it.
fn prepare_in(image: &Image, folder: &Path) -> Result<PathBuf, Box<dyn Error>> {
    let png = png(image)?;
    lens_page::forget_stale(folder, SystemTime::now());
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let path = folder.join(lens_page::page_name(std::process::id(), now.as_nanos()));
    let page = lens_page::page_in(&png, now.as_millis(), shotoshot_text::language());
    crate::files::create(page.as_bytes(), &path)?;
    Ok(path)
}

/// The search of the click: the page written, then opened in the browser.
pub fn search(image: &Image) -> Searched {
    let page = folder()
        .map_err(Into::into)
        .and_then(|folder| prepare_in(image, &folder));
    let page = match page {
        Ok(page) => page,
        // A visible failure reads as its text, any other as its technical detail (Windows).
        Err(error) => return Searched::Failed(error.to_string()),
    };
    if !open(&page) {
        let _ = std::fs::remove_file(&page);
        return Searched::NoBrowser;
    }
    // The editor may end before the browser read the page: a process of its own deletes it.
    // If it cannot start, the next search removes the page.
    if let Ok(exe) = std::env::current_exe() {
        let _ = Command::new(exe)
            .arg(lens_page::FORGET_PAGE)
            .arg(&page)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn();
    }
    Searched::Opened
}

/// Opens `page` with the desktop's handler of web pages: the portal first, else `xdg-open`.
fn open(page: &Path) -> bool {
    let Ok(file) = std::fs::File::open(page) else {
        return false;
    };
    let by_portal = portal::within(OPEN_LIMIT, move || open_by_portal(&file).is_ok());
    by_portal == Some(true) || open_by_xdg(page)
}

fn open_by_portal(file: &std::fs::File) -> portal::Shared<()> {
    let connection = Connection::session()?;
    let opener = Proxy::new(
        &connection,
        portal::DESTINATION,
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.OpenURI",
    )?;
    let mut options: HashMap<&str, Value> = HashMap::new();
    options.insert("ask", Value::from(false));
    let _: OwnedObjectPath = opener.call("OpenFile", &("", Fd::from(file), options))?;
    Ok(())
}

fn open_by_xdg(page: &Path) -> bool {
    let started = Command::new("xdg-open")
        .arg(page)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    match started {
        Ok(mut child) => {
            // xdg-open says whether it found a handler; it returns once the browser started.
            let opened = portal::within(OPEN_LIMIT, move || child.wait());
            opened.is_none_or(|status| status.is_ok_and(|s| s.success()))
        }
        Err(_) => false,
    }
}

/// `--forget-lens-page <page>`: deletes a page of ours once the browser has had time to read it.
pub fn forget_later(page: &Path) -> Result<(), Box<dyn Error>> {
    Ok(lens_page::forget_later(page, &folder()?)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_holds_the_annotated_capture_as_a_png() {
        let folder = std::env::temp_dir().join(format!("shotoshot-lens-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let mut image = Image::solid(3, 2, [0, 0, 255, 255]);
        image.pixels[0] = 7;
        let path = prepare_in(&image, &folder).unwrap();
        assert!(lens_page::is_page(&path));
        assert_eq!(path.parent(), Some(folder.as_path()));
        let html = std::fs::read_to_string(&path).unwrap();
        assert!(html.contains(lens_page::FORM_ACTION.split('&').next().unwrap()));
        let png = lens_page::decode_base64(&lens_page::carried_png(&html).unwrap());
        let decoded = png_io::decode(&png, (3, 2)).unwrap();
        assert_eq!(decoded.pixels, image.pixels);
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn the_forgetter_refuses_any_file_but_a_page_of_its_folder() {
        for path in [
            PathBuf::from("/etc/passwd"),
            std::env::temp_dir().join(lens_page::page_name(1, 2)),
        ] {
            assert!(forget_later(&path).is_err(), "{}", path.display());
        }
    }
}
