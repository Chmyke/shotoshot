//! ROLE: Hand the bare Print Screen key from the Windows Snipping Tool to Shotoshot.
//! CONTRACT: The website version turns the user's own option (HKCU) off, only through a `Gate`,
//! only to register a bare Print Screen the user saved (when saving it, and each time the
//! resident starts). The previous value is kept, so leaving Print Screen or uninstalling
//! (`--restore-print-screen`) restores it. No hook, no admin rights.
//! The Microsoft Store package never writes the option: the user turns it off in Windows
//! Settings, which the shortcut window opens, and the package only reads it (2026-12-09).
use windows::{
    Win32::{Foundation::*, System::Registry::*},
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
    /// The Store package: reads `setting`, never writes it.
    /// PITFALL: a write from the package goes to the package's private copy of the registry
    /// (no key is excluded from virtualization since 2026-12-09): Windows would keep the key,
    /// and every later read here would see that copy instead of the user's real option.
    Store { setting: Place },
}
impl Gate {
    pub fn off() -> Self {
        Self(Kind::Off)
    }
    /// The signed-in user's option. Non-persistent sessions (tests, diagnostics) never reach
    /// it, nor does any process of the Store package but its `resident`.
    pub fn windows(persistent: bool, resident: bool) -> Self {
        Self::choose(persistent, crate::package::family_name(), resident)
    }
    fn choose(persistent: bool, family: Option<&str>, resident: bool) -> Self {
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
            Some(_) if !resident => Kind::Off,
            Some(_) => Kind::Store { setting },
        })
    }

    /// Whether Windows keeps a bare Print Screen until the user turns its option off: the Store
    /// package, with the option on or absent (Windows 11 then gives the key to the Snipping
    /// Tool). An option that cannot be read counts as on.
    pub fn windows_keeps(&self) -> bool {
        let Kind::Store { setting } = &self.0 else {
            return false;
        };
        !matches!(read(setting), Ok(Some(0)))
    }
    pub fn windows_keeps_key(&self, modifiers: u32, key: u32) -> bool {
        is_bare(modifiers, key) && self.windows_keeps()
    }

    /// Whether `modifiers` and `key`, already registered, must be registered again to work:
    /// a bare Print Screen in the Store package, whose option the user may have turned on then
    /// off since, which leaves the old registration dead.
    pub fn renews(&self, modifiers: u32, key: u32) -> bool {
        self.is_store() && is_bare(modifiers, key)
    }
    /// Whether this is the resident of the Store package.
    pub fn is_store(&self) -> bool {
        matches!(self.0, Kind::Store { .. })
    }

    /// Runs `register`, which must report a dead registration as held (see `owned`). A bare
    /// Print Screen first needs the Snipping Tool option off, then retries briefly while Windows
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

    /// Makes sure the Snipping Tool option is off. True when it may have just gone off, so a
    /// dead registration is worth retrying; an error when the user must turn it off first.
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
            // The user turned it off a moment ago, as far as anyone knows: Windows may still
            // hold the key for a few milliseconds.
            Kind::Store { setting } => match read(setting)? {
                Some(0) => Ok(true),
                _ => Err(kept()),
            },
        }
    }

    /// Gives the key back to the Snipping Tool if the website version took it. The Store
    /// package took nothing: the option stays as the user left it.
    pub fn give_back(&self) -> Result<()> {
        let Kind::Website { setting, backup } = &self.0 else {
            return Ok(());
        };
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
}

/// `--restore-print-screen`, run by the website's uninstaller.
pub fn restore() -> Result<()> {
    Gate::windows(true, true).give_back()
}

/// Never a "held" error: nothing holds the key for Shotoshot to wait for, and no retry may follow.
fn kept() -> Error {
    Error::new(
        E_ACCESSDENIED,
        "Windows keeps Print Screen until its option is turned off",
    )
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

    /// CONTRACT: tests use a private HKCU key, never the real Windows preference.
    pub(crate) struct Scratch {
        root: HSTRING,
        setting: Place,
        backup: Place,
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
        /// The Store's gate, over the scratch key.
        pub(crate) fn store(&self) -> Gate {
            Gate(Kind::Store {
                setting: self.setting.clone(),
            })
        }
        pub(crate) fn option(&self) -> Option<u32> {
            read(&self.setting).unwrap()
        }
        /// What the user does in Windows Settings; `None` removes the value.
        pub(crate) fn set_option(&self, value: impl Into<Option<u32>>) {
            match value.into() {
                Some(value) => write(&self.setting, value).unwrap(),
                None => delete(&self.setting).unwrap(),
            }
        }
        fn kept(&self) -> Option<u32> {
            read(&self.backup).unwrap()
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            unsafe {
                let _ = RegDeleteTreeW(HKEY_CURRENT_USER, &self.root);
                // Fails harmlessly while another test still owns a sibling key.
                let _ = RegDeleteKeyW(HKEY_CURRENT_USER, w!("Software\\Shotoshot\\Tests"));
            }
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
        gate.give_back().unwrap();
        assert_eq!(scratch.option(), None);
        assert_eq!(scratch.kept(), None);
        gate.give_back().unwrap();
    }

    #[test]
    fn enabled_setting_is_restored_unless_windows_settings_changed_it() {
        let scratch = Scratch::new("enabled");
        let gate = scratch.website();
        scratch.set_option(1);
        gate.register(0, KEY, || Ok(())).unwrap();
        gate.give_back().unwrap();
        assert_eq!(scratch.option(), Some(1));

        delete(&scratch.setting).unwrap();
        gate.register(0, KEY, || Ok(())).unwrap();
        scratch.set_option(1); // re-enabled from Windows Settings meanwhile
        gate.give_back().unwrap();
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
        gate.give_back().unwrap();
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
    fn the_website_never_waits_for_windows() {
        let scratch = Scratch::new("website");
        scratch.set_option(1);
        let gate = scratch.website();
        assert!(!gate.windows_keeps());
        gate.register(0, KEY, || Ok(())).unwrap();
        assert_eq!(scratch.option(), Some(0));
        assert_eq!(scratch.kept(), Some(1));
    }

    #[test]
    fn the_store_never_writes_the_option() {
        let scratch = Scratch::new("store-never");
        for option in [Some(1), None, Some(0)] {
            scratch.set_option(option);
            let gate = scratch.store();
            let _ = gate.register(0, KEY, || Ok(()));
            let _ = gate.register(0, KEY, || Err(held_error()));
            gate.give_back().unwrap();
            assert_eq!(scratch.option(), option, "{option:?}");
            assert_eq!(scratch.kept(), None, "{option:?}");
        }
    }

    #[test]
    fn the_store_waits_while_windows_keeps_the_key() {
        let scratch = Scratch::new("store-kept");
        for option in [Some(1), None] {
            scratch.set_option(option);
            let gate = scratch.store();
            assert!(gate.windows_keeps(), "{option:?}");
            assert!(gate.windows_keeps_key(0, KEY), "{option:?}");
            assert!(!gate.windows_keeps_key(2, KEY), "other keys never wait");
            let mut calls = 0;
            let refused = gate.register(0, KEY, || {
                calls += 1;
                Ok(())
            });
            assert!(!held(&refused.unwrap_err()), "nothing to retry");
            assert_eq!(calls, 0, "a registration would be dead");
        }
    }

    #[test]
    fn the_store_takes_the_key_once_the_user_turned_the_option_off() {
        let scratch = Scratch::new("store-off");
        scratch.set_option(1);
        let gate = scratch.store();
        assert!(gate.register(0, KEY, || Ok(())).is_err());
        scratch.set_option(0);
        assert!(!gate.windows_keeps());
        // Windows may hold the key a moment longer: the registration is retried.
        let mut calls = 0;
        gate.register(0, KEY, || {
            calls += 1;
            if calls < 3 { Err(held_error()) } else { Ok(()) }
        })
        .unwrap();
        assert_eq!(calls, 3);
        assert_eq!(scratch.option(), Some(0));
    }

    #[test]
    fn only_the_resident_of_the_package_reaches_the_option() {
        let kind = |persistent, family, resident| match Gate::choose(persistent, family, resident).0
        {
            Kind::Off => "off",
            Kind::Website { .. } => "website",
            Kind::Store { .. } => "store",
        };
        assert_eq!(kind(true, Some("F"), true), "store");
        assert_eq!(kind(true, Some("F"), false), "off");
        assert_eq!(kind(true, None, true), "website");
        assert_eq!(kind(true, None, false), "website");
        assert_eq!(kind(false, Some("F"), true), "off");
        assert_eq!(kind(false, None, true), "off");
    }
}
