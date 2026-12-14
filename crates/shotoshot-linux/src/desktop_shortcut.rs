//! ROLE: Binds the capture shortcut in the desktop's own settings (labwc, GNOME, KDE, XFCE,
//! Cinnamon), taking a bare Print Screen from its screenshot tool, and undoes it at uninstall.
//! OWNER: The shortcut window (`--setup`) applies; `--linux-shortcut-off` (uninstall) restores;
//! `--linux-shortcut-keep` (an update) records that the user binds the key himself.
//! INVARIANTS: `shortcut.txt` in the settings folder records what was set and the desktop value
//! it replaced; no record means the window has never been answered. Only the desktop value
//! Shotoshot changed is put back, and only while it is still what Shotoshot wrote.
use shotoshot_core::desktop_shortcut::{
    self as text, Desktop, GNOME_PATH, PRINT_SCREEN, QT_PRINT, Record,
};
use shotoshot_core::labwc_loupe::RC_SKELETON;
use shotoshot_text::{Key, Text};
use std::{error::Error, fs, path::PathBuf, process::Command};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

/// The desktop of this session, when Shotoshot can set its shortcuts.
pub fn desktop() -> Option<Desktop> {
    Desktop::detect(
        &std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default(),
        std::env::var_os("LABWC_PID").is_some(),
    )
}

fn record_path() -> PathBuf {
    crate::settings::folder().join("shortcut.txt")
}
fn read_record() -> Result<Option<Record>> {
    match fs::read_to_string(record_path()) {
        Ok(text) => Ok(Some(Record::parse(&text).ok_or("damaged shortcut record")?)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}
fn write_record(record: &Record) -> Result<()> {
    let path = record_path();
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    Ok(fs::write(path, record.to_text())?)
}

/// Whether the first-install window still has to ask for the key.
pub fn needs_setup() -> bool {
    matches!(read_record(), Ok(None))
}

/// The capture key Shotoshot bound in the desktop, as recorded; None when it bound none.
pub fn recorded() -> Option<(u32, u32)> {
    read_record()
        .ok()
        .flatten()
        .filter(|record| record.desktop.is_some())
        .map(|record| record.shortcut)
}

/// An update over a version that never asked: the key stays the user's business.
pub fn keep() -> Result<()> {
    if read_record()?.is_none() {
        write_record(&Record::default())?;
    }
    Ok(())
}

/// The command a shortcut runs: this program, captured.
pub fn command() -> Result<String> {
    let exe = std::env::current_exe()?;
    Ok(text::capture_command(&exe.to_string_lossy()))
}

/// Binds `mods`+`key` to the capture on `desktop` and records it; a former binding of
/// Shotoshot is undone first. On failure nothing stays changed.
pub fn apply(desktop: Desktop, mods: u32, key: u32) -> Result<()> {
    if let Some(former) = read_record()? {
        restore_record(&former)?;
    }
    let command = command()?;
    let shell = &mut System;
    let native = match desktop {
        Desktop::Labwc => labwc::apply(mods, key, &command).map(|()| None),
        Desktop::Gnome => gnome::apply(shell, mods, key, &command),
        Desktop::Kde => kde::apply(mods, key, &command).map_err(|error| {
            // kglobalaccel before KDE Frameworks 5.90 lacks these calls: the user binds the
            // key himself, as on a desktop Shotoshot does not know.
            if error.is::<zbus::Error>() {
                let by_hand = Text::with(Key::NoticeLinuxBindByHand, &[("command", &command)]);
                crate::failure::visible(by_hand).into()
            } else {
                error
            }
        }),
        Desktop::Xfce => xfce::apply(shell, mods, key, &command),
        Desktop::Cinnamon => cinnamon::apply(shell, mods, key, &command),
    }?;
    write_record(&Record {
        desktop: Some(desktop),
        shortcut: (mods, key),
        native,
    })
}

/// Undoes what Shotoshot set and forgets it: uninstalling. A later install asks again.
pub fn restore() -> Result<()> {
    if let Some(record) = read_record()? {
        restore_record(&record)?;
    }
    match fs::remove_file(record_path()) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}
fn restore_record(record: &Record) -> Result<()> {
    let (mods, key) = record.shortcut;
    let native = record.native.as_deref();
    let shell = &mut System;
    match record.desktop {
        None => Ok(()),
        Some(Desktop::Labwc) => labwc::restore(),
        Some(Desktop::Gnome) => gnome::restore(shell, native),
        Some(Desktop::Kde) => kde::restore(mods, key, native),
        Some(Desktop::Xfce) => xfce::restore(shell, mods, key, native),
        Some(Desktop::Cinnamon) => cinnamon::restore(shell, native),
    }
}

/// Runs the desktops' own tools (gsettings, xfconf-query): the real ones, or in the tests a
/// fake desktop that answers as the tool would.
pub(crate) trait Shell {
    /// Runs `program` and returns what it printed; its error output becomes the failure.
    fn run(&mut self, program: &str, args: &[&str]) -> Result<String>;
}

/// The tools installed in this session.
struct System;
impl Shell for System {
    fn run(&mut self, program: &str, args: &[&str]) -> Result<String> {
        let output = Command::new(program)
            .args(args)
            .output()
            .map_err(|e| format!("{program}: {e}"))?;
        if !output.status.success() {
            let said = String::from_utf8_lossy(&output.stderr);
            return Err(format!("{program} {}: {}", args.join(" "), said.trim()).into());
        }
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }
}

fn is_bare_print(mods: u32, key: u32) -> bool {
    mods == 0 && key == PRINT_SCREEN
}
fn unknown_key() -> Box<dyn Error> {
    "this key has no name on Linux desktops".into()
}
/// Whether a desktop command is Shotoshot's capture (`command`), wherever it was installed.
fn is_capture(command: &str) -> bool {
    command.contains("shotoshot") && command.trim_end().ends_with(" --capture")
}

/// A GSettings value holding keys: a string array (most versions) or a single string (the
/// oldest media keys), as `gsettings get` prints it.
#[derive(Clone, Debug, PartialEq)]
enum Keys {
    List(Vec<String>),
    One(String),
}
impl Keys {
    fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        if let Some(list) = text::strv_parse(text) {
            return Some(Self::List(list));
        }
        let quote = text.chars().next().filter(|c| *c == '\'' || *c == '"')?;
        let inner = text.strip_prefix(quote)?.strip_suffix(quote)?;
        Some(Self::One(inner.replace("\\'", "'").replace("\\\\", "\\")))
    }
    fn format(&self) -> String {
        match self {
            Self::List(list) => text::strv_format(list),
            Self::One(one) => text::gvariant_string(one),
        }
    }
    /// The keys without a bare Print Screen; None when it has none.
    fn without_print(&self) -> Option<Self> {
        match self {
            Self::List(list) if list.iter().any(|k| k == "Print") => Some(Self::List(
                list.iter().filter(|k| *k != "Print").cloned().collect(),
            )),
            Self::One(one) if one == "Print" => Some(Self::One(String::new())),
            _ => None,
        }
    }
}

/// GSettings through `gsettings`, the way every GTK desktop stores its shortcuts.
struct Gsettings<'s>(&'s mut dyn Shell);
impl Gsettings<'_> {
    fn get(&mut self, schema: &str, key: &str) -> Result<String> {
        self.0.run("gsettings", &["get", schema, key])
    }
    fn set(&mut self, schema: &str, key: &str, value: &str) -> Result<()> {
        self.0
            .run("gsettings", &["set", schema, key, value])
            .map(drop)
    }
    fn reset(&mut self, schema: &str, key: &str) -> Result<()> {
        self.0.run("gsettings", &["reset", schema, key]).map(drop)
    }
    fn strv(&mut self, schema: &str, key: &str) -> Result<Vec<String>> {
        let printed = self.get(schema, key)?;
        text::strv_parse(&printed).ok_or_else(|| format!("{schema} {key}: {printed}").into())
    }
    fn keys(&mut self, schema: &str, key: &str) -> Result<Keys> {
        let printed = self.get(schema, key)?;
        Keys::parse(&printed).ok_or_else(|| format!("{schema} {key}: {printed}").into())
    }
    fn string(&mut self, schema: &str, key: &str) -> Result<String> {
        match self.keys(schema, key)? {
            Keys::One(one) => Ok(one),
            Keys::List(_) => Err(format!("{schema} {key} is not a string").into()),
        }
    }
    /// Takes a bare Print from `schema`'s `key`: the keys it had, as text, when it had it.
    fn take_print(&mut self, schema: &str, key: &str) -> Result<Option<String>> {
        let before = self.keys(schema, key)?;
        let Some(after) = before.without_print() else {
            return Ok(None);
        };
        self.set(schema, key, &after.format())?;
        Ok(Some(before.format()))
    }
    /// Gives Print back to `schema`'s `key`, as `native` recorded it, unless the user has
    /// changed its keys since Shotoshot took it.
    fn give_print(&mut self, schema: &str, key: &str, native: &str) -> Result<()> {
        let Some(native) = Keys::parse(native) else {
            return Ok(());
        };
        if Some(self.keys(schema, key)?) == native.without_print() {
            self.set(schema, key, &native.format())?;
        }
        Ok(())
    }
}

mod labwc {
    use super::*;

    pub fn apply(mods: u32, key: u32, command: &str) -> Result<()> {
        let key = text::labwc_key(mods, key).ok_or_else(unknown_key)?;
        let files = crate::magnifier::Files::locate();
        let rc = files.read(&files.rc)?;
        let written = text::rc_with(
            rc.as_deref(),
            &files.base(),
            &files.bindings(rc.as_deref()),
            &key,
            command,
        )
        .ok_or("labwc's rc.xml has no </openbox_config>")?;
        crate::magnifier::write(&files.rc, &written)?;
        crate::magnifier::reconfigure()
    }
    pub fn restore() -> Result<()> {
        let files = crate::magnifier::Files::locate();
        let Some(rc) = files.read(&files.rc)?.filter(|t| text::rc_has_block(t)) else {
            return Ok(());
        };
        let rest =
            text::rc_without(&rc, RC_SKELETON).and_then(|_| text::rc_without(&rc, &files.system()));
        crate::magnifier::put(&files.rc, rest.as_deref())?;
        if crate::magnifier::available() {
            crate::magnifier::reconfigure()?;
        }
        Ok(())
    }
}

mod gnome {
    //! GNOME 42 and later: gnome-shell's screenshot interface holds Print. Before 42 (Ubuntu
    //! 20.04, Debian 11) gnome-shell has no such key and gnome-settings-daemon's media keys
    //! hold it, a string array since 3.34 and a single string before.
    use super::*;
    const SHELL: &str = "org.gnome.shell.keybindings";
    const SCREENSHOT_UI: &str = "show-screenshot-ui";
    const MEDIA_KEYS: &str = "org.gnome.settings-daemon.plugins.media-keys";
    const SCREENSHOT: &str = "screenshot";
    const LIST: &str = "custom-keybindings";
    /// Marks a recorded value as the media keys' rather than gnome-shell's.
    const OLD: &str = "media-keys ";

    fn ours() -> String {
        format!("{MEDIA_KEYS}.custom-keybinding:{GNOME_PATH}")
    }

    /// Takes Print from whichever key holds it on this GNOME: the value it had, as recorded.
    fn take_print(settings: &mut Gsettings) -> Result<Option<String>> {
        match settings.keys(SHELL, SCREENSHOT_UI) {
            Ok(_) => settings.take_print(SHELL, SCREENSHOT_UI),
            Err(newer) => match settings.take_print(MEDIA_KEYS, SCREENSHOT) {
                Ok(taken) => Ok(taken.map(|value| format!("{OLD}{value}"))),
                Err(_) => Err(newer),
            },
        }
    }

    /// Returns the screenshot keys GNOME had when Shotoshot took Print from them.
    pub fn apply(
        shell: &mut dyn Shell,
        mods: u32,
        key: u32,
        command: &str,
    ) -> Result<Option<String>> {
        let binding = text::gtk_accelerator(mods, key).ok_or_else(unknown_key)?;
        let mut settings = Gsettings(shell);
        // GNOME's screenshot tool must let Print go before gnome-settings-daemon can take it.
        let native = if is_bare_print(mods, key) {
            take_print(&mut settings)?
        } else {
            None
        };
        let added = (|| -> Result<()> {
            let mut list = settings.strv(MEDIA_KEYS, LIST)?;
            if !list.iter().any(|p| p == GNOME_PATH) {
                list.push(GNOME_PATH.into());
                settings.set(MEDIA_KEYS, LIST, &text::strv_format(&list))?;
            }
            let ours = ours();
            settings.set(&ours, "name", "'Shotoshot'")?;
            settings.set(&ours, "command", &text::gvariant_string(command))?;
            settings.set(&ours, "binding", &text::gvariant_string(&binding))?;
            Ok(())
        })();
        if let Err(error) = added {
            let _ = restore(settings.0, native.as_deref());
            return Err(error);
        }
        Ok(native)
    }
    pub fn restore(shell: &mut dyn Shell, native: Option<&str>) -> Result<()> {
        let mut settings = Gsettings(shell);
        let ours = ours();
        for key in ["binding", "command", "name"] {
            settings.reset(&ours, key)?;
        }
        let list = settings.strv(MEDIA_KEYS, LIST)?;
        if list.iter().any(|p| p == GNOME_PATH) {
            let rest: Vec<String> = list.into_iter().filter(|p| p != GNOME_PATH).collect();
            settings.set(MEDIA_KEYS, LIST, &text::strv_format(&rest))?;
        }
        // Print goes back to the screenshot tool unless the user has set its keys since.
        match native {
            Some(native) => match native.strip_prefix(OLD) {
                Some(old) => settings.give_print(MEDIA_KEYS, SCREENSHOT, old),
                None => settings.give_print(SHELL, SCREENSHOT_UI, native),
            },
            None => Ok(()),
        }
    }
}

mod cinnamon {
    //! Cinnamon keeps custom shortcuts as relocatable `custom-keybinding` entries named in
    //! `custom-list` (cinnamon-settings names them `customN`); its media keys hold Print.
    use super::*;
    const KEYBINDINGS: &str = "org.cinnamon.desktop.keybindings";
    const LIST: &str = "custom-list";
    const ENTRY: &str = "org.cinnamon.desktop.keybindings.custom-keybinding";
    const ENTRIES: &str = "/org/cinnamon/desktop/keybindings/custom-keybindings/";
    const MEDIA_KEYS: &str = "org.cinnamon.desktop.keybindings.media-keys";
    const SCREENSHOT: &str = "screenshot";

    fn entry(name: &str) -> String {
        format!("{ENTRY}:{ENTRIES}{name}/")
    }
    /// The entries of `list` that run Shotoshot's capture.
    fn ours(settings: &mut Gsettings, list: &[String]) -> Vec<String> {
        list.iter()
            .filter(|name| {
                settings
                    .string(&entry(name), "command")
                    .is_ok_and(|command| is_capture(&command))
            })
            .cloned()
            .collect()
    }

    /// Returns the screenshot keys Cinnamon had when Shotoshot took Print from them.
    pub fn apply(
        shell: &mut dyn Shell,
        mods: u32,
        key: u32,
        command: &str,
    ) -> Result<Option<String>> {
        let binding = text::gtk_accelerator(mods, key).ok_or_else(unknown_key)?;
        let mut settings = Gsettings(shell);
        let native = if is_bare_print(mods, key) {
            settings.take_print(MEDIA_KEYS, SCREENSHOT)?
        } else {
            None
        };
        let added = (|| -> Result<()> {
            let mut list = settings.strv(KEYBINDINGS, LIST)?;
            let name = match ours(&mut settings, &list).into_iter().next() {
                Some(name) => name,
                None => (0..)
                    .map(|n| format!("custom{n}"))
                    .find(|name| !list.contains(name))
                    .ok_or("no free custom shortcut")?,
            };
            let at = entry(&name);
            settings.set(&at, "name", "'Shotoshot'")?;
            settings.set(&at, "command", &text::gvariant_string(command))?;
            settings.set(
                &at,
                "binding",
                &text::strv_format(std::slice::from_ref(&binding)),
            )?;
            // Listed last: Cinnamon reads the entry when the list changes.
            if !list.contains(&name) {
                list.push(name);
                settings.set(KEYBINDINGS, LIST, &text::strv_format(&list))?;
            }
            Ok(())
        })();
        if let Err(error) = added {
            let _ = restore(settings.0, native.as_deref());
            return Err(error);
        }
        Ok(native)
    }
    pub fn restore(shell: &mut dyn Shell, native: Option<&str>) -> Result<()> {
        let mut settings = Gsettings(shell);
        let list = settings.strv(KEYBINDINGS, LIST)?;
        let ours = ours(&mut settings, &list);
        if !ours.is_empty() {
            let rest: Vec<String> = list.into_iter().filter(|n| !ours.contains(n)).collect();
            settings.set(KEYBINDINGS, LIST, &text::strv_format(&rest))?;
            for name in &ours {
                for key in ["binding", "command", "name"] {
                    settings.reset(&entry(name), key)?;
                }
            }
        }
        match native {
            Some(native) => settings.give_print(MEDIA_KEYS, SCREENSHOT, native),
            None => Ok(()),
        }
    }
}

mod xfce {
    use super::*;
    const CHANNEL: &str = "xfce4-keyboard-shortcuts";

    fn property(mods: u32, key: u32) -> Result<String> {
        let accel = text::gtk_accelerator(mods, key).ok_or_else(unknown_key)?;
        Ok(format!("/commands/custom/{accel}"))
    }
    fn read(shell: &mut dyn Shell, property: &str) -> Option<String> {
        shell
            .run("xfconf-query", &["-c", CHANNEL, "-p", property])
            .ok()
            .map(|v| v.trim_end_matches('\n').to_owned())
    }

    /// Returns the command the key ran before (xfce4-screenshooter for Print Screen).
    pub fn apply(
        shell: &mut dyn Shell,
        mods: u32,
        key: u32,
        command: &str,
    ) -> Result<Option<String>> {
        // Without it XFCE reads its built-in shortcuts, and a custom tree holding only ours
        // would drop all the others.
        if read(shell, "/commands/custom/override").as_deref() != Some("true") {
            return Err("xfce4-keyboard-shortcuts has no custom shortcuts yet".into());
        }
        let property = property(mods, key)?;
        let native = read(shell, &property);
        shell.run(
            "xfconf-query",
            &[
                "-c", CHANNEL, "-p", &property, "-n", "-t", "string", "-s", command,
            ],
        )?;
        Ok(native)
    }
    pub fn restore(shell: &mut dyn Shell, mods: u32, key: u32, native: Option<&str>) -> Result<()> {
        let property = property(mods, key)?;
        if !read(shell, &property).is_some_and(|v| v.contains("shotoshot")) {
            return Ok(());
        }
        match native {
            Some(native) => shell
                .run(
                    "xfconf-query",
                    &["-c", CHANNEL, "-p", &property, "-s", native],
                )
                .map(drop),
            None => shell
                .run("xfconf-query", &["-c", CHANNEL, "-p", &property, "-r"])
                .map(drop),
        }
    }
}

mod kde {
    //! kglobalaccel over D-Bus: Spectacle's launch shortcut loses Print, and a desktop entry
    //! of Shotoshot's own, which kglobalaccel launches itself, gets the key.
    use super::*;
    use zbus::blocking::{Connection, Proxy};

    const COMPONENT: &str = "shotoshot-capture.desktop";
    const SPECTACLE: [&str; 4] = ["org.kde.spectacle.desktop", "_launch", "", ""];
    /// kglobalaccel's `NoAutoloading`: the keys given, not the ones it remembered.
    const NO_AUTOLOADING: u32 = 4;
    /// `QList<QKeySequence>` on D-Bus: each sequence is a struct of its keys, unused ones 0.
    type Keys = Vec<(Vec<i32>,)>;

    /// Whether `sequence` is the single key `key`, whatever padding Qt sends.
    fn is(sequence: &(Vec<i32>,), key: i32) -> bool {
        unpadded(&sequence.0) == [key]
    }
    fn unpadded(sequence: &[i32]) -> Vec<i32> {
        sequence.iter().copied().filter(|k| *k != 0).collect()
    }
    /// The sequences without padding, to compare what was read with what was recorded.
    fn plain(keys: &Keys) -> Vec<Vec<i32>> {
        keys.iter().map(|(k,)| unpadded(k)).collect()
    }

    fn accel(connection: &Connection) -> Result<Proxy<'_>> {
        Ok(Proxy::new(
            connection,
            "org.kde.kglobalaccel",
            "/kglobalaccel",
            "org.kde.KGlobalAccel",
        )?)
    }
    fn ours() -> [&'static str; 4] {
        [COMPONENT, "_launch", "Shotoshot", "Capture"]
    }
    fn entry() -> PathBuf {
        let data = std::env::var_os("XDG_DATA_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".local/share")
            });
        data.join("kglobalaccel").join(COMPONENT)
    }
    fn to_text(keys: &Keys) -> String {
        keys.iter()
            .map(|(k,)| k.iter().map(i32::to_string).collect::<Vec<_>>().join("+"))
            .collect::<Vec<_>>()
            .join(" ")
    }
    fn from_text(text: &str) -> Keys {
        text.split_whitespace()
            .map(|seq| (seq.split('+').filter_map(|k| k.parse().ok()).collect(),))
            .collect()
    }

    /// Returns Spectacle's launch keys as they were when Print was taken from them.
    pub fn apply(mods: u32, key: u32, command: &str) -> Result<Option<String>> {
        let wanted = text::qt_key(mods, key).ok_or_else(unknown_key)?;
        let connection = Connection::session()?;
        let accel = accel(&connection)?;
        let mut native = None;
        if is_bare_print(mods, key) {
            let before: Keys = accel.call("shortcutKeys", &(SPECTACLE.to_vec(),))?;
            if before.iter().any(|k| is(k, QT_PRINT)) {
                let after: Keys = before
                    .iter()
                    .filter(|k| !is(k, QT_PRINT))
                    .cloned()
                    .collect();
                accel.call::<_, _, ()>("setForeignShortcutKeys", &(SPECTACLE.to_vec(), after))?;
                native = Some(to_text(&before));
            }
        }
        let path = entry();
        if let Some(folder) = path.parent() {
            fs::create_dir_all(folder)?;
        }
        fs::write(
            &path,
            format!(
                "[Desktop Entry]\nType=Application\nName=Shotoshot\nExec={command}\nIcon=shotoshot\nX-KDE-GlobalAccel-CommandShortcut=true\n"
            ),
        )?;
        let bound = (|| -> Result<()> {
            accel.call::<_, _, ()>("doRegister", &(ours().to_vec(),))?;
            let keys: Keys = vec![(vec![wanted],)];
            let set: Keys =
                accel.call("setShortcutKeys", &(ours().to_vec(), keys, NO_AUTOLOADING))?;
            if !set.iter().any(|k| is(k, wanted)) {
                return Err("kglobalaccel kept the key for another action".into());
            }
            Ok(())
        })();
        if let Err(error) = bound {
            let _ = restore(mods, key, native.as_deref());
            return Err(error);
        }
        Ok(native)
    }
    pub fn restore(_: u32, _: u32, native: Option<&str>) -> Result<()> {
        let connection = Connection::session()?;
        let accel = accel(&connection)?;
        let _: bool = accel.call("unregister", &(COMPONENT, "_launch"))?;
        match fs::remove_file(entry()) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
        if let Some(native) = native {
            let now: Keys = accel.call("shortcutKeys", &(SPECTACLE.to_vec(),))?;
            let before = from_text(native);
            let taken: Keys = before
                .iter()
                .filter(|k| !is(k, QT_PRINT))
                .cloned()
                .collect();
            if plain(&now) == plain(&taken) {
                accel.call::<_, _, ()>("setForeignShortcutKeys", &(SPECTACLE.to_vec(), before))?;
            }
        }
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn spectacle_keys_survive_the_record() {
            let keys: Keys = vec![(vec![QT_PRINT],), (vec![0x1200_0053, 0x41],)];
            assert_eq!(from_text(&to_text(&keys)), keys);
        }
    }
}

/// `--linux-setup-probe`: binds Print Screen on this desktop as the window's Save does, checks
/// the desktop holds it, then puts everything back and checks nothing is left. The record and
/// the settings are never touched.
pub fn probe() -> Result<()> {
    let desktop = desktop().ok_or("setup probe: no desktop Shotoshot sets")?;
    if desktop != Desktop::Labwc {
        return Err(format!("setup probe: {} is not checked here", desktop.tag()).into());
    }
    let files = crate::magnifier::Files::locate();
    let before = files.read(&files.rc)?;
    let command = command()?;
    let applied = labwc::apply(0, PRINT_SCREEN, &command);
    let written = files.read(&files.rc)?;
    let restored = labwc::restore();
    let after = files.read(&files.rc)?;
    applied?;
    restored?;
    let written = written.unwrap_or_default();
    if !written.contains("<keybind key=\"Print\">") || !written.contains(&command) {
        return Err(format!("setup probe: rc.xml without the keybind:\n{written}").into());
    }
    if after != before {
        return Err("setup probe: rc.xml not given back byte for byte".into());
    }
    println!("setup: Print bound in labwc's rc.xml, then given back byte for byte");
    Ok(())
}

#[cfg(test)]
mod tests {
    //! Each desktop's command sequence against a fake of its tool: what was set, and that
    //! undoing gives every value back.
    use super::*;
    use std::collections::BTreeMap;

    const COMMAND: &str = "'/home/me/.local/bin/shotoshot' --capture";

    /// gsettings over a table of `schema[:path] key` values; a key it lacks fails as
    /// gsettings does, `reset` brings back the default.
    #[derive(Default)]
    struct FakeGsettings {
        defaults: BTreeMap<String, String>,
        values: BTreeMap<String, String>,
        calls: Vec<String>,
    }
    impl FakeGsettings {
        fn with(defaults: &[(&str, &str)]) -> Self {
            Self {
                defaults: defaults
                    .iter()
                    .map(|(k, v)| (k.to_string(), v.to_string()))
                    .collect(),
                ..Self::default()
            }
        }
        fn value(&self, key: &str) -> Option<&String> {
            self.values.get(key).or_else(|| self.defaults.get(key))
        }
        /// Relocatable entries exist under any path: their keys default to empty.
        fn known(&self, key: &str) -> bool {
            self.defaults.contains_key(key) || key.contains(".custom-keybinding:")
        }
        /// Every value as it is now, defaults included, written the way `set` writes it
        /// (`@as []` and `[]` are the same list).
        fn now(&self) -> BTreeMap<String, String> {
            let mut all = self.defaults.clone();
            all.extend(self.values.clone());
            all.into_iter()
                .map(|(k, v)| {
                    let v = Keys::parse(&v).map_or(v, |keys| keys.format());
                    (k, v)
                })
                .collect()
        }
    }
    impl Shell for FakeGsettings {
        fn run(&mut self, program: &str, args: &[&str]) -> Result<String> {
            assert_eq!(program, "gsettings");
            self.calls.push(args.join(" "));
            let key = format!("{} {}", args[1], args[2]);
            if !self.known(&key) {
                return Err(format!("No such key “{}”", args[2]).into());
            }
            match args[0] {
                "get" => Ok(format!(
                    "{}\n",
                    self.value(&key).map_or("''", String::as_str)
                )),
                "set" => {
                    self.values.insert(key, args[3].to_owned());
                    Ok(String::new())
                }
                "reset" => {
                    self.values.remove(&key);
                    Ok(String::new())
                }
                other => panic!("unexpected gsettings {other}"),
            }
        }
    }

    const GNOME_LIST: &str = "org.gnome.settings-daemon.plugins.media-keys custom-keybindings";
    const GNOME_OURS: &str = "org.gnome.settings-daemon.plugins.media-keys.custom-keybinding:/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/shotoshot/";

    #[test]
    fn gnome_42_takes_print_from_the_screenshot_interface() {
        let mut gnome = FakeGsettings::with(&[
            (
                "org.gnome.shell.keybindings show-screenshot-ui",
                "['Print']",
            ),
            (GNOME_LIST, "@as []"),
        ]);
        let before = gnome.now();
        let native = gnome::apply(&mut gnome, 0, PRINT_SCREEN, COMMAND).unwrap();
        assert_eq!(native.as_deref(), Some("['Print']"));
        let now = gnome.now();
        assert_eq!(now["org.gnome.shell.keybindings show-screenshot-ui"], "[]");
        assert_eq!(now[GNOME_LIST], format!("['{GNOME_PATH}']"));
        assert_eq!(now[&format!("{GNOME_OURS} binding")], "'Print'");
        assert_eq!(
            now[&format!("{GNOME_OURS} command")],
            text::gvariant_string(COMMAND)
        );
        // Print is freed before it is bound: mutter refuses a key already taken.
        let freed = gnome
            .calls
            .iter()
            .position(|c| c.contains("show-screenshot-ui []"))
            .unwrap();
        let bound = gnome
            .calls
            .iter()
            .position(|c| c.ends_with("binding 'Print'"))
            .unwrap();
        assert!(freed < bound, "{:?}", gnome.calls);
        gnome::restore(&mut gnome, native.as_deref()).unwrap();
        assert_eq!(gnome.now(), before);
    }

    #[test]
    fn gnome_before_42_takes_print_from_the_media_keys() {
        for (old, freed) in [("['Print']", "[]"), ("'Print'", "''")] {
            let mut gnome = FakeGsettings::with(&[
                (
                    "org.gnome.settings-daemon.plugins.media-keys screenshot",
                    old,
                ),
                (GNOME_LIST, "['/custom0/']"),
            ]);
            let before = gnome.now();
            let native = gnome::apply(&mut gnome, 0, PRINT_SCREEN, COMMAND).unwrap();
            let now = gnome.now();
            assert_eq!(
                now["org.gnome.settings-daemon.plugins.media-keys screenshot"],
                freed
            );
            assert_eq!(now[GNOME_LIST], format!("['/custom0/', '{GNOME_PATH}']"));
            gnome::restore(&mut gnome, native.as_deref()).unwrap();
            assert_eq!(gnome.now(), before, "{old}");
        }
    }

    #[test]
    fn gnome_keeps_print_where_the_user_put_it_since() {
        let mut gnome = FakeGsettings::with(&[
            (
                "org.gnome.shell.keybindings show-screenshot-ui",
                "['Print']",
            ),
            (GNOME_LIST, "@as []"),
        ]);
        let native = gnome::apply(&mut gnome, 0, PRINT_SCREEN, COMMAND).unwrap();
        gnome
            .run(
                "gsettings",
                &[
                    "set",
                    "org.gnome.shell.keybindings",
                    "show-screenshot-ui",
                    "['<Super>s']",
                ],
            )
            .unwrap();
        gnome::restore(&mut gnome, native.as_deref()).unwrap();
        assert_eq!(
            gnome.now()["org.gnome.shell.keybindings show-screenshot-ui"],
            "['<Super>s']"
        );
    }

    #[test]
    fn gnome_with_another_key_leaves_print_alone() {
        let mut gnome = FakeGsettings::with(&[
            (
                "org.gnome.shell.keybindings show-screenshot-ui",
                "['Print']",
            ),
            (GNOME_LIST, "@as []"),
        ]);
        let native = gnome::apply(&mut gnome, CTRL_SHIFT, 0x41, COMMAND).unwrap();
        assert_eq!(native, None);
        assert_eq!(
            gnome.now()[&format!("{GNOME_OURS} binding")],
            "'<Primary><Shift>a'"
        );
        assert!(
            !gnome
                .calls
                .iter()
                .any(|c| c.contains("show-screenshot-ui ["))
        );
    }
    const CTRL_SHIFT: u32 =
        shotoshot_core::desktop_shortcut::CTRL | shotoshot_core::desktop_shortcut::SHIFT;

    const CINNAMON_LIST: &str = "org.cinnamon.desktop.keybindings custom-list";
    const CINNAMON_MEDIA: &str = "org.cinnamon.desktop.keybindings.media-keys screenshot";
    fn cinnamon_entry(name: &str, key: &str) -> String {
        format!(
            "org.cinnamon.desktop.keybindings.custom-keybinding:/org/cinnamon/desktop/keybindings/custom-keybindings/{name}/ {key}"
        )
    }

    #[test]
    fn cinnamon_takes_print_from_its_media_keys_and_adds_a_custom_entry() {
        let mut cinnamon = FakeGsettings::with(&[
            (CINNAMON_MEDIA, "['Print', 'XF86Screenshot']"),
            (CINNAMON_LIST, "['__dummy__', 'custom0']"),
        ]);
        cinnamon
            .values
            .insert(cinnamon_entry("custom0", "command"), "'firefox'".into());
        let before = cinnamon.now();
        let native = cinnamon::apply(&mut cinnamon, 0, PRINT_SCREEN, COMMAND).unwrap();
        assert_eq!(native.as_deref(), Some("['Print', 'XF86Screenshot']"));
        let now = cinnamon.now();
        assert_eq!(now[CINNAMON_MEDIA], "['XF86Screenshot']");
        assert_eq!(now[CINNAMON_LIST], "['__dummy__', 'custom0', 'custom1']");
        assert_eq!(now[&cinnamon_entry("custom1", "binding")], "['Print']");
        assert_eq!(
            now[&cinnamon_entry("custom1", "command")],
            text::gvariant_string(COMMAND)
        );
        // The entry is complete before the list names it.
        let listed = cinnamon
            .calls
            .iter()
            .position(|c| c.contains("custom-list ["))
            .unwrap();
        let commanded = cinnamon
            .calls
            .iter()
            .position(|c| c.starts_with("set") && c.contains("custom1/ command"))
            .unwrap();
        assert!(commanded < listed, "{:?}", cinnamon.calls);
        // Binding again reuses Shotoshot's entry.
        cinnamon::apply(&mut cinnamon, CTRL_SHIFT, 0x41, COMMAND).unwrap();
        assert_eq!(
            cinnamon.now()[CINNAMON_LIST],
            "['__dummy__', 'custom0', 'custom1']"
        );
        cinnamon::restore(&mut cinnamon, native.as_deref()).unwrap();
        assert_eq!(cinnamon.now(), before);
    }

    /// xfconf-query over a table of properties of the shortcut channel.
    #[derive(Default)]
    struct FakeXfconf(BTreeMap<String, String>);
    impl Shell for FakeXfconf {
        fn run(&mut self, program: &str, args: &[&str]) -> Result<String> {
            assert_eq!(program, "xfconf-query");
            assert_eq!(&args[..2], ["-c", "xfce4-keyboard-shortcuts"]);
            let property = args[3].to_owned();
            match &args[4..] {
                [] => self
                    .0
                    .get(&property)
                    .map(|v| format!("{v}\n"))
                    .ok_or_else(|| "Property does not exist".into()),
                ["-n", "-t", "string", "-s", value] | ["-s", value] => {
                    self.0.insert(property, value.to_string());
                    Ok(String::new())
                }
                ["-r"] => {
                    self.0.remove(&property);
                    Ok(String::new())
                }
                other => panic!("unexpected xfconf-query {other:?}"),
            }
        }
    }

    #[test]
    fn xfce_swaps_the_print_command_and_gives_it_back() {
        let mut xfce = FakeXfconf(
            [
                ("/commands/custom/override", "true"),
                ("/commands/custom/Print", "xfce4-screenshooter -f"),
            ]
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .into(),
        );
        let before = xfce.0.clone();
        let native = xfce::apply(&mut xfce, 0, PRINT_SCREEN, COMMAND).unwrap();
        assert_eq!(native.as_deref(), Some("xfce4-screenshooter -f"));
        assert_eq!(xfce.0["/commands/custom/Print"], COMMAND);
        xfce::restore(&mut xfce, 0, PRINT_SCREEN, native.as_deref()).unwrap();
        assert_eq!(xfce.0, before);
        // A new key is created, then removed.
        let native = xfce::apply(&mut xfce, CTRL_SHIFT, 0x41, COMMAND).unwrap();
        assert_eq!(native, None);
        xfce::restore(&mut xfce, CTRL_SHIFT, 0x41, None).unwrap();
        assert_eq!(xfce.0, before);
    }

    #[test]
    fn xfce_without_custom_shortcuts_is_refused_untouched() {
        let mut xfce = FakeXfconf::default();
        assert!(xfce::apply(&mut xfce, 0, PRINT_SCREEN, COMMAND).is_err());
        assert!(xfce.0.is_empty());
    }

    #[test]
    fn keys_read_both_gsettings_shapes() {
        assert_eq!(Keys::parse("'Print'\n"), Some(Keys::One("Print".into())));
        assert_eq!(
            Keys::parse("['Print', '<Alt>Print']"),
            Some(Keys::List(vec!["Print".into(), "<Alt>Print".into()]))
        );
        assert_eq!(
            Keys::One("Print".into()).without_print(),
            Some(Keys::One(String::new()))
        );
        assert_eq!(Keys::One("<Alt>Print".into()).without_print(), None);
        assert!(is_capture(COMMAND));
        assert!(!is_capture("'/usr/bin/flameshot' gui"));
    }
}
