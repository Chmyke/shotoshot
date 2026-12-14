//! ROLE: Clipboard on Linux. X11 and Wayland keep a copy only while its owner runs, so a
//! detached helper (`shotoshot --serve-clipboard`) owns it until another program copies.
//! INVARIANTS: Content reaches the helper through its stdin; nothing is written to disk. The
//! editor hands the image over as it holds it (BGRA, no conversion) and the helper encodes it
//! once. An image copy is confirmed by one byte on the helper's stdout once another program
//! can read it; the editor waits at most `READY_LIMIT` for it, so that a paste right after the
//! editor closes finds the new image.
//! PITFALL: arboard encodes its own PNG at the default compression and takes RGBA only. Under
//! Wayland with a data-control protocol (wlroots compositors, KDE), the helper offers its own
//! fast PNG through wl-clipboard-rs; elsewhere (X11, and GNOME's Wayland through Xwayland) it
//! keeps arboard, whose X11 side implements the INCR transfers that large images need.
use crate::png_io;
use arboard::{Clipboard, ImageData, SetExtLinux};
use shotoshot_ui::Image;
use std::{
    borrow::Cow,
    error::Error,
    io::{Read, Write},
    os::unix::process::CommandExt,
    process::{Child, ChildStdout, Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};

pub const SERVE: &str = "--serve-clipboard";
const IMAGE: u8 = b'I';
const TEXT: u8 = b'T';
/// What the helper writes once its image can be read.
const READY: u8 = b'R';
/// How long the editor waits for that byte before it goes anyway.
pub const READY_LIMIT: Duration = Duration::from_secs(2);
/// How long the helper looks for its own offer before it gives up confirming it.
const OWNED_LIMIT: Duration = Duration::from_secs(2);
const OWNED_POLL: Duration = Duration::from_millis(4);

/// A helper serving an image, and whether it confirmed that the image can be read.
pub struct Copied {
    pub helper: Child,
    pub ready: bool,
}

/// Starts a helper that owns the clipboard with this image; returns once another program can
/// read it, or after `READY_LIMIT`.
pub fn copy_image(image: &Image) -> Result<Copied, Box<dyn Error>> {
    let mut helper = spawn(&image_payload(image), Stdio::piped())?;
    let ready = helper
        .stdout
        .take()
        .is_some_and(|stdout| ready_within(stdout, READY_LIMIT));
    Ok(Copied { helper, ready })
}
pub fn copy_text(text: &str) -> Result<Child, Box<dyn Error>> {
    let mut payload = vec![TEXT];
    payload.extend_from_slice(text.as_bytes());
    spawn(&payload, Stdio::null())
}
pub fn paste_text() -> Option<String> {
    Clipboard::new().ok()?.get_text().ok()
}

/// The image as the helper reads it: kind, width, height, then the BGRA pixels as they are.
fn image_payload(image: &Image) -> Vec<u8> {
    let mut payload = Vec::with_capacity(9 + image.pixels.len());
    payload.push(IMAGE);
    payload.extend_from_slice(&image.width.to_le_bytes());
    payload.extend_from_slice(&image.height.to_le_bytes());
    payload.extend_from_slice(&image.pixels);
    payload
}
/// The image of a payload body (after its kind).
fn image_of(body: &[u8]) -> Result<Image, Box<dyn Error>> {
    let (size, bytes) = body.split_at_checked(8).ok_or("short image payload")?;
    let width = u32::from_le_bytes(size[..4].try_into()?);
    let height = u32::from_le_bytes(size[4..].try_into()?);
    if bytes.len() as u64 != u64::from(width) * u64::from(height) * 4 {
        return Err("image payload length".into());
    }
    let image = Image {
        width,
        height,
        pixels: bytes.to_vec(),
        left: 0,
        top: 0,
    };
    image.check()?;
    Ok(image)
}
/// BGRA to the straight RGBA arboard takes, opaque as every capture.
fn rgba(image: &Image) -> Vec<u8> {
    image
        .pixels
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|p| [p[2], p[1], p[0], 255])
        .collect()
}

/// Whether `READY` arrives on `stdout` within `limit`.
fn ready_within(mut stdout: ChildStdout, limit: Duration) -> bool {
    let (sent, received) = mpsc::channel();
    std::thread::spawn(move || {
        let mut byte = [0];
        let _ = sent.send(stdout.read_exact(&mut byte).is_ok() && byte[0] == READY);
    });
    received.recv_timeout(limit).unwrap_or(false)
}

fn spawn(payload: &[u8], stdout: Stdio) -> Result<Child, Box<dyn Error>> {
    let mut child = Command::new(std::env::current_exe()?)
        .arg(SERVE)
        .stdin(Stdio::piped())
        .stdout(stdout)
        .stderr(Stdio::null())
        // Own process group: closing the launching terminal must not drop the copy.
        .process_group(0)
        .spawn()?;
    let mut stdin = child.stdin.take().ok_or("no helper input")?;
    stdin.write_all(payload)?;
    // Closed here: the helper reads to the end.
    drop(stdin);
    Ok(child)
}

/// Tells the editor once, on stdout, that the copy can be read.
fn confirm() {
    let mut stdout = std::io::stdout();
    let _ = stdout.write_all(&[READY]).and_then(|()| stdout.flush());
}

/// Helper entry point: reads the payload, then serves it until the clipboard changes owner.
pub fn serve() -> Result<(), Box<dyn Error>> {
    let mut payload = Vec::new();
    std::io::stdin().read_to_end(&mut payload)?;
    let (&kind, body) = payload.split_first().ok_or("empty clipboard payload")?;
    match kind {
        IMAGE => {
            let image = image_of(body)?;
            drop(payload);
            if std::env::var_os("WAYLAND_DISPLAY").is_some()
                && let Some(prepared) = wayland::prepare(&image)?
            {
                return wayland::serve(prepared);
            }
            x11_serve(&image)
        }
        TEXT => Ok(Clipboard::new()?
            .set()
            .wait()
            .text(String::from_utf8(body.to_vec())?)?),
        _ => Err("unknown clipboard payload".into()),
    }
}

/// X11 (and Xwayland): arboard owns the selection; a watcher confirms once the owner changed.
fn x11_serve(image: &Image) -> Result<(), Box<dyn Error>> {
    let mut clipboard = Clipboard::new()?;
    let watcher = x11_owner::Watcher::new();
    let before = watcher.as_ref().and_then(|w| w.owner());
    if let Some(watcher) = watcher {
        std::thread::spawn(move || {
            if watcher.changes_from(before, OWNED_LIMIT) {
                confirm();
            }
        });
    }
    let bytes = rgba(image);
    clipboard.set().wait().image(ImageData {
        width: image.width as usize,
        height: image.height as usize,
        bytes: Cow::Owned(bytes),
    })?;
    Ok(())
}

/// The owner of X11's CLIPBOARD selection, read on a connection of the helper's own.
mod x11_owner {
    use super::{Duration, Instant, OWNED_POLL};
    use x11rb::{
        connection::Connection,
        protocol::xproto::{Atom, ConnectionExt, Window},
        rust_connection::RustConnection,
    };

    pub struct Watcher {
        connection: RustConnection,
        selection: Atom,
    }
    impl Watcher {
        pub fn new() -> Option<Self> {
            let (connection, _) = x11rb::connect(None).ok()?;
            let selection = connection
                .intern_atom(false, b"CLIPBOARD")
                .ok()?
                .reply()
                .ok()?
                .atom;
            Some(Self {
                connection,
                selection,
            })
        }
        pub fn owner(&self) -> Option<Window> {
            let owner = self.connection.get_selection_owner(self.selection).ok()?;
            Some(owner.reply().ok()?.owner)
        }
        /// Whether, within `limit`, the selection gets an owner other than `before`.
        pub fn changes_from(&self, before: Option<Window>, limit: Duration) -> bool {
            let until = Instant::now() + limit;
            while Instant::now() < until {
                if self
                    .owner()
                    .is_some_and(|owner| Some(owner) != before && owner != 0)
                {
                    return true;
                }
                std::thread::sleep(OWNED_POLL);
            }
            let _ = self.connection.flush();
            false
        }
    }
}

/// Wayland's data-control: the PNG offered as is, with a type naming this copy, which the
/// watcher finds among the offered types once the compositor made the copy the clipboard.
mod wayland {
    use super::{Duration, Image, Instant, OWNED_LIMIT, OWNED_POLL, confirm, png_io};
    use std::error::Error;
    use wl_clipboard_rs::{copy, paste};

    pub struct Prepared {
        copy: copy::PreparedCopy,
        marker: String,
    }

    /// The type that names this copy among the offered ones.
    pub fn marker(process: u32) -> String {
        format!("application/x-shotoshot-copy-{process}")
    }

    /// The copy offered under data-control; `None` when this compositor has no such protocol.
    pub fn prepare(image: &Image) -> Result<Option<Prepared>, Box<dyn Error>> {
        let png = png_io::encode(image)?;
        let marker = marker(std::process::id());
        let mut options = copy::Options::new();
        options
            .foreground(true)
            .clipboard(copy::ClipboardType::Regular)
            .omit_additional_text_mime_types(true);
        let sources = vec![
            copy::MimeSource {
                source: copy::Source::Bytes(png.into_boxed_slice()),
                mime_type: copy::MimeType::Specific("image/png".to_owned()),
            },
            copy::MimeSource {
                source: copy::Source::Bytes(Box::new([])),
                mime_type: copy::MimeType::Specific(marker.clone()),
            },
        ];
        match options.prepare_copy_multi(sources) {
            Ok(copy) => Ok(Some(Prepared { copy, marker })),
            // No data-control here (GNOME): X11's path, through Xwayland.
            Err(_) => Ok(None),
        }
    }

    /// Confirms once another client sees the copy, and serves it until it is replaced.
    pub fn serve(prepared: Prepared) -> Result<(), Box<dyn Error>> {
        let marker = prepared.marker;
        std::thread::spawn(move || {
            if offered_within(&marker, OWNED_LIMIT) {
                confirm();
            }
        });
        prepared.copy.serve()?;
        Ok(())
    }

    fn offered_within(marker: &str, limit: Duration) -> bool {
        let until = Instant::now() + limit;
        while Instant::now() < until {
            let types =
                paste::get_mime_types(paste::ClipboardType::Regular, paste::Seat::Unspecified);
            if types.is_ok_and(|types| types.contains(marker)) {
                return true;
            }
            std::thread::sleep(OWNED_POLL);
        }
        false
    }
}

/// Size of the image currently on the clipboard (diagnostics).
pub fn image_size() -> Result<(usize, usize), Box<dyn Error>> {
    let image = Clipboard::new()?.get_image()?;
    Ok((image.width, image.height))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_image_reaches_the_helper_as_the_editor_holds_it() {
        let mut image = Image::solid(3, 2, [10, 20, 30, 255]);
        image.pixels[4..8].copy_from_slice(&[1, 2, 3, 255]);
        let payload = image_payload(&image);
        assert_eq!(payload[0], IMAGE);
        let read = image_of(&payload[1..]).unwrap();
        assert_eq!((read.width, read.height), (3, 2));
        assert_eq!(read.pixels, image.pixels);
        // arboard gets straight RGBA.
        assert_eq!(&rgba(&read)[4..8], &[3, 2, 1, 255]);
        assert!(image_of(&payload[1..payload.len() - 1]).is_err());
        assert!(image_of(&payload[1..5]).is_err());
    }

    #[test]
    fn the_editor_waits_for_the_byte_but_never_longer_than_its_limit() {
        let helper = |script: &str| {
            Command::new("sh")
                .args(["-c", script])
                .stdout(Stdio::piped())
                .spawn()
                .unwrap()
        };
        let mut ready = helper("printf R; sleep 5");
        assert!(ready_within(ready.stdout.take().unwrap(), READY_LIMIT));
        let _ = ready.kill();
        let mut mute = helper("sleep 5");
        let started = Instant::now();
        assert!(!ready_within(
            mute.stdout.take().unwrap(),
            Duration::from_millis(200)
        ));
        assert!(started.elapsed() < Duration::from_secs(2));
        let _ = mute.kill();
        // A helper that ends without confirming is not waited for.
        let mut ended = helper("exit 1");
        assert!(!ready_within(ended.stdout.take().unwrap(), READY_LIMIT));
        let _ = (ready.wait(), mute.wait(), ended.wait());
    }

    #[test]
    fn each_copy_names_itself_by_its_process() {
        assert_eq!(wayland::marker(42), "application/x-shotoshot-copy-42");
        assert_ne!(wayland::marker(1), wayland::marker(2));
    }
}
