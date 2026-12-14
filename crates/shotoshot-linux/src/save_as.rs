//! ROLE: "Save" of a capture on Linux, as Windows does it: the folder and name proposed, the
//! desktop's own file chooser (portal `FileChooser.SaveFile`) that asks, and what its answer
//! means for the file written.
//! OWNER: The editor asks once its window is gone and settles the answer in its event loop.
//! INVARIANTS: The portal must take the request within `CALL_LIMIT`; otherwise no chooser
//! exists here and the save falls back to the default folder. A chooser left open longer than
//! `ANSWER_LIMIT` counts as cancelled: the editor comes back, nothing is written.
use crate::portal::{self, DESTINATION, Shared};
use shotoshot_core::settings::SaveFormat;
use shotoshot_text::{Key, Language, tr_in};
use shotoshot_ui::capture_name;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use zbus::{
    blocking::{Connection, Proxy},
    zvariant::{OwnedObjectPath, OwnedValue, Value},
};

/// How long the portal may take to accept the request (D-Bus activation included).
pub const CALL_LIMIT: Duration = Duration::from_secs(5);
/// How long a chooser may stay open before the save counts as cancelled.
pub const ANSWER_LIMIT: Duration = Duration::from_secs(30 * 60);

/// One entry of the chooser's type list. Linux writes no JPEG: a PNG, or the editable
/// document, which comes last and is never preselected (as on Windows).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Listed {
    Image,
    Document,
}
impl Listed {
    pub const ALL: [Self; 2] = [Self::Image, Self::Document];
    /// Extension given to a new file.
    pub fn extension(self) -> &'static str {
        match self {
            Self::Image => SaveFormat::Png.extension(),
            Self::Document => capture_name::DOCUMENT,
        }
    }
    fn pattern(self) -> String {
        format!("*.{}", self.extension())
    }
    fn label(self, language: Language) -> &'static str {
        tr_in(
            language,
            match self {
                Self::Image => Key::SavePng,
                Self::Document => Key::SaveShoto,
            },
        )
    }
    /// The entry the chooser reports by its patterns.
    fn of_patterns(patterns: &[(u32, String)]) -> Self {
        let document = Self::Document.pattern();
        if patterns
            .iter()
            .any(|(_, p)| p.eq_ignore_ascii_case(&document))
        {
            Self::Document
        } else {
            Self::Image
        }
    }
}

/// Where a save goes when nothing was chosen: the folder last saved in, as long as it exists,
/// else the Desktop (Windows' default), else the home folder when there is no Desktop.
pub fn save_folder(stored: &Path, desktop: &Path, home: &Path) -> PathBuf {
    [stored, desktop]
        .into_iter()
        .find(|folder| !folder.as_os_str().is_empty() && folder.is_dir())
        .unwrap_or(home)
        .to_path_buf()
}

/// What the chooser opens on: a folder and the next numbered name in it, a PNG.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Proposal {
    pub folder: PathBuf,
    pub name: String,
}
pub fn propose(folder: &Path) -> std::io::Result<Proposal> {
    let next = capture_name::next_path(folder, SaveFormat::Png)?;
    Ok(Proposal {
        folder: folder.to_path_buf(),
        name: next
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
    })
}

/// The file to write for `path` chosen with `listed` in the type list, and what it is. As on
/// Windows, the name's extension decides when it is one Save writes, a name without one gets
/// the listed type's, and any other name keeps its extension and is written as listed. A JPEG
/// name, which Linux does not write, becomes a PNG one rather than a mislabelled file.
pub fn resolve(path: PathBuf, listed: Listed) -> (PathBuf, Listed) {
    if capture_name::is_document(&path) {
        return (path, Listed::Document);
    }
    match SaveFormat::of(&path) {
        Some(SaveFormat::Png) => (path, Listed::Image),
        Some(_) => (
            path.with_extension(Listed::Image.extension()),
            Listed::Image,
        ),
        None if path.extension().is_none() => {
            let mut named = path.into_os_string();
            named.push(".");
            named.push(listed.extension());
            (named.into(), listed)
        }
        None => (path, listed),
    }
}

/// How a chooser ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    /// A file to write (`resolve` already applied).
    Chosen(PathBuf, Listed),
    Cancelled,
    /// No chooser here, or it failed: the save goes to the default folder instead.
    Unavailable,
}

/// What the thread that talks to the portal reports, in order.
#[derive(Debug, PartialEq, Eq)]
pub enum Progress {
    /// The portal took the request: a chooser is on its way.
    Asked,
    Answered(Answer),
}

/// Where a chooser's thread sends its progress.
pub type Report = Box<dyn Fn(Progress) + Send>;

/// The editor's wait for the chooser, decided by the clock when the portal stays silent.
#[derive(Clone, Copy, Debug)]
pub struct Waiting {
    since: Instant,
    asked: bool,
}
impl Waiting {
    pub fn new(since: Instant) -> Self {
        Self {
            since,
            asked: false,
        }
    }
    pub fn asked(&mut self) {
        self.asked = true;
    }
    /// When the clock decides, unless the portal answers first.
    pub fn deadline(&self) -> Instant {
        self.since + if self.asked { ANSWER_LIMIT } else { CALL_LIMIT }
    }
    /// The answer when the chooser's thread ended without one.
    pub fn gone(&self) -> Answer {
        if self.asked {
            Answer::Cancelled
        } else {
            Answer::Unavailable
        }
    }
    /// The answer the clock gives at `now`: no chooser, or one left open too long.
    pub fn verdict(&self, now: Instant) -> Option<Answer> {
        (now >= self.deadline()).then(|| self.gone())
    }
}

/// The options of `SaveFile`: modal, the proposed folder and name, PNG then the editable
/// document, PNG listed.
fn options(
    proposal: &Proposal,
    token: &str,
    language: Language,
) -> HashMap<&'static str, Value<'static>> {
    use std::os::unix::ffi::OsStrExt;
    let entry = |listed: Listed| {
        (
            listed.label(language).to_owned(),
            vec![(0u32, listed.pattern())],
        )
    };
    let filters: Vec<(String, Vec<(u32, String)>)> = Listed::ALL.map(entry).to_vec();
    // A path, not text: the bytes as they are, NUL-terminated.
    let mut folder = proposal.folder.as_os_str().as_bytes().to_vec();
    folder.push(0);
    let mut options: HashMap<&'static str, Value<'static>> = HashMap::new();
    options.insert("handle_token", Value::from(token.to_owned()));
    options.insert("modal", Value::from(true));
    options.insert("current_name", Value::from(proposal.name.clone()));
    options.insert("current_folder", Value::from(folder));
    options.insert("filters", Value::from(filters));
    options.insert("current_filter", Value::from(entry(Listed::Image)));
    options
}

/// The answer of a `Response` signal: `code` and its `results`.
fn read(code: u32, results: &HashMap<String, OwnedValue>) -> Shared<Answer> {
    match code {
        0 => {}
        1 => return Ok(Answer::Cancelled),
        _ => return Ok(Answer::Unavailable),
    }
    let uris: Vec<String> = results
        .get("uris")
        .ok_or("the file chooser returned no file")?
        .try_clone()?
        .try_into()?;
    let uri = uris.first().ok_or("the file chooser returned no file")?;
    let path = portal::file_path(uri).ok_or("unexpected file location")?;
    let listed = match results.get("current_filter") {
        Some(filter) => {
            let (_, patterns): (String, Vec<(u32, String)>) = filter.try_clone()?.try_into()?;
            Listed::of_patterns(&patterns)
        }
        None => Listed::Image,
    };
    let (path, listed) = resolve(path, listed);
    Ok(Answer::Chosen(path, listed))
}

/// Asks the portal over `connection` and reports `Asked` once it took the request, then the
/// answer; any failure is `Unavailable`. Blocks for as long as the chooser is open.
fn exchange(
    connection: &Connection,
    sender: &str,
    proposal: &Proposal,
    language: Language,
    report: &dyn Fn(Progress),
) {
    let asked = || -> Shared<Answer> {
        let token = format!("shotoshot_save_{}", std::process::id());
        // Subscribe before asking: the portal may answer before the call returns.
        let path = format!("/org/freedesktop/portal/desktop/request/{sender}/{token}");
        let request = Proxy::new(
            connection,
            DESTINATION,
            path.as_str(),
            "org.freedesktop.portal.Request",
        )?;
        let mut responses = request.receive_signal("Response")?;
        let chooser = Proxy::new(
            connection,
            DESTINATION,
            "/org/freedesktop/portal/desktop",
            "org.freedesktop.portal.FileChooser",
        )?;
        let title = tr_in(language, Key::ToolbarSave);
        let _: OwnedObjectPath = chooser.call(
            "SaveFile",
            &("", title, options(proposal, &token, language)),
        )?;
        report(Progress::Asked);
        let message = responses.next().ok_or("the file chooser closed")?;
        let (code, results): (u32, HashMap<String, OwnedValue>) = message.body().deserialize()?;
        read(code, &results)
    };
    report(Progress::Answered(asked().unwrap_or(Answer::Unavailable)));
}

/// Opens the desktop's chooser on `proposal` on a thread of its own, which `report`s its
/// progress; the editor keeps its event loop and its clock (`Waiting`).
pub fn ask(proposal: Proposal, report: Report) {
    let language = shotoshot_text::language();
    let started = std::thread::Builder::new()
        .name("Shotoshot save".into())
        .spawn(move || {
            let connected = Connection::session()
                .map_err(Into::into)
                .and_then(|c| portal::sender(&c).map(|s| (c, s)));
            match connected {
                Ok((connection, sender)) => {
                    exchange(&connection, &sender, &proposal, language, &report);
                }
                Err(_) => report(Progress::Answered(Answer::Unavailable)),
            }
        });
    // Without a thread, the clock decides: no chooser.
    drop(started);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixStream;
    use std::sync::{Arc, Mutex, mpsc};

    fn folder(name: &str) -> PathBuf {
        let folder =
            std::env::temp_dir().join(format!("shotoshot-save-as-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }

    #[test]
    fn the_folder_is_the_last_one_while_it_exists_then_the_desktop() {
        let root = folder("folders");
        let (last, desktop, home) = (root.join("last"), root.join("Desktop"), root.clone());
        assert_eq!(save_folder(&last, &desktop, &home), home, "neither exists");
        std::fs::create_dir_all(&desktop).unwrap();
        assert_eq!(save_folder(&last, &desktop, &home), desktop);
        assert_eq!(save_folder(Path::new(""), &desktop, &home), desktop);
        std::fs::create_dir_all(&last).unwrap();
        assert_eq!(save_folder(&last, &desktop, &home), last);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn the_proposed_name_is_the_next_number_of_the_folder() {
        let root = folder("names");
        assert_eq!(propose(&root).unwrap().name, "001.png");
        // Every kind of file shares the sequence.
        std::fs::write(root.join("Capture 008.png"), b"x").unwrap();
        std::fs::write(root.join("011.shoto"), b"x").unwrap();
        let proposal = propose(&root).unwrap();
        assert_eq!(
            (proposal.folder, proposal.name.as_str()),
            (root.clone(), "012.png")
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn the_name_decides_the_format_and_the_type_list_settles_the_rest() {
        let named = |name: &str, listed| {
            let (path, listed) = resolve(PathBuf::from("/f").join(name), listed);
            (
                path.file_name().unwrap().to_string_lossy().into_owned(),
                listed,
            )
        };
        let (image, document) = (Listed::Image, Listed::Document);
        assert_eq!(
            named("Shot 001.png", document),
            ("Shot 001.png".into(), image)
        );
        assert_eq!(
            named("Shot 001.SHOTO", image),
            ("Shot 001.SHOTO".into(), document)
        );
        // No extension: the listed type's, as Windows' default extension.
        assert_eq!(named("bare", image), ("bare.png".into(), image));
        assert_eq!(named("bare", document), ("bare.shoto".into(), document));
        // An extension Save does not write is kept, the file written as listed.
        assert_eq!(named("notes.txt", document), ("notes.txt".into(), document));
        // No JPEG on Linux: a PNG under a PNG name.
        assert_eq!(named("photo.JPEG", image), ("photo.png".into(), image));
    }

    #[test]
    fn the_clock_decides_only_when_the_portal_is_silent() {
        let start = Instant::now();
        let mut waiting = Waiting::new(start);
        assert_eq!(waiting.verdict(start), None);
        assert_eq!(waiting.deadline(), start + CALL_LIMIT);
        assert_eq!(
            waiting.verdict(start + CALL_LIMIT),
            Some(Answer::Unavailable)
        );
        // Once a chooser is up, the user may take minutes.
        waiting.asked();
        assert_eq!(waiting.verdict(start + CALL_LIMIT), None);
        assert_eq!(
            waiting.verdict(start + ANSWER_LIMIT),
            Some(Answer::Cancelled)
        );
        assert_eq!(waiting.gone(), Answer::Cancelled);
        assert_eq!(Waiting::new(start).gone(), Answer::Unavailable);
    }

    /// The title and options the fake chooser was given.
    type Seen = Option<(String, HashMap<String, OwnedValue>)>;

    /// What the fake chooser does with a request.
    #[derive(Clone)]
    enum Reply {
        Code(u32),
        /// A file, with the pattern of the type left selected.
        File(String, Option<&'static str>),
    }
    struct FakeChooser {
        reply: Reply,
        seen: Arc<Mutex<Seen>>,
    }
    #[zbus::interface(name = "org.freedesktop.portal.FileChooser")]
    impl FakeChooser {
        async fn save_file(
            &self,
            #[zbus(connection)] connection: &zbus::Connection,
            _parent: &str,
            title: &str,
            options: HashMap<String, OwnedValue>,
        ) -> zbus::fdo::Result<OwnedObjectPath> {
            let token: String = options["handle_token"]
                .try_clone()
                .ok()
                .and_then(|v| v.try_into().ok())
                .unwrap_or_default();
            *self.seen.lock().unwrap() = Some((title.to_owned(), options));
            let path = format!("/org/freedesktop/portal/desktop/request/fake/{token}");
            let mut results: HashMap<&str, Value> = HashMap::new();
            let code = match &self.reply {
                Reply::Code(code) => *code,
                Reply::File(uri, pattern) => {
                    results.insert("uris", Value::from(vec![uri.clone()]));
                    if let Some(pattern) = pattern {
                        let filter = ("label".to_owned(), vec![(0u32, pattern.to_string())]);
                        results.insert("current_filter", Value::from(filter));
                    }
                    0
                }
            };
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

    /// The progress reported by a save asked of a fake chooser (none served: `None`) over a
    /// private connection, and what the chooser was asked.
    fn ask_fake(reply: Option<Reply>, proposal: &Proposal) -> (Vec<Progress>, Seen) {
        let seen = Arc::new(Mutex::new(None));
        let (ours, theirs) = UnixStream::pair().unwrap();
        let served = seen.clone();
        let server = std::thread::spawn(move || {
            let builder = zbus::blocking::connection::Builder::async_io_unix_stream(theirs)
                .server(zbus::Guid::generate())
                .unwrap()
                .p2p();
            // Without a chooser, the object server still answers: no such object.
            let (path, reply) = match reply {
                Some(reply) => ("/org/freedesktop/portal/desktop", reply),
                None => ("/elsewhere", Reply::Code(2)),
            };
            builder
                .serve_at(
                    path,
                    FakeChooser {
                        reply,
                        seen: served,
                    },
                )
                .unwrap()
                .build()
                .unwrap()
        });
        let client = zbus::blocking::connection::Builder::async_io_unix_stream(ours)
            .p2p()
            .build()
            .unwrap();
        let server = server.join().unwrap();
        let (sent, received) = mpsc::channel();
        let proposal = proposal.clone();
        let progress = portal::within(Duration::from_secs(10), move || {
            exchange(&client, "fake", &proposal, Language::En, &|p| {
                let _ = sent.send(p);
            });
            drop(client);
        });
        assert!(progress.is_some(), "the exchange ended");
        drop(server);
        let seen = seen.lock().unwrap().take();
        (received.try_iter().collect(), seen)
    }

    fn proposal() -> Proposal {
        Proposal {
            folder: PathBuf::from("/home/ana/Bureau é"),
            name: "007.png".into(),
        }
    }

    #[test]
    fn the_chooser_is_asked_for_the_proposal_and_the_two_types() {
        let uri = "file:///home/ana/My%20shots/Invoice".to_owned();
        let (progress, seen) = ask_fake(Some(Reply::File(uri, Some("*.shoto"))), &proposal());
        assert_eq!(
            progress,
            [
                Progress::Asked,
                Progress::Answered(Answer::Chosen(
                    PathBuf::from("/home/ana/My shots/Invoice.shoto"),
                    Listed::Document
                ))
            ]
        );
        let (title, options) = seen.unwrap();
        assert_eq!(title, "Save");
        let text = |key: &str| -> String { options[key].try_clone().unwrap().try_into().unwrap() };
        assert_eq!(text("current_name"), "007.png");
        let folder: Vec<u8> = options["current_folder"]
            .try_clone()
            .unwrap()
            .try_into()
            .unwrap();
        assert_eq!(folder, "/home/ana/Bureau é\0".as_bytes());
        let modal: bool = options["modal"].try_clone().unwrap().try_into().unwrap();
        assert!(modal);
        let filters: Vec<(String, Vec<(u32, String)>)> =
            options["filters"].try_clone().unwrap().try_into().unwrap();
        assert_eq!(
            filters,
            [
                ("PNG image".to_owned(), vec![(0, "*.png".to_owned())]),
                (
                    "Editable Shotoshot image, keeps the whole screen".to_owned(),
                    vec![(0, "*.shoto".to_owned())]
                ),
            ]
        );
        let current: (String, Vec<(u32, String)>) = options["current_filter"]
            .try_clone()
            .unwrap()
            .try_into()
            .unwrap();
        assert_eq!(current, filters[0], "PNG listed, never the editable type");
    }

    #[test]
    fn a_chosen_name_without_a_type_is_a_png() {
        let uri = "file:///tmp/shot".to_owned();
        let (progress, _) = ask_fake(Some(Reply::File(uri, None)), &proposal());
        assert_eq!(
            progress.last(),
            Some(&Progress::Answered(Answer::Chosen(
                PathBuf::from("/tmp/shot.png"),
                Listed::Image
            )))
        );
    }

    #[test]
    fn cancelled_failed_or_missing_choosers_say_so() {
        let answered = |reply| ask_fake(reply, &proposal()).0;
        assert_eq!(
            answered(Some(Reply::Code(1))),
            [Progress::Asked, Progress::Answered(Answer::Cancelled)]
        );
        assert_eq!(
            answered(Some(Reply::Code(2))),
            [Progress::Asked, Progress::Answered(Answer::Unavailable)]
        );
        // No FileChooser on the bus: never asked, so the default folder takes the save.
        assert_eq!(answered(None), [Progress::Answered(Answer::Unavailable)]);
    }
}
