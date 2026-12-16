//! On-demand capture and PNG encoding off the resident thread; no focus change or idle polling.
use super::*;
use shotoshot_text::{Key, Text};
use std::{
    path::{Path, PathBuf},
    sync::mpsc,
};

pub(super) const FINISHED: u32 = WM_APP + 6;
pub(super) const RETRY_TIMER: usize = 0x5353;
struct Pending {
    /// The file written, or why none was.
    receiver: mpsc::Receiver<std::result::Result<PathBuf, String>>,
    bounds: RECT,
}
pub(super) struct InstantCapture {
    pub hotkey: crate::hotkey::Hotkey,
    pending: Option<Pending>,
    pulse: Option<pulse::Pulse>,
}
impl InstantCapture {
    pub fn new(hwnd: HWND) -> Self {
        Self {
            hotkey: crate::hotkey::Hotkey::with_id(hwnd, 3),
            pending: None,
            pulse: None,
        }
    }
    pub fn clear_feedback(&mut self) {
        self.pulse = None;
    }
    fn start(&mut self, hwnd: HWND) -> Result<()> {
        if self.pending.is_some() {
            return Ok(());
        }
        let monitor = unsafe { MonitorFromWindow(GetForegroundWindow(), MONITOR_DEFAULTTOPRIMARY) };
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        unsafe {
            GetMonitorInfoW(monitor, &mut info).ok()?;
        }
        let (sender, receiver) = mpsc::channel();
        let owner = hwnd.0 as usize;
        let monitor = monitor.0 as usize;
        std::thread::Builder::new()
            .name("instant-screenshot".into())
            .spawn(move || {
                let outcome = std::panic::catch_unwind(|| -> Result<PathBuf> {
                    let _com = ComApartment::new()?;
                    let image = crate::game_capture::capture_monitor(HMONITOR(monitor as *mut _))?;
                    let desktop = crate::settings::known_folder(&FOLDERID_Desktop)?;
                    save_to(&image, &desktop)
                })
                .map_err(|_| "Screenshot worker stopped unexpectedly".to_string())
                .and_then(|r| r.map_err(|e| e.to_string()));
                let _ = sender.send(outcome);
                unsafe {
                    let _ =
                        PostMessageW(Some(HWND(owner as *mut _)), FINISHED, WPARAM(0), LPARAM(0));
                }
            })
            .map_err(|e| Error::new(E_FAIL, e.to_string()))?;
        self.pending = Some(Pending {
            receiver,
            bounds: info.rcMonitor,
        });
        Ok(())
    }
}

fn save_to(image: &Image, folder: &Path) -> Result<PathBuf> {
    // No dialog, so no format choice: the instant capture stays lossless.
    let format = crate::settings::SaveFormat::Png;
    let path = shotoshot_ui::capture_name::next_path(folder, format)
        .map_err(|e| Error::new(E_FAIL, e.to_string()))?;
    crate::save_numbered(image, &path, format)?;
    Ok(path)
}

impl App {
    pub(super) fn start_instant_capture(&mut self, hwnd: HWND) {
        if self.session.is_some() || self.worker_busy() {
            return;
        }
        match self.dismiss_setup(hwnd) {
            Ok(true) => {}
            Ok(false) => return,
            Err(error) => {
                report(hwnd, &error);
                return;
            }
        }
        self.toast = None;
        self.instant.clear_feedback();
        if let Err(error) = self.instant.start(hwnd) {
            let detail = crate::failure::reason(&error);
            let text = Text::with(Key::NoticeScreenshotError, &[("detail", &detail)]);
            self.toast = notice::Toast::new(&text, true).ok();
        }
    }
    pub(super) fn finish_instant_capture(&mut self) {
        let Some(pending) = self.instant.pending.as_ref() else {
            return;
        };
        let result = match pending.receiver.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => Err("Screenshot interrupted".into()),
        };
        let pending = self.instant.pending.take().unwrap();
        let success = result.is_ok();
        // The pulse and the sound confirm the capture; the notice says where it went, which
        // nobody found on their own (blind test of 2026-11-05: "did it work at all?").
        let text = match &result {
            Ok(path) => Text::with(
                Key::NoticeInstantSaved,
                &[(
                    "name",
                    &path.file_name().unwrap_or_default().to_string_lossy(),
                )],
            ),
            Err(_) => Text::new(Key::NoticeScreenshotFailed),
        };
        self.toast =
            notice::Toast::new_at(&text, self.persist_preferences, Some(pending.bounds)).ok();
        self.instant.pulse = if success {
            pulse::Pulse::new(pending.bounds, self.persist_preferences).ok()
        } else {
            None
        };
        if success && self.persist_preferences {
            play_sound();
        }
        if let Err(error) = result {
            eprintln!("Instant screenshot: {error}");
        }
    }
    pub(super) fn save_instant_shortcut(&mut self, hwnd: HWND, mods: u32, key: u32) -> Result<()> {
        let shortcut = crate::settings::Shortcut {
            modifiers: mods,
            key,
        };
        if (self.settings.modifiers == mods && self.settings.key == key)
            || self
                .settings
                .presentation
                .shape_shortcuts
                .contains(&shortcut)
            || (mods == 3 && key == 27)
        {
            self.setup_ui.error = self.setup_ui.text(Key::SetupUsedByShotoshot);
            return Ok(());
        }
        if self.settings.board_shortcut == shortcut {
            self.setup_ui.error = self.setup_ui.text(Key::SetupUsedByBoard);
            return Ok(());
        }
        if self.kept_by_windows(hwnd, mods, key)? == setup::Kept::Explained {
            return Ok(());
        }
        let active = self.instant.hotkey.active() && self.settings.instant_shortcut == shortcut;
        // As for the capture shortcut (`setup_activate`): a dead registration is renewed.
        let renew = active && self.print_screen.renews(mods, key);
        if !active || renew {
            let mut next = self.settings.clone();
            next.instant_shortcut = shortcut;
            if renew {
                self.instant.hotkey.release();
            }
            let persist = self.persist_preferences;
            if let Err(error) = self
                .instant
                .hotkey
                .replace(&self.print_screen, mods, key, || {
                    if persist {
                        next.save().map_err(crate::settings::unsaved)
                    } else {
                        Ok(())
                    }
                })
            {
                let language = self.setup_ui.language;
                self.setup_ui.error = super::setup::print_screen_error(mods, key, &error, language)
                    .unwrap_or_else(|| {
                        let code = error.code().0.to_string();
                        Text::with_in(language, Key::SetupUnavailable, &[("code", &code)])
                            .to_string()
                    });
                return Ok(());
            }
            self.settings = next;
            self.restore_print_screen_if_unused();
        }
        self.close_setup(hwnd)?;
        self.notify(Notice::Preferences);
        Ok(())
    }
}

/// What a successful instant screenshot plays.
#[derive(Debug, PartialEq)]
enum Sound {
    Custom,
    /// An empty personal file: the documented way to turn the sound off.
    Silent,
    Builtin,
}
fn sound_for(custom: &Path) -> Sound {
    match std::fs::metadata(custom) {
        Ok(file) if file.is_file() && file.len() == 0 => Sound::Silent,
        Ok(file) if file.is_file() => Sound::Custom,
        _ => Sound::Builtin,
    }
}
fn play_sound() {
    use windows::Win32::Media::Audio::*;
    // Optional user-owned override stays outside the application and its installer.
    if let Ok(folder) = crate::settings::data_folder() {
        let path = folder.join("screenshot-custom.wav");
        let sound = sound_for(&path);
        if sound == Sound::Silent {
            return;
        }
        if sound == Sound::Custom
            && unsafe {
                PlaySoundW(
                    PCWSTR(crate::wide(&path).as_ptr()),
                    None,
                    SND_FILENAME | SND_ASYNC | SND_NODEFAULT,
                )
                .as_bool()
            }
        {
            return;
        }
    }
    // Original short shutter sound; static bytes outlive asynchronous playback.
    static SOUND: &[u8] = include_bytes!("../../assets/screenshot.wav");
    unsafe {
        let _ = PlaySoundW(
            PCWSTR(SOUND.as_ptr().cast()),
            None,
            SND_MEMORY | SND_ASYNC | SND_NODEFAULT,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn test_app(hwnd: HWND) -> App {
        App {
            settings: Settings::default(),
            session: None,
            setup: false,
            setup_ui: setup::Setup::default(),
            hotkey: crate::hotkey::Hotkey::new(hwnd),
            instant: InstantCapture::new(hwnd),
            board_hotkey: crate::hotkey::Hotkey::with_id(hwnd, 5),
            tray: NOTIFYICONDATAW::default(),
            quit_after_capture: false,
            persist_preferences: false,
            print_screen: crate::print_screen::Gate::off(),
            pending_brush: None,
            worker: None,
            prepared: None,
            recall: Default::default(),
            notification_owner: None,
            toast: None,
            google_search: None,
            first_frame: None,
            presentation: None,
            board_rebake_forced: false,
            menu: None,
            menu_closed_on_icon: None,
            settings_ui: Default::default(),
        }
    }
    #[test]
    fn confirmation_waits_for_success_and_configuration_rejects_other_shortcuts() {
        let owner = crate::resources::OwnedWindow(unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW,
                w!("STATIC"),
                w!("Instant test"),
                WS_POPUP,
                -32000,
                -32000,
                1,
                1,
                None,
                None,
                None,
                None,
            )
            .unwrap()
        });
        let mut app = test_app(owner.0);
        let (sender, receiver) = mpsc::channel();
        app.instant.pending = Some(Pending {
            receiver,
            bounds: RECT {
                right: 1920,
                bottom: 1080,
                ..Default::default()
            },
        });
        app.finish_instant_capture();
        assert!(app.toast.is_none());
        assert!(app.instant.pending.is_some());
        sender
            .send(Ok(PathBuf::from("C:/Desktop/003.png")))
            .unwrap();
        app.finish_instant_capture();
        assert!(app.instant.pending.is_none());
        // The notice names the file written (blind test of 2026-11-05).
        let notice = app.toast.as_ref().expect("a notice").text();
        assert!(notice.ends_with("003.png"), "{notice}");
        assert!(app.instant.pulse.is_some());
        assert!(crate::app::nothing_activated_on_this_thread());
        let original = app.settings.instant_shortcut;
        app.settings.key = 19;
        app.save_instant_shortcut(owner.0, 0, 19).unwrap();
        assert!(!app.setup_ui.error.is_empty());
        assert_eq!(app.settings.instant_shortcut, original);
        app.setup_ui.error.clear();
        app.save_instant_shortcut(owner.0, 1, 0x52).unwrap();
        assert!(!app.setup_ui.error.is_empty());
        assert_eq!(app.settings.instant_shortcut, original);
    }
    #[test]
    fn an_empty_personal_sound_silences_and_a_missing_one_keeps_the_builtin() {
        let root = std::env::temp_dir().join(format!("shotoshot-sound-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let custom = root.join("screenshot-custom.wav");
        assert_eq!(sound_for(&custom), Sound::Builtin);
        std::fs::write(&custom, b"").unwrap();
        assert_eq!(sound_for(&custom), Sound::Silent);
        std::fs::write(&custom, b"RIFF").unwrap();
        assert_eq!(sound_for(&custom), Sound::Custom);
        std::fs::remove_file(&custom).unwrap();
        std::fs::create_dir(&custom).unwrap();
        assert_eq!(
            sound_for(&custom),
            Sound::Builtin,
            "a folder is not a sound"
        );
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn instant_export_is_numbered_and_does_not_modify_previous_files() {
        let _com = ComApartment::new().unwrap();
        let root = std::env::temp_dir().join(format!("shotoshot-instant-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("Capture 001.png"), b"old").unwrap();
        let image = Image::solid(3, 2, [30, 90, 180, 255]);
        assert_eq!(save_to(&image, &root).unwrap(), root.join("002.png"));
        assert_eq!(
            crate::load_png(&root.join("002.png")).unwrap().pixels,
            image.pixels
        );
        assert_eq!(std::fs::read(root.join("Capture 001.png")).unwrap(), b"old");
        assert!(save_to(&image, &root.join("missing")).is_err());
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn completion_during_modal_borrow_is_deferred_and_failure_unlocks_next_capture() {
        unsafe {
            let owner = crate::resources::OwnedWindow(
                CreateWindowExW(
                    WS_EX_TOOLWINDOW,
                    w!("STATIC"),
                    w!("Deferred completion test"),
                    WS_POPUP,
                    -32000,
                    -32000,
                    1,
                    1,
                    None,
                    None,
                    None,
                    None,
                )
                .unwrap(),
            );
            let state = RefCell::new(test_app(owner.0));
            let (sender, receiver) = mpsc::channel();
            state.borrow_mut().instant.pending = Some(Pending {
                receiver,
                bounds: RECT {
                    right: 1920,
                    bottom: 1080,
                    ..Default::default()
                },
            });
            sender.send(Err("Disk full".into())).unwrap();
            SetWindowLongPtrW(
                owner.0,
                GWLP_USERDATA,
                &state as *const RefCell<App> as isize,
            );
            let borrowed = state.borrow_mut();
            window_proc(owner.0, FINISHED, WPARAM(0), LPARAM(0));
            assert!(borrowed.instant.pending.is_some());
            drop(borrowed);
            assert!(
                KillTimer(Some(owner.0), 0x5353).is_ok(),
                "completion must schedule a deferred delivery"
            );
            window_proc(owner.0, WM_TIMER, WPARAM(0x5353), LPARAM(0));
            SetWindowLongPtrW(owner.0, GWLP_USERDATA, 0);
            let mut app = state.borrow_mut();
            assert!(app.instant.pending.is_none());
            assert!(app.instant.pulse.is_none());
            assert_eq!(
                app.toast.as_ref().unwrap().text(),
                "Screenshot failed: file not saved"
            );
            let (sender, receiver) = mpsc::channel();
            app.instant.pending = Some(Pending {
                receiver,
                bounds: RECT {
                    right: 1920,
                    bottom: 1080,
                    ..Default::default()
                },
            });
            drop(sender);
            app.finish_instant_capture();
            assert!(app.instant.pending.is_none());
            assert!(app.instant.pulse.is_none());
            assert_eq!(
                app.toast.as_ref().unwrap().text(),
                "Screenshot failed: file not saved"
            );
        }
    }
}
