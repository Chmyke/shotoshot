//! ROLE: The Linux host of the Settings window (`shotoshot_ui::settings_panel`): `shotoshot
//! --settings`, its own process (winit allows one event loop per process), drawn by
//! `shotoshot-raster`. It shows only the rows Linux honours (`Platform::Linux`) and writes the
//! settings file the editor reads at each capture, under the same lock.
//! OWNER: The resident's menu starts it; a desktop launcher may too.
//! INVARIANTS: One window per configuration (`settings-window.lock`): a second launch leaves.
//! "Start at login" is the XDG autostart entry install.sh writes (`shotoshot_core::autostart`).
//! The capture key stays bound in the desktop: its row opens the `--setup` window.
use crate::{desktop_shortcut, notice, settings, shortcut_setup, update};
use shotoshot_core::{Point, autostart, settings::Settings, update::Outcome};
use shotoshot_raster::{Raster, present::Presenter};
use shotoshot_text::{Key, Language, LanguageChoice, Text, tr_in};
use shotoshot_ui::{
    settings_panel::{
        Action, Card, Command, KeyInput, Keys, Panel, Platform, ShortcutRow, UpdateState, Values,
        running_version,
    },
    shortcut_window,
};
use std::{
    error::Error,
    path::{Path, PathBuf},
    process::Command as Process,
    rc::Rc,
    time::{Duration, Instant},
};
use tiny_skia::Pixmap;
use winit::{
    application::ApplicationHandler,
    dpi::LogicalSize,
    event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy},
    keyboard::{Key as WinitKey, ModifiersState, NamedKey},
    monitor::MonitorHandle,
    window::{Window, WindowId},
};

/// `shotoshot --settings` shows the window.
pub const ARG: &str = "--settings";
/// `shotoshot --linux-settings-probe <folder>`: the diagnostic's own run, in a throwaway
/// configuration (`diagnostic_step`).
pub const PROBE: &str = "--linux-settings-probe";
/// How long the probe leaves the window on screen once changed.
const PROBE_TIME: Duration = Duration::from_millis(1500);

/// Where the window reads and writes: the configuration home (`$XDG_CONFIG_HOME`), which holds
/// the settings folder and the autostart folder, and the program the autostart entry starts.
pub(crate) struct Store {
    config: PathBuf,
    program: PathBuf,
}
impl Store {
    fn current() -> Result<Self, Box<dyn Error>> {
        Ok(Self {
            config: settings::config_home(),
            program: std::env::current_exe()?,
        })
    }
    fn folder(&self) -> PathBuf {
        self.config.join("shotoshot")
    }
    fn autostart(&self) -> PathBuf {
        self.config.join("autostart").join(autostart::FILE)
    }
    fn starts_at_login(&self) -> bool {
        self.autostart().is_file()
    }
    /// Writes or removes the autostart entry, as install.sh and uninstall.sh do.
    fn set_start_at_login(&self, on: bool) -> std::io::Result<()> {
        let path = self.autostart();
        if on {
            if let Some(folder) = path.parent() {
                std::fs::create_dir_all(folder)?;
            }
            std::fs::write(&path, autostart::entry(&self.program.to_string_lossy()))
        } else {
            match std::fs::remove_file(&path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            }
        }
    }
    fn load(&self) -> Result<Settings, String> {
        settings::load_in(&self.folder())
    }
    fn update(&self, change: impl FnOnce(&mut Settings)) -> Result<(), String> {
        settings::update_in(&self.folder(), change)
    }
    /// What the rows show: the stored settings, the autostart entry and `capture`, the key
    /// bound in the desktop.
    fn values(&self, stored: &Settings, capture: Option<(u32, u32)>, language: Language) -> Values {
        let mut shortcuts: [Keys; 9] = Default::default();
        if let Some((mods, key)) = capture {
            shortcuts[0].caps =
                shortcut_window::key_parts_in(mods, key, language, &shortcut_setup::layout_name);
        }
        Values {
            startup: self.starts_at_login(),
            mini_toolbar: stored.mini_toolbar,
            interface_scale: stored.interface_scale,
            shortcuts,
            ..Values::default()
        }
    }
    /// Stores what `action` changed in `panel`; returns what the window does next.
    fn apply(&self, action: Action, panel: &Panel) -> Result<Next, String> {
        Ok(match action {
            Action::None => Next::Nothing,
            Action::Repaint => Next::Repaint,
            Action::Close => Next::Close,
            // A dragged slider saves on release.
            Action::Changed { save: false, .. } => Next::Repaint,
            Action::Changed { save: true, .. } => {
                self.update(|s| {
                    s.presentation.pointer = panel.settings.clone();
                    s.presentation.halo_color = panel.halo_color;
                })?;
                Next::Repaint
            }
            Action::Command(command) => match command {
                Command::Startup => {
                    self.set_start_at_login(!panel.values.startup)
                        .map_err(|e| e.to_string())?;
                    Next::Refresh
                }
                Command::MiniToolbar => {
                    let on = !panel.values.mini_toolbar;
                    self.update(|s| s.mini_toolbar = on)?;
                    Next::Refresh
                }
                Command::InterfaceScale(scale) => {
                    self.update(|s| s.interface_scale = scale)?;
                    Next::Resize
                }
                Command::Language(language) => {
                    self.update(|s| s.language = LanguageChoice::Fixed(language))?;
                    Next::Language(language)
                }
                Command::EditShortcut(ShortcutRow::Capture) => Next::Setup,
                Command::CheckForUpdates => Next::CheckUpdates,
                Command::OpenDownloadPage => Next::OpenDownloadPage,
                // Rows Linux does not show.
                _ => Next::Nothing,
            },
        })
    }
}

/// What the window does after a change, beyond the files.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Next {
    Nothing,
    Repaint,
    /// The values changed: read them again.
    Refresh,
    /// Take the interface size just chosen.
    Resize,
    /// Speak this language from now on.
    Language(Language),
    /// Open the window that binds the capture key in the desktop.
    Setup,
    CheckUpdates,
    OpenDownloadPage,
    Close,
}

/// What reaches the window from its threads.
enum Event {
    Checked(update::Checked),
    SetupClosed,
}

/// The panel for `language`, Linux rows only, sized for its texts.
fn panel(store: &Store, stored: &Settings, raster: &mut Raster, language: Language) -> Panel {
    let mut panel = Panel::new(
        stored.presentation.pointer.clone(),
        stored.presentation.halo_color,
        false,
        store.values(stored, desktop_shortcut::recorded(), language),
        language,
    );
    panel.platform = Platform::Linux {
        magnifier: crate::magnifier::available(),
    };
    // No switch here: the Magnifier card always says, and sets, its zoom and size.
    panel.loupe_on = true;
    panel.open = Some(Card::Loupe);
    fit(&mut panel, raster);
    panel
}
fn fit(panel: &mut Panel, raster: &mut Raster) {
    // cosmic-text has one interface face: every style measures as it paints.
    let fitted: Result<(), std::convert::Infallible> =
        panel.fit(|text, size, _| Ok(raster.measure_text(text, size).x));
    let Ok(()) = fitted;
}
fn title(language: Language) -> String {
    format!("{} - Shotoshot", tr_in(language, Key::SettingsTitle))
}

struct App {
    store: Store,
    panel: Panel,
    raster: Raster,
    window: Option<Rc<Window>>,
    surface: Option<softbuffer::Surface<Rc<Window>, Rc<Window>>>,
    presenter: Presenter,
    proxy: EventLoopProxy<Event>,
    /// The pointer, in logical pixels, and whether its left button is held.
    cursor: Point,
    pressed: bool,
    shift: bool,
    clock: Instant,
    probe: Option<Probe>,
    error: Option<Box<dyn Error>>,
}

/// The diagnostic's run: where the frame goes, how far it is, when the window closes.
struct Probe {
    out: PathBuf,
    changed: bool,
    deadline: Option<Instant>,
}

/// Shows the window until it is closed; `probe`: the folder that receives its frame, the
/// window then changing two rows itself and closing after a moment.
pub fn run(probe: Option<PathBuf>) -> Result<(), Box<dyn Error>> {
    let store = Store::current()?;
    std::fs::create_dir_all(store.folder())?;
    let lock = std::fs::File::create(store.folder().join("settings-window.lock"))?;
    if lock.try_lock().is_err() {
        // Already open: one window is enough.
        return Ok(());
    }
    let event_loop = EventLoop::<Event>::with_user_event().build()?;
    let mut raster = Raster::new();
    let stored = store.load()?;
    let language = shotoshot_text::language();
    let panel = panel(&store, &stored, &mut raster, language);
    let mut app = App {
        store,
        panel,
        raster,
        window: None,
        surface: None,
        presenter: Presenter::new(),
        proxy: event_loop.create_proxy(),
        cursor: Point::default(),
        pressed: false,
        shift: false,
        clock: Instant::now(),
        probe: probe.map(|out| Probe {
            out,
            changed: false,
            deadline: None,
        }),
        error: None,
    };
    event_loop.run_app(&mut app)?;
    drop(lock);
    app.error.map_or(Ok(()), Err)
}

impl App {
    /// Device pixels per logical pixel.
    fn scale(&self) -> f64 {
        self.window.as_ref().map_or(1., |w| {
            w.inner_size().width as f64 / self.panel.layout.size.x.max(1.)
        })
    }
    fn redraw(&self) {
        if let Some(window) = &self.window {
            window.request_redraw();
        }
    }
    fn paint(&mut self) -> Result<(), Box<dyn Error>> {
        let (Some(window), Some(surface)) = (&self.window, &mut self.surface) else {
            return Ok(());
        };
        let size = window.inner_size();
        let mut pixmap =
            Pixmap::new(size.width.max(1), size.height.max(1)).ok_or("window too large")?;
        let scale = size.width as f64 / self.panel.layout.size.x.max(1.);
        let now = self.clock.elapsed().as_millis() as u64;
        self.panel
            .paint(&mut self.raster.canvas(&mut pixmap), scale, now)
            .map_err(|e| e.0)?;
        crate::editor::present(&mut self.presenter, &pixmap, window, surface)?;
        if let Some(probe) = &self.probe
            && probe.changed
        {
            pixmap.save_png(probe.out.join("settings.png"))?;
        }
        Ok(())
    }
    /// Runs what the panel asked; a refused save is said, and the rows show the file again.
    fn handle(&mut self, event_loop: &ActiveEventLoop, action: Action) {
        let next = match self.store.apply(action, &self.panel) {
            Ok(next) => next,
            Err(error) => {
                let message = Text::with(Key::ErrorSettingsUnsaved, &[("detail", &error)]);
                notice::report(&format!("Shotoshot: {message}"));
                Next::Refresh
            }
        };
        match next {
            Next::Nothing => return,
            Next::Repaint => {}
            Next::Refresh => self.refresh(),
            Next::Resize => {
                self.refresh();
                self.resize();
            }
            Next::Language(language) => self.speak(language),
            Next::Setup => self.setup(),
            Next::CheckUpdates => self.check_updates(),
            Next::OpenDownloadPage => open_download_page(),
            Next::Close => return event_loop.exit(),
        }
        self.redraw();
    }
    /// The values read again from the files.
    fn refresh(&mut self) {
        let stored = self.store.load().unwrap_or_default();
        let language = self.panel.language;
        self.panel.values = self
            .store
            .values(&stored, desktop_shortcut::recorded(), language);
        self.panel.arrange();
    }
    /// Speaks `language`: texts, window size and title.
    fn speak(&mut self, language: Language) {
        shotoshot_text::set_language(language);
        self.panel.language = language;
        self.refresh();
        fit(&mut self.panel, &mut self.raster);
        self.resize();
        if let Some(window) = &self.window {
            window.set_title(&title(language));
        }
    }
    /// The window's size: the panel's, at the interface size chosen.
    fn size(&self, monitor: Option<MonitorHandle>) -> LogicalSize<f64> {
        let factor = f64::from(self.panel.values.interface_scale) / 100.;
        let size = self.panel.layout.size;
        settings::window_size((size.x, size.y), factor, monitor)
    }
    fn resize(&self) {
        if let Some(window) = &self.window {
            let size = self.size(window.current_monitor());
            let _ = window.request_inner_size(size);
            settings::keep_on_screen(window, size);
        }
    }
    /// The capture key is the desktop's: its own window binds it, then the row shows it.
    fn setup(&mut self) {
        if desktop_shortcut::desktop().is_none() {
            if let Ok(command) = desktop_shortcut::command() {
                let message = Text::with(Key::NoticeLinuxBindByHand, &[("command", &command)]);
                notice::report(&message.to_string());
            }
            return;
        }
        let started = std::env::current_exe()
            .and_then(|exe| Process::new(exe).arg(shortcut_setup::ARG).spawn());
        match started {
            Ok(mut child) => {
                let proxy = self.proxy.clone();
                std::thread::spawn(move || {
                    let _ = child.wait();
                    let _ = proxy.send_event(Event::SetupClosed);
                });
            }
            Err(error) => {
                let message = Text::with(Key::ErrorUnexpected, &[("detail", &error.to_string())]);
                notice::report(&format!("Shotoshot: {message}"));
            }
        }
    }
    /// The one request to the site, on its button's click only.
    fn check_updates(&mut self) {
        if self.panel.update == UpdateState::Checking {
            return;
        }
        self.panel.update = UpdateState::Checking;
        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            let _ = proxy.send_event(Event::Checked(update::check(running_version())));
        });
    }
    /// The probe changes two rows as a click does, so that the diagnostic finds them stored.
    fn probe_changes(&mut self, event_loop: &ActiveEventLoop) {
        for item in [
            shotoshot_ui::settings_panel::Item::MiniToolbar,
            shotoshot_ui::settings_panel::Item::Startup,
        ] {
            let Some(control) = self.panel.control(item) else {
                self.error = Some(format!("settings: no {item:?} row").into());
                return event_loop.exit();
            };
            let action = self.panel.press(control.center());
            self.handle(event_loop, action);
        }
    }
}

fn open_download_page() {
    if let Err(error) = update::open_download_page() {
        let message = Text::with(Key::ErrorUnexpected, &[("detail", &error.to_string())]);
        notice::report(&format!("Shotoshot: {message}"));
    }
}

/// The panel's answer to a key, if it has one.
fn key_input(key: &WinitKey, shift: bool) -> Option<KeyInput> {
    Some(match key {
        WinitKey::Named(NamedKey::Tab) if shift => KeyInput::Previous,
        WinitKey::Named(NamedKey::Tab) => KeyInput::Next,
        WinitKey::Named(NamedKey::ArrowUp) => KeyInput::Up,
        WinitKey::Named(NamedKey::ArrowDown) => KeyInput::Down,
        WinitKey::Named(NamedKey::ArrowLeft) => KeyInput::Left,
        WinitKey::Named(NamedKey::ArrowRight) => KeyInput::Right,
        WinitKey::Named(NamedKey::Enter | NamedKey::Space) => KeyInput::Activate,
        WinitKey::Named(NamedKey::Delete | NamedKey::Backspace) => KeyInput::Delete,
        WinitKey::Named(NamedKey::Escape) => KeyInput::Escape,
        _ => return None,
    })
}

impl ApplicationHandler<Event> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let attributes = crate::editor::named(
            Window::default_attributes()
                .with_title(title(self.panel.language))
                .with_resizable(false)
                .with_inner_size(self.size(event_loop.available_monitors().next())),
        );
        let created = event_loop.create_window(attributes).map(Rc::new);
        let result = created.map_err(Box::<dyn Error>::from).and_then(|window| {
            let context = softbuffer::Context::new(window.clone())?;
            self.surface = Some(softbuffer::Surface::new(&context, window.clone())?);
            window.request_redraw();
            self.window = Some(window);
            Ok(())
        });
        if let Err(error) = result {
            self.error = Some(error);
            event_loop.exit();
        }
    }
    fn user_event(&mut self, _: &ActiveEventLoop, event: Event) {
        match event {
            Event::Checked(checked) => {
                self.panel.update = match checked {
                    update::Checked::Found(Outcome::UpToDate) => UpdateState::UpToDate,
                    update::Checked::Found(Outcome::Available(version)) => {
                        UpdateState::Available(version)
                    }
                    update::Checked::Failed => UpdateState::Failed,
                    update::Checked::NoCurl => {
                        open_download_page();
                        UpdateState::Idle
                    }
                };
            }
            Event::SetupClosed => self.refresh(),
        }
        self.redraw();
    }
    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        let action = match event {
            WindowEvent::RedrawRequested => {
                if let Err(error) = self.paint() {
                    self.error = Some(error);
                    event_loop.exit();
                }
                if let Some(probe) = &mut self.probe
                    && !probe.changed
                {
                    probe.changed = true;
                    self.probe_changes(event_loop);
                    if let Some(probe) = &mut self.probe {
                        probe.deadline = Some(Instant::now() + PROBE_TIME);
                    }
                }
                return;
            }
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => {
                return self.redraw();
            }
            WindowEvent::CloseRequested => return event_loop.exit(),
            WindowEvent::CursorMoved { position, .. } => {
                let scale = self.scale();
                self.cursor = Point {
                    x: position.x / scale,
                    y: position.y / scale,
                };
                if self.pressed {
                    self.panel.drag(self.cursor)
                } else {
                    self.panel.hover(self.cursor)
                }
            }
            WindowEvent::MouseInput {
                state,
                button: MouseButton::Left,
                ..
            } => {
                self.pressed = state == ElementState::Pressed;
                if self.pressed {
                    self.panel.press(self.cursor)
                } else {
                    self.panel.release(self.cursor)
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let notches = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y.round() as i32,
                    MouseScrollDelta::PixelDelta(p) => (p.y / 40.).round() as i32,
                };
                self.panel.wheel(self.cursor, notches)
            }
            WindowEvent::ModifiersChanged(modifiers) => {
                let state: ModifiersState = modifiers.state();
                self.shift = state.shift_key();
                return;
            }
            // Synthetic: a key already held when the window opened (the capture shortcut, Ctrl+C),
            // which X11 reports again; the user did not press it here.
            WindowEvent::KeyboardInput {
                event,
                is_synthetic: false,
                ..
            } if event.state == ElementState::Pressed => {
                match key_input(&event.logical_key, self.shift) {
                    Some(key) => self.panel.key(key),
                    None => return,
                }
            }
            _ => return,
        };
        self.handle(event_loop, action);
    }
    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if let Some(deadline) = self.probe.as_ref().and_then(|probe| probe.deadline) {
            if Instant::now() >= deadline {
                event_loop.exit();
            } else {
                event_loop.set_control_flow(ControlFlow::WaitUntil(deadline));
            }
        }
    }
}

/// The diagnostic's step: the window opened in a throwaway configuration inside `out`, two rows
/// changed by its own clicks, then both found where the editor and the login read them.
pub fn diagnostic_step(out: &Path) -> Result<(), Box<dyn Error>> {
    let config = out.join("settings-config");
    let _ = std::fs::remove_dir_all(&config);
    let status = Process::new(std::env::current_exe()?)
        .arg(PROBE)
        .arg(out)
        .env("XDG_CONFIG_HOME", &config)
        .status()?;
    if !status.success() {
        return Err(format!("settings window failed: {status}").into());
    }
    let stored = settings::load_in(&config.join("shotoshot"))?;
    if !stored.mini_toolbar {
        return Err("settings: the mini toolbar was not stored".into());
    }
    let entry = std::fs::read_to_string(config.join("autostart").join(autostart::FILE))
        .map_err(|e| format!("settings: no autostart entry ({e})"))?;
    if !entry.contains("Exec=") {
        return Err("settings: the autostart entry starts nothing".into());
    }
    if !out.join("settings.png").is_file() {
        return Err("settings: the window was not drawn".into());
    }
    println!("settings: window drawn, mini toolbar and start at login stored");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use shotoshot_ui::settings_panel::Item;

    fn store(name: &str) -> Store {
        let config = std::env::temp_dir().join(format!(
            "shotoshot-settings-window-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&config);
        Store {
            config,
            program: PathBuf::from("/home/me/.local/bin/shotoshot"),
        }
    }
    fn panel_for(store: &Store) -> Panel {
        let stored = store.load().unwrap();
        let mut raster = Raster::new();
        let mut panel = panel(store, &stored, &mut raster, Language::En);
        panel.values = store.values(&stored, Some((0, 0x2C)), Language::En);
        panel
    }
    /// A click on `item` through the panel, then what the store does with it.
    fn click(store: &Store, panel: &mut Panel, item: Item) -> Next {
        let r = panel.control(item).unwrap_or_else(|| panic!("{item:?}"));
        let action = panel.press(r.center());
        let next = store.apply(action, panel).unwrap();
        let stored = store.load().unwrap();
        panel.values = store.values(&stored, None, panel.language);
        next
    }

    #[test]
    fn start_at_login_writes_and_removes_the_entry_install_sh_writes() {
        let store = store("autostart");
        let mut panel = panel_for(&store);
        assert!(!panel.values.startup);
        assert_eq!(click(&store, &mut panel, Item::Startup), Next::Refresh);
        let entry = std::fs::read_to_string(store.autostart()).unwrap();
        assert_eq!(entry, autostart::entry("/home/me/.local/bin/shotoshot"));
        assert!(panel.values.startup);
        assert_eq!(click(&store, &mut panel, Item::Startup), Next::Refresh);
        assert!(!store.autostart().exists());
        assert!(!panel.values.startup);
        // Removing an entry already gone is no failure.
        store.set_start_at_login(false).unwrap();
        std::fs::remove_dir_all(&store.config).unwrap();
    }

    #[test]
    fn settings_round_trip_through_the_panel_and_keep_the_rest() {
        let store = store("round-trip");
        // The editor's own preference, as the editor stores it: Settings never takes it over.
        let path = store.folder().join("settings.txt");
        let rename = shotoshot_core::settings::rename;
        Settings::save_editor_to(&path, None, Some(7), None, None, rename).unwrap();
        let mut panel = panel_for(&store);
        assert_eq!(
            panel.values.shortcuts[0].caps.len(),
            1,
            "the capture key named"
        );
        assert_eq!(click(&store, &mut panel, Item::MiniToolbar), Next::Refresh);
        assert!(store.load().unwrap().mini_toolbar);
        assert!(panel.values.mini_toolbar);
        let larger = Action::Command(Command::InterfaceScale(150));
        assert_eq!(store.apply(larger, &panel).unwrap(), Next::Resize);
        assert_eq!(store.load().unwrap().interface_scale, 150);
        // The magnifier's zoom, as its slider sets it, reaches the file the menu reads.
        let zoom = panel.settings.loupe_zoom;
        panel.settings.loupe_zoom = zoom + 1;
        let saved = Action::Changed {
            save: true,
            sound: false,
        };
        assert_eq!(store.apply(saved, &panel).unwrap(), Next::Repaint);
        let stored = store.load().unwrap();
        assert_eq!(stored.presentation.pointer.loupe_zoom, zoom + 1);
        assert_eq!(
            stored.capture_stroke_width, 7,
            "the editor's own preference kept"
        );
        assert!(stored.mini_toolbar);
        // A dragged slider saves only on release.
        panel.settings.loupe_zoom = zoom;
        let dragged = Action::Changed {
            save: false,
            sound: false,
        };
        store.apply(dragged, &panel).unwrap();
        assert_eq!(
            store.load().unwrap().presentation.pointer.loupe_zoom,
            zoom + 1
        );
        // The language list's choice is stored.
        let chosen = Action::Command(Command::Language(Language::Fr));
        assert_eq!(
            store.apply(chosen, &panel).unwrap(),
            Next::Language(Language::Fr)
        );
        assert_eq!(
            store.load().unwrap().language,
            LanguageChoice::Fixed(Language::Fr)
        );
        // The capture row opens the desktop's binding window.
        let edit = Action::Command(Command::EditShortcut(ShortcutRow::Capture));
        assert_eq!(store.apply(edit, &panel).unwrap(), Next::Setup);
        std::fs::remove_dir_all(&store.config).unwrap();
    }

    #[test]
    fn a_damaged_settings_file_is_kept() {
        let store = store("damaged");
        std::fs::create_dir_all(store.folder()).unwrap();
        let path = store.folder().join("settings.txt");
        std::fs::write(&path, "damaged settings").unwrap();
        let panel = Panel::new(
            Default::default(),
            [0, 0, 0],
            false,
            Values::default(),
            Language::En,
        );
        assert!(
            store
                .apply(Action::Command(Command::MiniToolbar), &panel)
                .is_err()
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "damaged settings");
        std::fs::remove_dir_all(&store.config).unwrap();
    }

    #[test]
    fn keys_reach_the_panel() {
        assert_eq!(
            key_input(&WinitKey::Named(NamedKey::Tab), true),
            Some(KeyInput::Previous)
        );
        assert_eq!(
            key_input(&WinitKey::Named(NamedKey::Escape), false),
            Some(KeyInput::Escape)
        );
        assert_eq!(key_input(&WinitKey::Character("a".into()), false), None);
    }

    #[test]
    fn every_language_fits_the_linux_window_with_the_real_font() {
        let mut raster = Raster::new();
        let store = store("fit");
        let stored = Settings::default();
        for language in Language::ALL {
            let mut panel = panel(&store, &stored, &mut raster, language);
            for magnifier in [false, true] {
                panel.platform = Platform::Linux { magnifier };
                fit(&mut panel, &mut raster);
                for &page in panel.platform.pages() {
                    panel.show_page(page);
                    let cut = panel
                        .overflows(|text, size, _| {
                            Ok::<_, std::convert::Infallible>(raster.measure_text(text, size).x)
                        })
                        .unwrap();
                    assert!(cut.is_empty(), "{} {page:?}: {cut:?}", language.tag());
                }
            }
        }
    }
}
