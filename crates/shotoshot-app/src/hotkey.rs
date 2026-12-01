use windows::{
    Win32::{
        Foundation::{ERROR_SUCCESS, HWND, SetLastError},
        UI::Input::KeyboardAndMouse::*,
    },
    core::*,
};

/// Short-lived second registration that tells whether a bare Print Screen is really owned.
const CONFIRM_ID: i32 = 80;

/// How hot keys reach Windows; the tests about Print Screen bring their own (`fake`).
#[derive(Clone, Copy)]
pub struct System {
    register: fn(Option<HWND>, i32, HOT_KEY_MODIFIERS, u32) -> Result<()>,
    unregister: fn(Option<HWND>, i32) -> Result<()>,
}
const WINDOWS: System = System {
    register: |window, id, modifiers, key| unsafe { RegisterHotKey(window, id, modifiers, key) },
    unregister: |window, id| unsafe { UnregisterHotKey(window, id) },
};

pub struct Hotkey {
    system: System,
    window: HWND,
    id: Option<i32>,
    first_id: i32,
}
impl Hotkey {
    pub fn new(window: HWND) -> Self {
        Self::with_id(window, 1)
    }
    pub fn with_id(window: HWND, first_id: i32) -> Self {
        Self::with_system(window, first_id, WINDOWS)
    }
    pub fn with_system(window: HWND, first_id: i32, system: System) -> Self {
        Self {
            system,
            window,
            id: None,
            first_id,
        }
    }
    pub fn matches(&self, id: usize) -> bool {
        self.id.is_some_and(|current| current as usize == id)
    }
    pub fn active(&self) -> bool {
        self.id.is_some()
    }
    /// Lets the key go, so that the same one can be registered anew.
    pub fn release(&mut self) {
        if let Some(id) = self.id.take() {
            let _ = (self.system.unregister)(Some(self.window), id);
        }
    }
    /// `gate` is how a bare Print Screen is taken from the Snipping Tool (see `print_screen`).
    pub fn replace(
        &mut self,
        gate: &crate::print_screen::Gate,
        modifiers: u32,
        key: u32,
        persist: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        unsafe {
            let next = if self.id == Some(self.first_id) {
                self.first_id + 1
            } else {
                self.first_id
            };
            let window = Some(self.window);
            let flags = HOT_KEY_MODIFIERS(modifiers) | MOD_NOREPEAT;
            let confirm = crate::print_screen::is_bare(modifiers, key);
            gate.register(modifiers, key, || {
                // A refusal without an error code must read as 0, not as a stale code.
                SetLastError(ERROR_SUCCESS);
                (self.system.register)(window, next, flags, key)?;
                if confirm {
                    SetLastError(ERROR_SUCCESS);
                    let second = (self.system.register)(window, CONFIRM_ID, flags, key);
                    if second.is_ok() {
                        let _ = (self.system.unregister)(window, CONFIRM_ID);
                    }
                    if !crate::print_screen::owned(&second) {
                        let _ = (self.system.unregister)(window, next);
                        return Err(crate::print_screen::dead());
                    }
                }
                Ok(())
            })?;
            if let Err(error) = persist() {
                let _ = (self.system.unregister)(Some(self.window), next);
                return Err(error);
            }
            if let Some(old) = self.id {
                let _ = (self.system.unregister)(Some(self.window), old);
            }
            self.id = Some(next);
            Ok(())
        }
    }
}
impl Drop for Hotkey {
    fn drop(&mut self) {
        self.release();
    }
}

/// Registrations that never reach Windows, for tests about the real Print Screen key.
#[cfg(test)]
pub(crate) mod fake {
    use super::*;

    thread_local! {
        /// The id, modifiers and key of every registration of this test.
        static TAKEN: std::cell::RefCell<Vec<(i32, u32, u32)>> = const {
            std::cell::RefCell::new(Vec::new())
        };
    }
    fn unregister(_: Option<HWND>, id: i32) -> Result<()> {
        TAKEN.with_borrow_mut(|taken| taken.retain(|(other, ..)| *other != id));
        Ok(())
    }
    /// Every key is free until registered, then refused to any other registration, as Windows
    /// does: that refusal is also what proves that the first one owns the key.
    pub(crate) const ACCEPTS: System = System {
        register: |_, id, modifiers, key| {
            TAKEN.with_borrow_mut(|taken| {
                if taken.iter().any(|(_, m, k)| (*m, *k) == (modifiers.0, key)) {
                    return Err(crate::print_screen::dead());
                }
                taken.push((id, modifiers.0, key));
                Ok(())
            })
        },
        unregister,
    };
    /// Every registration fails, for a reason that is not "held" (so without a retry).
    pub(crate) const REFUSES: System = System {
        register: |_, _, _, _| Err(Error::from_hresult(windows::Win32::Foundation::E_FAIL)),
        unregister,
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::print_screen::Gate;
    #[test]
    fn capture_and_instant_shortcuts_keep_separate_registrations() {
        let mut capture = Hotkey::new(HWND::default());
        let mut instant = Hotkey::with_id(HWND::default(), 3);
        capture.replace(&Gate::off(), 7, 0x84, || Ok(())).unwrap();
        instant.replace(&Gate::off(), 7, 0x83, || Ok(())).unwrap();
        assert!(capture.matches(1));
        assert!(instant.matches(3));
        instant.replace(&Gate::off(), 7, 0x82, || Ok(())).unwrap();
        assert!(capture.matches(1));
        assert!(!capture.matches(4));
        assert!(instant.matches(4));
        assert!(!instant.matches(3));
    }
    #[test]
    fn failed_preference_write_keeps_previous_shortcut() {
        unsafe {
            // CONTRACT: Use thread hotkeys, never alter another application's registration.
            let mut hotkey = Hotkey::new(HWND::default());
            let mods = MOD_CONTROL.0 | MOD_ALT.0 | MOD_SHIFT.0;
            hotkey.replace(&Gate::off(), mods, 0x87, || Ok(())).unwrap();
            let old = hotkey.id;
            let result = hotkey.replace(&Gate::off(), mods, 0x86, || {
                Err(Error::new(
                    windows::Win32::Foundation::E_FAIL,
                    "injected persistence failure",
                ))
            });
            assert!(result.is_err());
            assert_eq!(hotkey.id, old);
            // RegisterHotKey can replace a registration on the same thread/id, so use another ID.
            assert!(
                std::thread::spawn(|| {
                    let r = RegisterHotKey(None, 45, MOD_CONTROL | MOD_ALT | MOD_SHIFT, 0x87);
                    if r.is_ok() {
                        let _ = UnregisterHotKey(None, 45);
                    }
                    r.is_err()
                })
                .join()
                .unwrap()
            );
        }
    }
}
