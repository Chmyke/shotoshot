//! ROLE: Full-desktop screenshot through the XDG desktop portal (Wayland and X11 desktops).
//! INVARIANTS: Non-interactive request; the portal's temporary file is read then removed. The
//! whole exchange is bounded in time: a missing or mute portal ends in a message, never in a
//! capture that waits forever.
use crate::png_io;
use shotoshot_text::{Key, tr};
use shotoshot_ui::Image;
use std::{collections::HashMap, error::Error, path::PathBuf, sync::mpsc, time::Duration};
use zbus::{
    blocking::{Connection, Proxy},
    zvariant::{OwnedObjectPath, OwnedValue, Value},
};

pub(crate) const DESTINATION: &str = "org.freedesktop.portal.Desktop";
/// How long the portal may take to answer: room for a permission dialog the user reads
/// (GNOME asks once before a first non-interactive screenshot), far from forever.
const ANSWER_LIMIT: Duration = Duration::from_secs(60);

/// A failure that may cross from the thread that talks to the portal.
pub(crate) type Shared<T> = Result<T, Box<dyn Error + Send + Sync>>;

pub fn screenshot() -> Result<Image, Box<dyn Error>> {
    let answer = within(ANSWER_LIMIT, || {
        let connection = Connection::session()?;
        let sender = sender(&connection)?;
        let answer = request(&connection, &sender)?;
        Ok(match answer {
            Answer::Ended if denied(&connection) => Answer::Denied,
            other => other,
        })
    });
    load(answer)
}

/// What the portal answered.
#[derive(Debug)]
enum Answer {
    File(PathBuf),
    /// The user dismissed the dialog.
    Cancelled,
    /// Ended another way: the backend failed, or the screenshot is not permitted.
    Ended,
    /// Ended because the permission store says no for this program.
    Denied,
}

/// The image of `answer`, or what the user reads instead (None: no answer in time).
fn load(answer: Option<Shared<Answer>>) -> Result<Image, Box<dyn Error>> {
    let answer = answer.ok_or_else(|| crate::failure::visible(tr(Key::ErrorScreenshotNoAnswer)))?;
    match answer.map_err(|e| -> Box<dyn Error> { e })? {
        Answer::File(path) => {
            let image = png_io::load(&path);
            let _ = std::fs::remove_file(&path);
            image
        }
        Answer::Cancelled => Err(Box::new(Cancelled)),
        Answer::Denied => Err(crate::failure::visible(tr(Key::ErrorScreenshotRefused)).into()),
        Answer::Ended => Err(crate::failure::visible(tr(Key::ErrorScreenshotNotTaken)).into()),
    }
}

/// Runs `job` on its own thread and gives up on it after `limit`: a D-Bus call has no time
/// limit of its own. The capture process ends soon after, abandoned thread included.
pub(crate) fn within<T: Send + 'static>(
    limit: Duration,
    job: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    let (sent, received) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = sent.send(job());
    });
    received.recv_timeout(limit).ok()
}

/// This connection's name as the portal writes it in request paths (`:1.42` is `1_42`).
pub(crate) fn sender(connection: &Connection) -> Shared<String> {
    Ok(connection
        .unique_name()
        .ok_or("no D-Bus name")?
        .trim_start_matches(':')
        .replace('.', "_"))
}

/// Asks the portal for a screenshot and waits for its answer, however long it takes.
fn request(connection: &Connection, sender: &str) -> Shared<Answer> {
    let token = format!("shotoshot_{}", std::process::id());
    // Subscribe before asking: the portal may answer before the call returns.
    let path = format!("/org/freedesktop/portal/desktop/request/{sender}/{token}");
    let request = Proxy::new(
        connection,
        DESTINATION,
        path.as_str(),
        "org.freedesktop.portal.Request",
    )?;
    let mut responses = request.receive_signal("Response")?;
    let portal = Proxy::new(
        connection,
        DESTINATION,
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.Screenshot",
    )?;
    let mut options: HashMap<&str, Value> = HashMap::new();
    options.insert("handle_token", Value::from(token.as_str()));
    options.insert("interactive", Value::from(false));
    let _: OwnedObjectPath = portal.call("Screenshot", &("", options))?;
    let message = responses.next().ok_or("the screenshot portal closed")?;
    let (code, results): (u32, HashMap<String, OwnedValue>) = message.body().deserialize()?;
    match code {
        0 => {}
        1 => return Ok(Answer::Cancelled),
        _ => return Ok(Answer::Ended),
    }
    let uri: String = results
        .get("uri")
        .ok_or("the portal returned no file")?
        .try_clone()?
        .try_into()?;
    Ok(Answer::File(
        file_path(&uri).ok_or("unexpected screenshot location")?,
    ))
}

/// Whether the portals' permission store refuses screenshots to programs outside a sandbox
/// (the answer GNOME keeps after "Deny"): the one case where "refused" is the truth.
fn denied(connection: &Connection) -> bool {
    let store = Proxy::new(
        connection,
        "org.freedesktop.impl.portal.PermissionStore",
        "/org/freedesktop/impl/portal/PermissionStore",
        "org.freedesktop.impl.portal.PermissionStore",
    );
    let Ok(store) = store else { return false };
    let found: Result<(HashMap<String, Vec<String>>, OwnedValue), _> =
        store.call("Lookup", &("screenshot", "screenshot"));
    found.is_ok_and(|(permissions, _)| refuses_host(&permissions))
}
/// Programs outside a sandbox have the empty application id.
fn refuses_host(permissions: &HashMap<String, Vec<String>>) -> bool {
    permissions
        .get("")
        .is_some_and(|p| p.iter().any(|v| v == "no"))
}

/// The user dismissed the portal's screenshot dialog: an answer, not a failure.
#[derive(Debug)]
pub struct Cancelled;
impl std::fmt::Display for Cancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("screenshot cancelled")
    }
}
impl Error for Cancelled {}
pub fn cancelled(error: &(dyn Error + 'static)) -> bool {
    error.downcast_ref::<Cancelled>().is_some()
}

/// Local path of a `file://` URI, percent-decoded.
pub(crate) fn file_path(uri: &str) -> Option<std::path::PathBuf> {
    let encoded = uri.strip_prefix("file://")?;
    let mut bytes = Vec::with_capacity(encoded.len());
    let mut rest = encoded.as_bytes();
    while let Some((&b, tail)) = rest.split_first() {
        if b == b'%' && tail.len() >= 2 {
            let hex = std::str::from_utf8(&tail[..2]).ok()?;
            bytes.push(u8::from_str_radix(hex, 16).ok()?);
            rest = &tail[2..];
        } else {
            bytes.push(b);
            rest = tail;
        }
    }
    use std::os::unix::ffi::OsStringExt;
    Some(std::ffi::OsString::from_vec(bytes).into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixStream;

    #[test]
    fn file_uris_are_percent_decoded() {
        assert_eq!(
            file_path("file:///tmp/Screen%20shot%C3%A9.png").unwrap(),
            std::path::PathBuf::from("/tmp/Screen shoté.png")
        );
        assert!(file_path("https://example.com/a.png").is_none());
    }

    #[test]
    fn only_a_stored_no_for_programs_outside_a_sandbox_is_a_refusal() {
        let table = |entries: &[(&str, &str)]| -> HashMap<String, Vec<String>> {
            entries
                .iter()
                .map(|(app, v)| (app.to_string(), vec![v.to_string()]))
                .collect()
        };
        assert!(refuses_host(&table(&[("", "no")])));
        assert!(!refuses_host(&table(&[("", "yes")])));
        assert!(!refuses_host(&table(&[("org.example.App", "no")])));
        assert!(!refuses_host(&HashMap::new()));
    }

    /// What the fake portal does with a request.
    #[derive(Clone)]
    enum Reply {
        Never,
        Code(u32),
        File(String),
    }
    struct FakePortal(Reply);
    #[zbus::interface(name = "org.freedesktop.portal.Screenshot")]
    impl FakePortal {
        async fn screenshot(
            &self,
            #[zbus(connection)] connection: &zbus::Connection,
            _parent: &str,
            options: HashMap<String, OwnedValue>,
        ) -> zbus::fdo::Result<OwnedObjectPath> {
            let token: String = options["handle_token"]
                .try_clone()
                .ok()
                .and_then(|v| v.try_into().ok())
                .unwrap_or_default();
            let path = format!("/org/freedesktop/portal/desktop/request/fake/{token}");
            let (code, uri) = match &self.0 {
                Reply::Never => return Ok(OwnedObjectPath::try_from(path).unwrap()),
                Reply::Code(code) => (*code, None),
                Reply::File(uri) => (0, Some(uri.clone())),
            };
            let mut results: HashMap<&str, Value> = HashMap::new();
            if let Some(uri) = &uri {
                results.insert("uri", Value::from(uri.as_str()));
            }
            connection
                .emit_signal(
                    None::<&str>,
                    path.as_str(),
                    "org.freedesktop.portal.Request",
                    "Response",
                    &(code, results),
                )
                .await?;
            Ok(OwnedObjectPath::try_from(path).unwrap())
        }
    }

    /// A screenshot asked of a fake portal over a private connection, given up after `limit`.
    fn ask(reply: Reply, limit: Duration) -> Result<Image, String> {
        let (ours, theirs) = UnixStream::pair().unwrap();
        let server = std::thread::spawn(move || {
            zbus::blocking::connection::Builder::async_io_unix_stream(theirs)
                .server(zbus::Guid::generate())
                .unwrap()
                .p2p()
                .serve_at("/org/freedesktop/portal/desktop", FakePortal(reply))
                .unwrap()
                .build()
                .unwrap()
        });
        let client = zbus::blocking::connection::Builder::async_io_unix_stream(ours)
            .p2p()
            .build()
            .unwrap();
        let server = server.join().unwrap();
        let answer = within(limit, move || {
            let answer = request(&client, "fake");
            drop(client);
            answer
        });
        let result = load(answer).map_err(|e| {
            if cancelled(e.as_ref()) {
                "cancelled".to_owned()
            } else {
                e.to_string()
            }
        });
        drop(server);
        result
    }

    #[test]
    fn a_portal_that_never_answers_ends_in_a_message() {
        let error = ask(Reply::Never, Duration::from_millis(300)).err().unwrap();
        assert_eq!(error, tr(Key::ErrorScreenshotNoAnswer));
    }

    #[test]
    fn a_portal_that_gives_up_or_is_cancelled_says_so() {
        let error = ask(Reply::Code(2), Duration::from_secs(10)).err().unwrap();
        assert_eq!(error, tr(Key::ErrorScreenshotNotTaken));
        let error = ask(Reply::Code(1), Duration::from_secs(10)).err().unwrap();
        assert_eq!(error, "cancelled");
    }

    #[test]
    fn the_portal_file_is_read_then_removed() {
        let folder = std::env::temp_dir().join(format!("shotoshot-portal-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join("shot 1.png");
        let mut image = Image::solid(3, 2, [10, 20, 30, 255]);
        image.pixels[4] = 99;
        png_io::save(&image, &file).unwrap();
        let uri = format!("file://{}", file.display()).replace(' ', "%20");
        let Ok(got) = ask(Reply::File(uri), Duration::from_secs(10)) else {
            panic!("no image");
        };
        assert_eq!((got.width, got.height), (3, 2));
        assert_eq!(got.pixels, image.pixels);
        assert!(!file.exists(), "the portal's file is removed");
        let _ = std::fs::remove_dir_all(&folder);
    }
}
