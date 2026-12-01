//! ROLE: Hand the bare Print Screen key from the Windows Snipping Tool to Shotoshot, and give it back.
//! CONTRACT: Touches only the user's own preference (HKCU), only through a `Gate`, only to
//! register a bare Print Screen the user saved (when saving it, and each time the resident
//! starts). The previous value is kept, so leaving Print Screen or uninstalling
//! (`--restore-print-screen`) restores it. No hook, no admin rights.
//! In the Microsoft Store package, nothing is changed before the user's explicit consent, and
//! Quit gives the key back; the rules are pure, in `shotoshot_core::print_screen`.
pub use shotoshot_core::print_screen::GiveBack;
use shotoshot_core::print_screen::{self as rules, Before, State, Take};
use std::path::{Path, PathBuf};
use windows::{
    Win32::{Foundation::*, System::Registry::*, UI::Shell::FOLDERID_LocalAppData},
    core::*,
};

pub const KEY: u32 = 0x2C;
/// Backup marker for "the Windows value did not exist" (website version).
const ABSENT: u32 = u32::MAX;
const ATTEMPTS: u32 = 10;

#[derive(Clone)]
struct Place {
    key: HSTRING,
    value: HSTRING,
}
impl Place {
    fn new(key: &str, value: &str) -> Self {
        Self {
            key: key.into(),
            value: value.into(),
        }
    }
}

pub fn is_bare(modifiers: u32, key: u32) -> bool {
    modifiers == 0 && key == KEY
}

/// The only way to the Windows option that gives Print Screen to the Snipping Tool.
pub struct Gate(Kind);
enum Kind {
    /// Never reaches the option: tests, diagnostics, editors of the Store package.
    Off,
    /// The website version: the original value is kept in `backup`.
    Website { setting: Place, backup: Place },
    /// The Store package: the consent and the original value are kept in `file`.
    Store { setting: Place, file: PathBuf },
}
impl Gate {
    pub fn off() -> Self {
        Self(Kind::Off)
    }
    /// The signed-in user's option. Non-persistent sessions (tests, diagnostics) never reach
    /// it, nor does any process of the Store package but its `resident`.
    pub fn windows(persistent: bool, resident: bool) -> Result<Self> {
        Ok(Self::choose(
            persistent,
            crate::package::family_name(),
            resident,
            &crate::settings::known_folder(&FOLDERID_LocalAppData)?,
        ))
    }
    fn choose(persistent: bool, family: Option<&str>, resident: bool, local: &Path) -> Self {
        let setting = Place::new(
            "Control Panel\\Keyboard",
            "PrintScreenKeyForSnippingEnabled",
        );
        Self(match family {
            _ if !persistent => Kind::Off,
            None => Kind::Website {
                setting,
                backup: Place::new("Software\\Shotoshot", "SnippingPrintScreenBefore"),
            },
            // Windows closes the resident and its editors together to remove or update the
            // package: two of them giving back at once would each take the other's change for
            // the user's choice.
            Some(_) if !resident => Kind::Off,
            Some(family) => Kind::Store {
                setting,
                file: rules::state_path(local, family),
            },
        })
    }

    /// Whether taking a bare Print Screen needs the user's consent first. An option or a state
    /// that cannot be read asks: it is never taken for consent.
    pub fn asks(&self) -> bool {
        let Kind::Store { setting, file } = &self.0 else {
            return false;
        };
        match (read(setting), load(file)) {
            (Ok(option), state) => matches!(
                rules::take(option, state.unwrap_or_default()),
                Take::Ask | Take::Withdraw
            ),
            (Err(_), _) => true,
        }
    }
    pub fn needs_consent(&self, modifiers: u32, key: u32) -> bool {
        is_bare(modifiers, key) && self.asks()
    }
    /// The user clicked the consent button. Windows is only changed by the registration that
    /// follows. This click is also the only way to replace a damaged state.
    pub fn allow(&self) -> Result<()> {
        let Kind::Store { setting, file } = &self.0 else {
            return Ok(());
        };
        let option = read(setting)?;
        let state = load(file).unwrap_or_default();
        store(
            file,
            State {
                allowed: true,
                // Only an option that is still off is still ours to give back.
                before: state.before.filter(|_| option == Some(0)),
            },
        )
    }

    /// Whether this is the resident of the Store package.
    pub fn is_store(&self) -> bool {
        matches!(self.0, Kind::Store { .. })
    }
    /// The Store's resident starts, before any registration; `used` tells whether a capture
    /// shortcut is a bare Print Screen. Records what happened since the last run: an option the
    /// user turned on again, or shortcuts changed by the website version, end the consent.
    /// ORDER: a start may register nothing (it asks, or stays silent), so leaving this to
    /// `register` would keep a backup that is no longer ours to give back.
    pub fn settle(&self, used: bool) -> Result<()> {
        let Kind::Store { setting, file } = &self.0 else {
            return Ok(());
        };
        if !used {
            return self.give_back(GiveBack::Unused);
        }
        match rules::take(read(setting)?, load(file)?) {
            Take::Withdraw => store(file, State::default()),
            Take::Ask | Take::Free | Take::Change(_) => Ok(()),
        }
    }

    /// Runs `register`, which must report a dead registration as held (see `owned`). A bare
    /// Print Screen first turns the Snipping Tool option off, then retries briefly while Windows
    /// lets go. `Hotkey::replace` is the only caller, so no registration can skip it.
    pub fn register(
        &self,
        modifiers: u32,
        key: u32,
        mut register: impl FnMut() -> Result<()>,
    ) -> Result<()> {
        if !is_bare(modifiers, key) {
            return register();
        }
        let released = self.release()?;
        let first = register();
        if !released || !matches!(&first, Err(error) if held(error)) {
            return first;
        }
        for _ in 0..ATTEMPTS {
            std::thread::sleep(std::time::Duration::from_millis(100));
            match register() {
                Err(error) if held(&error) => {}
                other => return other,
            }
        }
        first
    }

    /// Turns the Snipping Tool option off; false when it already was, or is out of reach. An
    /// error when the user must agree first.
    fn release(&self) -> Result<bool> {
        match &self.0 {
            Kind::Off => Ok(false),
            Kind::Website { setting, backup } => {
                let current = read(setting)?;
                if current == Some(0) {
                    return Ok(false);
                }
                // ORDER: keep the backup before changing Windows, so an interruption loses nothing.
                if read(backup)?.is_none() {
                    write(backup, current.unwrap_or(ABSENT))?;
                }
                write(setting, 0)?;
                Ok(true)
            }
            Kind::Store { setting, file } => {
                let option = read(setting)?;
                if option == Some(0) {
                    return Ok(false);
                }
                match rules::take(option, load(file)?) {
                    Take::Free => Ok(false),
                    Take::Change(state) => {
                        // ORDER: as above.
                        store(file, state)?;
                        write(setting, 0)?;
                        Ok(true)
                    }
                    Take::Withdraw => {
                        store(file, State::default())?;
                        Err(no_consent())
                    }
                    Take::Ask => Err(no_consent()),
                }
            }
        }
    }

    /// Gives the key back to the Snipping Tool if this version of Shotoshot took it.
    pub fn give_back(&self, why: GiveBack) -> Result<()> {
        match &self.0 {
            Kind::Off => Ok(()),
            Kind::Website { setting, backup } => {
                let Some(before) = read(backup)? else {
                    return Ok(());
                };
                // A choice made since in Windows Settings wins: only undo Shotoshot's own 0.
                if read(setting)? == Some(0) {
                    if before == ABSENT {
                        delete(setting)?;
                    } else {
                        write(setting, before)?;
                    }
                }
                delete(backup)
            }
            Kind::Store { setting, file } => {
                let state = load(file)?;
                let back = rules::give_back(read(setting)?, state, why);
                // ORDER: Windows first: an interruption keeps the backup. The next start then
                // finds the option on and asks again, rather than leaving it off for good.
                match back.write {
                    Some(Before::Absent) => delete(setting)?,
                    Some(Before::Value(value)) => write(setting, value)?,
                    None => {}
                }
                if back.state == state {
                    Ok(())
                } else {
                    store(file, back.state)
                }
            }
        }
    }
    /// The resident ends. Only the Store package gives the key back; its consent stays.
    pub fn on_quit(&self) -> Result<()> {
        match self.0 {
            Kind::Store { .. } => self.give_back(GiveBack::Pause),
            Kind::Off | Kind::Website { .. } => Ok(()),
        }
    }
}

/// `--restore-print-screen`, run by the website's uninstaller.
pub fn restore() -> Result<()> {
    Gate::windows(true, true)?.give_back(GiveBack::Pause)
}

/// Never a "held" error: nothing holds the key, and no retry may follow.
fn no_consent() -> Error {
    Error::new(
        E_ACCESSDENIED,
        "Print Screen needs the user's consent first",
    )
}

/// The state in `file`; none yet is the default one, a damaged one is an error.
fn load(file: &Path) -> Result<State> {
    let text = match std::fs::read_to_string(file) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(State::default()),
        Err(error) => return Err(unusable(&error.to_string())),
    };
    State::decode(&text).ok_or_else(|| unusable("damaged"))
}
/// Replaces `file` in one step, so that a crash leaves the old state or the new one.
fn store(file: &Path, state: State) -> Result<()> {
    let written = || -> std::result::Result<(), String> {
        if let Some(folder) = file.parent() {
            std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
        }
        let temp = file.with_extension("tmp");
        std::fs::write(&temp, state.encode()).map_err(|e| e.to_string())?;
        crate::settings::replace(&temp, file).inspect_err(|_| {
            let _ = std::fs::remove_file(&temp);
        })
    };
    written().map_err(|detail| unusable(&detail))
}
fn unusable(detail: &str) -> Error {
    Error::new(E_FAIL, format!("Print Screen state: {detail}"))
}

/// True when the key is not ours to take: registered elsewhere, or refused without any error
/// code as Windows does for a bare Print Screen it keeps (last error cleared before the call).
pub fn held(error: &Error) -> bool {
    error.code() == already_registered() || error.code() == S_OK
}

fn already_registered() -> HRESULT {
    HRESULT::from_win32(ERROR_HOTKEY_ALREADY_REGISTERED.0)
}

/// Reads the answer to a second registration of a bare Print Screen that Windows just accepted:
/// the first one owns the key only if the second is refused as already registered.
/// PITFALL: while the Snipping Tool option is on, and still at the instant it goes off, Windows 11
/// accepts RegisterHotKey for Print Screen but the hot key is dead: it never fires, the Snipping
/// Tool or the legacy clipboard copy answers instead, other processes can still register the key
/// and a second registration is refused without an error code. It stays dead until registered
/// again; 12 ms after the option went off that was enough (build 26200, measured 2026-10-01).
pub fn owned(second: &Result<()>) -> bool {
    matches!(second, Err(error) if error.code() == already_registered())
}

/// What `register` reports for a registration that Windows accepted but keeps dead.
pub fn dead() -> Error {
    Error::from_hresult(already_registered())
}

fn read(place: &Place) -> Result<Option<u32>> {
    let mut data = 0u32;
    let mut size = std::mem::size_of::<u32>() as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            &place.key,
            &place.value,
            RRF_RT_REG_DWORD,
            None,
            Some((&mut data as *mut u32).cast()),
            Some(&mut size),
        )
    };
    if status == ERROR_FILE_NOT_FOUND {
        return Ok(None);
    }
    status.ok()?;
    Ok(Some(data))
}

fn write(place: &Place, value: u32) -> Result<()> {
    unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            &place.key,
            &place.value,
            REG_DWORD.0,
            Some((&value as *const u32).cast()),
            std::mem::size_of::<u32>() as u32,
        )
        .ok()
    }
}

fn delete(place: &Place) -> Result<()> {
    let status = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, &place.key, &place.value) };
    if status == ERROR_FILE_NOT_FOUND {
        Ok(())
    } else {
        status.ok()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use shotoshot_core::print_screen::{Before, State};

    /// CONTRACT: tests use a private HKCU key and a temporary folder, never the real Windows
    /// preference or the package's state.
    pub(crate) struct Scratch {
        root: HSTRING,
        setting: Place,
        backup: Place,
        folder: PathBuf,
    }
    impl Scratch {
        pub(crate) fn new(name: &str) -> Self {
            let id = format!("PrintScreen-{}-{name}", std::process::id());
            let root = format!("Software\\Shotoshot\\Tests\\{id}");
            let place = |key: &str, value: &str| Place {
                key: HSTRING::from(format!("{root}\\{key}")),
                value: HSTRING::from(value),
            };
            Self {
                setting: place("Keyboard", "PrintScreenKeyForSnippingEnabled"),
                backup: place("Shotoshot", "SnippingPrintScreenBefore"),
                folder: std::env::temp_dir().join(format!("Shotoshot-{id}")),
                root: HSTRING::from(root),
            }
        }
        /// The website's gate, over the scratch key.
        pub(crate) fn website(&self) -> Gate {
            Gate(Kind::Website {
                setting: self.setting.clone(),
                backup: self.backup.clone(),
            })
        }
        /// The Store's gate, over the scratch key and folder; each call is a new start.
        pub(crate) fn store(&self) -> Gate {
            Gate(Kind::Store {
                setting: self.setting.clone(),
                file: self.file(),
            })
        }
        /// In a folder that does not exist yet, as `LocalState` may not.
        fn file(&self) -> PathBuf {
            self.folder.join("LocalState").join("print-screen.txt")
        }
        pub(crate) fn option(&self) -> Option<u32> {
            read(&self.setting).unwrap()
        }
        pub(crate) fn set_option(&self, value: u32) {
            write(&self.setting, value).unwrap();
        }
        /// No file was ever written.
        pub(crate) fn untouched(&self) -> bool {
            !self.folder.exists()
        }
        fn kept(&self) -> Option<u32> {
            read(&self.backup).unwrap()
        }
        fn state(&self) -> State {
            State::decode(&std::fs::read_to_string(self.file()).unwrap()).unwrap()
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            unsafe {
                let _ = RegDeleteTreeW(HKEY_CURRENT_USER, &self.root);
                // Fails harmlessly while another test still owns a sibling key.
                let _ = RegDeleteKeyW(HKEY_CURRENT_USER, w!("Software\\Shotoshot\\Tests"));
            }
            let _ = std::fs::remove_dir_all(&self.folder);
        }
    }
    fn held_error() -> Error {
        Error::from_hresult(HRESULT::from_win32(ERROR_HOTKEY_ALREADY_REGISTERED.0))
    }

    #[test]
    fn absent_setting_is_released_then_removed_again() {
        let scratch = Scratch::new("absent");
        let gate = scratch.website();
        gate.register(0, KEY, || Ok(())).unwrap();
        assert_eq!(scratch.option(), Some(0));
        assert_eq!(scratch.kept(), Some(ABSENT));
        gate.register(0, KEY, || Ok(())).unwrap();
        assert_eq!(scratch.kept(), Some(ABSENT), "backup kept");
        gate.give_back(GiveBack::Unused).unwrap();
        assert_eq!(scratch.option(), None);
        assert_eq!(scratch.kept(), None);
        gate.give_back(GiveBack::Unused).unwrap();
    }

    #[test]
    fn enabled_setting_is_restored_unless_windows_settings_changed_it() {
        let scratch = Scratch::new("enabled");
        let gate = scratch.website();
        scratch.set_option(1);
        gate.register(0, KEY, || Ok(())).unwrap();
        gate.give_back(GiveBack::Pause).unwrap();
        assert_eq!(scratch.option(), Some(1));

        delete(&scratch.setting).unwrap();
        gate.register(0, KEY, || Ok(())).unwrap();
        scratch.set_option(1); // re-enabled from Windows Settings meanwhile
        gate.give_back(GiveBack::Pause).unwrap();
        assert_eq!(scratch.option(), Some(1));
        assert_eq!(scratch.kept(), None);
    }

    #[test]
    fn setting_already_off_is_left_alone() {
        let scratch = Scratch::new("off");
        let gate = scratch.website();
        scratch.set_option(0);
        let mut calls = 0;
        let result = gate.register(0, KEY, || {
            calls += 1;
            Err(held_error())
        });
        assert!(result.is_err());
        assert_eq!(calls, 1, "nothing to free, no retry");
        assert_eq!(scratch.kept(), None);
        gate.give_back(GiveBack::Unused).unwrap();
        assert_eq!(scratch.option(), Some(0));
    }

    #[test]
    fn held_print_screen_is_freed_and_registered_on_retry() {
        let scratch = Scratch::new("retry");
        let mut calls = 0;
        scratch
            .website()
            .register(0, KEY, || {
                calls += 1;
                if calls < 3 { Err(held_error()) } else { Ok(()) }
            })
            .unwrap();
        assert_eq!(calls, 3);
        assert_eq!(scratch.option(), Some(0));
    }

    #[test]
    fn accepted_print_screen_still_turns_the_option_off() {
        let scratch = Scratch::new("accepted");
        let mut calls = 0;
        scratch
            .website()
            .register(0, KEY, || {
                calls += 1;
                Ok(())
            })
            .unwrap();
        assert_eq!(calls, 1);
        assert_eq!(scratch.option(), Some(0));
        assert_eq!(scratch.kept(), Some(ABSENT));
    }

    #[test]
    fn only_a_refusal_as_already_registered_proves_ownership() {
        assert!(owned(&Err(held_error())));
        assert!(!owned(&Ok(())), "a second registration was accepted");
        let no_code = Error::from_hresult(S_OK);
        assert!(!owned(&Err(no_code.clone())), "refused without a code");
        assert!(held(&no_code), "a key Windows keeps is retried");
        assert!(held(&dead()), "a dead registration is retried");
    }

    #[test]
    fn every_hotkey_registration_frees_a_bare_print_screen() {
        // A thread hotkey of this test only; whether the key is free here does not matter.
        let scratch = Scratch::new("hotkey");
        let mut hotkey = crate::hotkey::Hotkey::new(HWND::default());
        let _ = hotkey.replace(&scratch.website(), 0, KEY, || Ok(()));
        assert_eq!(scratch.option(), Some(0), "option turned off");
        assert_eq!(scratch.kept(), Some(ABSENT), "previous state kept");
    }

    #[test]
    fn other_keys_and_non_persistent_sessions_never_touch_windows() {
        let scratch = Scratch::new("other");
        let (website, off) = (scratch.website(), Gate::off());
        for (mods, key, gate) in [(4, KEY, &website), (0, 19, &website), (0, KEY, &off)] {
            assert!(gate.register(mods, key, || Err(held_error())).is_err());
        }
        assert_eq!(scratch.option(), None);
        assert_eq!(scratch.kept(), None);
    }

    #[test]
    fn the_website_never_asks_and_keeps_its_key_on_quit() {
        let scratch = Scratch::new("website");
        scratch.set_option(1);
        let gate = scratch.website();
        assert!(!gate.asks());
        gate.register(0, KEY, || Ok(())).unwrap();
        gate.on_quit().unwrap();
        assert_eq!(scratch.option(), Some(0));
        assert_eq!(scratch.kept(), Some(1));
    }

    #[test]
    fn the_store_changes_nothing_before_consent() {
        let scratch = Scratch::new("no-consent");
        scratch.set_option(1);
        let gate = scratch.store();
        assert!(gate.needs_consent(0, KEY));
        assert!(!gate.needs_consent(2, KEY));
        let mut calls = 0;
        let refused = gate.register(0, KEY, || {
            calls += 1;
            Ok(())
        });
        assert!(!held(&refused.unwrap_err()), "nothing holds the key");
        assert_eq!(calls, 0);
        assert_eq!(scratch.option(), Some(1));
        gate.on_quit().unwrap();
        assert!(!scratch.folder.exists(), "no file without a click");
    }

    #[test]
    fn an_option_already_off_needs_no_consent_and_stays_off() {
        let scratch = Scratch::new("store-off");
        scratch.set_option(0);
        let gate = scratch.store();
        assert!(!gate.asks());
        gate.register(0, KEY, || Ok(())).unwrap();
        gate.on_quit().unwrap();
        assert_eq!(scratch.option(), Some(0));
        assert!(!scratch.folder.exists());
    }

    #[test]
    fn consent_alone_changes_nothing() {
        let scratch = Scratch::new("consent");
        scratch.set_option(1);
        let gate = scratch.store();
        gate.allow().unwrap();
        assert_eq!(scratch.option(), Some(1));
        assert!(!gate.needs_consent(0, KEY));
    }

    #[test]
    fn the_backup_is_saved_before_windows_changes() {
        let scratch = Scratch::new("order");
        scratch.set_option(1);
        let gate = scratch.store();
        gate.allow().unwrap();
        gate.register(0, KEY, || {
            assert_eq!(scratch.option(), Some(0));
            let taken = State {
                allowed: true,
                before: Some(Before::Value(1)),
            };
            assert_eq!(scratch.state(), taken);
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn a_backup_that_cannot_be_saved_leaves_windows_alone() {
        let scratch = Scratch::new("unsaved");
        scratch.set_option(1);
        let gate = scratch.store();
        gate.allow().unwrap();
        // Readable but not replaceable: the consent is known, its backup cannot be written.
        let file = scratch.file();
        let mut access = std::fs::metadata(&file).unwrap().permissions();
        access.set_readonly(true);
        std::fs::set_permissions(&file, access.clone()).unwrap();
        let refused = gate.register(0, KEY, || Ok(()));
        #[allow(clippy::permissions_set_readonly_false)]
        access.set_readonly(false);
        std::fs::set_permissions(&file, access).unwrap();
        assert!(refused.is_err());
        assert_eq!(scratch.option(), Some(1));
    }

    #[test]
    fn quit_then_start_takes_the_key_again() {
        let scratch = Scratch::new("quit");
        scratch.set_option(1);
        let gate = scratch.store();
        gate.allow().unwrap();
        gate.register(0, KEY, || Ok(())).unwrap();
        gate.on_quit().unwrap();
        assert_eq!(scratch.option(), Some(1));
        // Windows closes the resident for servicing, then its loop ends: twice is once.
        gate.on_quit().unwrap();
        let next = scratch.store();
        assert!(!next.asks());
        next.register(0, KEY, || Ok(())).unwrap();
        assert_eq!(scratch.option(), Some(0));
    }

    #[test]
    fn an_absent_option_is_absent_again_after_quit() {
        let scratch = Scratch::new("store-absent");
        let gate = scratch.store();
        gate.allow().unwrap();
        gate.register(0, KEY, || Ok(())).unwrap();
        assert_eq!(scratch.option(), Some(0));
        gate.on_quit().unwrap();
        assert_eq!(scratch.option(), None);
    }

    #[test]
    fn a_crash_keeps_what_is_needed_to_give_back() {
        let scratch = Scratch::new("crash");
        scratch.set_option(1);
        let gate = scratch.store();
        gate.allow().unwrap();
        gate.register(0, KEY, || Ok(())).unwrap();
        drop(gate);
        scratch.store().give_back(GiveBack::Pause).unwrap();
        assert_eq!(scratch.option(), Some(1));
    }

    #[test]
    fn the_users_choice_after_a_crash_is_kept() {
        let scratch = Scratch::new("choice");
        scratch.set_option(1);
        let gate = scratch.store();
        gate.allow().unwrap();
        gate.register(0, KEY, || Ok(())).unwrap();
        drop(gate);
        scratch.set_option(1);
        let next = scratch.store();
        assert!(next.needs_consent(0, KEY), "asked before any registration");
        assert!(next.register(0, KEY, || Ok(())).is_err());
        assert_eq!(scratch.option(), Some(1));
        assert!(next.needs_consent(0, KEY));
        assert_eq!(scratch.state(), State::default());
    }

    #[test]
    fn a_new_consent_after_the_users_choice_keeps_the_new_value() {
        let scratch = Scratch::new("again");
        let gate = scratch.store();
        gate.allow().unwrap();
        gate.register(0, KEY, || Ok(())).unwrap(); // the value was absent
        scratch.set_option(1);
        gate.allow().unwrap();
        gate.register(0, KEY, || Ok(())).unwrap();
        assert_eq!(scratch.option(), Some(0));
        gate.on_quit().unwrap();
        assert_eq!(scratch.option(), Some(1));
    }

    #[test]
    fn a_damaged_state_never_changes_windows() {
        let scratch = Scratch::new("damaged");
        scratch.set_option(1);
        let gate = scratch.store();
        gate.allow().unwrap();
        // Not UTF-8 either: reading the file fails before decoding it.
        for damage in [&b"garbage"[..], &[0xFF, 0xFE, 0x00]] {
            std::fs::write(scratch.file(), damage).unwrap();
            assert!(gate.needs_consent(0, KEY));
            assert!(gate.register(0, KEY, || Ok(())).is_err());
            let _ = gate.give_back(GiveBack::Pause);
            let _ = gate.give_back(GiveBack::Unused);
            assert_eq!(scratch.option(), Some(1));
            assert_eq!(std::fs::read(scratch.file()).unwrap(), damage);
        }
        gate.allow().unwrap();
        assert!(!gate.needs_consent(0, KEY), "a new click repairs it");
    }

    #[test]
    fn a_failed_first_registration_undoes_consent() {
        let scratch = Scratch::new("failed");
        scratch.set_option(1);
        let gate = scratch.store();
        assert!(gate.needs_consent(0, KEY));
        gate.allow().unwrap();
        assert!(
            gate.register(0, KEY, || Err(Error::from_hresult(E_FAIL)))
                .is_err()
        );
        gate.give_back(GiveBack::Unused).unwrap();
        assert_eq!(scratch.option(), Some(1));
        assert!(gate.needs_consent(0, KEY));
    }

    #[test]
    fn only_the_resident_of_the_package_reaches_the_option() {
        let local = Path::new("local");
        let kind = |persistent, family, resident| match Gate::choose(
            persistent, family, resident, local,
        )
        .0
        {
            Kind::Off => "off",
            Kind::Website { .. } => "website",
            Kind::Store { .. } => "store",
        };
        assert_eq!(kind(true, Some("F"), true), "store");
        // Windows closes the resident and its editors together: two of them giving back at
        // once would read each other's change as the user's choice.
        assert_eq!(kind(true, Some("F"), false), "off");
        assert_eq!(kind(true, None, true), "website");
        assert_eq!(kind(true, None, false), "website");
        assert_eq!(kind(false, Some("F"), true), "off");
        assert_eq!(kind(false, None, true), "off");
    }
}
