//! ROLE: The Linux capture editor: a full-screen winit window over the frozen capture,
//! painted by `shotoshot-raster` and driven by the portable `Capture`. A saved document
//! is edited the same way (`document`).
//! OWNER: One editor per capture or document; the process ends with it.
//! INVARIANTS: Window pixels map to capture pixels by a per-axis scale (1:1 on one monitor).
mod document;
mod frame;
mod wake;
use crate::{
    clipboard, failure, files, keymap, lens, monitors, notice, png_io, save_as, settings, timing,
};
use document::{Document, Place};
pub use document::{PROBE, open};
use frame::Scene;
use shotoshot_core::{Label, Modifiers, Point, settings::Settings};
use shotoshot_raster::{
    Loading, Raster, pixmap_from_bgra,
    present::{Presenter, blit},
    shade::Shaded,
};
use shotoshot_text::{Key, Text, tr};
use shotoshot_ui::{
    Capture, CursorKind, DimensionFields, DimensionKey, FieldKey, Host, Image, Monitor, SHADE,
    TextField, caret, keys::KeyOutcome, toolbar::Action, wheel,
};
use std::{
    error::Error,
    num::NonZeroU32,
    path::{Path, PathBuf},
    rc::Rc,
    sync::mpsc,
    time::{Duration, Instant},
};
use tiny_skia::Pixmap;
use winit::{
    application::ApplicationHandler,
    dpi::{LogicalSize, PhysicalPosition, PhysicalSize},
    event::{ElementState, Ime, MouseButton, MouseScrollDelta, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy},
    keyboard::ModifiersState,
    monitor::MonitorHandle,
    platform::{
        startup_notify::{
            EventLoopExtStartupNotify, WindowAttributesExtStartupNotify, reset_activation_token_env,
        },
        wayland::WindowAttributesExtWayland,
    },
    raw_window_handle::{HasWindowHandle, RawWindowHandle},
    window::{Cursor, CursorIcon, CustomCursor, Fullscreen, Window, WindowAttributes, WindowId},
};

/// How long a fresh capture may wait to learn its monitor before filling whichever one
/// the compositor picks; a shown window learns it within a few frames.
const PLACING_LIMIT: Duration = Duration::from_secs(1);
/// How many frames the diagnostic paints to time the loaded editor.
const MEASURED_FRAMES: u8 = 8;
/// The application's name for the desktop: Wayland's app_id and X11's WM_CLASS, as the
/// launcher file is named, so the desktop shows Shotoshot's icon and name for its windows.
pub(crate) const APP_ID: &str = "shotoshot";

/// `attributes` under Shotoshot's name (`APP_ID`); the same field serves Wayland and X11.
pub(crate) fn named(attributes: WindowAttributes) -> WindowAttributes {
    WindowAttributesExtWayland::with_name(attributes, APP_ID, APP_ID)
}

/// Native side of the Linux editor: renderer resources and the portable inline fields.
struct Native {
    raster: Raster,
    field: Option<TextField>,
    dimensions: Option<DimensionFields>,
    modifiers: Modifiers,
    /// Blink of the caret of whichever field is open; `caret_due` is its next change.
    caret: caret::Blink<[usize; 4]>,
    caret_due: Option<Instant>,
}
impl Native {
    fn measure_dimension(raster: &mut Raster, size: f64) -> impl FnMut(&str) -> Point + '_ {
        move |s| raster.measure_text(s, size)
    }
    /// Measures what the size badge shows, so it is as wide as its digits, and places
    /// the open fields in it; before each frame and when the fields open.
    fn layout_badge(&mut self, capture: &mut Capture) {
        let raster = &mut self.raster;
        let texts = self.dimensions.as_ref().map(DimensionFields::texts);
        let measured = capture.measure_badge(texts, |text, size| {
            Ok::<_, std::convert::Infallible>(raster.measure_text(text, size).x)
        });
        let Ok(()) = measured;
        if let Some(fields) = &mut self.dimensions {
            let mut measure = Self::measure_dimension(raster, fields.font_size());
            fields.place(capture, &mut measure);
        }
    }
}
impl Host for Native {
    type Error = Box<dyn Error>;
    // winit keeps delivering pointer events to the window while a button is held.
    fn capture_pointer(&mut self) {}
    fn release_pointer(&mut self) {}
    fn focus_text(&mut self) {}
    fn text_active(&self) -> bool {
        self.field.is_some()
    }
    fn set_text_color(&mut self, rgb: [u8; 3]) {
        if let Some(field) = &mut self.field {
            field.set_color(rgb);
        }
    }
    fn set_text_ink(&mut self, ink: Option<[u8; 3]>) {
        if let Some(field) = &mut self.field {
            field.set_ink(ink);
        }
    }
    fn cancel_text_drag(&mut self) -> bool {
        self.field.as_mut().is_some_and(|f| f.pointer_up())
    }
    fn begin_text(&mut self, capture: &mut Capture, p: Point) -> Result<(), Self::Error> {
        let mut field = TextField::open(capture, p);
        if field.object.is_some() {
            let (raster, size) = (&mut self.raster, field.size as f64);
            field.pointer_down(p, false, &mut |s| raster.measure_annotation_text(s, size));
            field.pointer_up();
        }
        self.field = Some(field);
        Ok(())
    }
    fn finish_text(&mut self, capture: &mut Capture, commit: bool) {
        if let Some(field) = self.field.take()
            && commit
        {
            let (text, size) = (field.text(), field.size as f64);
            let extent = match field.label.and_then(Label::wrap) {
                Some(width) => self
                    .raster
                    .measure_wrapped_annotation_text(text, size, width),
                None => self.raster.measure_annotation_text(text, size),
            };
            field.commit(capture, extent);
        }
    }
    fn text_pointer_down(&mut self, p: Point) -> Result<bool, Self::Error> {
        let extend = self.modifiers.shift;
        let Some(field) = &mut self.field else {
            return Ok(false);
        };
        let (raster, size) = (&mut self.raster, field.size as f64);
        Ok(field.pointer_down(p, extend, &mut |s| raster.measure_annotation_text(s, size)))
    }
    fn text_pointer_move(&mut self, p: Point) -> bool {
        let Some(field) = &mut self.field else {
            return false;
        };
        let (raster, size) = (&mut self.raster, field.size as f64);
        field.pointer_move(p, &mut |s| raster.measure_annotation_text(s, size))
    }
    fn text_pointer_up(&mut self) -> bool {
        self.field.as_mut().is_some_and(|f| f.pointer_up())
    }
    fn text_size(&self) -> Option<f32> {
        self.field.as_ref().map(|field| field.size)
    }
    fn set_text_size(&mut self, size: f32) -> Result<(), Self::Error> {
        if let Some(field) = &mut self.field {
            field.size = size;
        }
        Ok(())
    }
    fn set_text_label(&mut self, position: Point, label: Option<Label>, height: f64) {
        if let Some(field) = &mut self.field {
            field.position = position;
            field.label = label;
            field.height = height;
        }
    }
    fn measure_text(&mut self, text: &str, size: f64) -> Result<Point, Self::Error> {
        Ok(self.raster.measure_annotation_text(text, size))
    }
    fn measure_wrapped_text(
        &mut self,
        text: &str,
        size: f64,
        width: f64,
    ) -> Result<Point, Self::Error> {
        Ok(self
            .raster
            .measure_wrapped_annotation_text(text, size, width))
    }
    fn dimensions_active(&self) -> bool {
        self.dimensions.is_some()
    }
    fn begin_dimensions(&mut self, capture: &mut Capture) -> Result<(), Self::Error> {
        self.finish_text(capture, true);
        capture.editor.cancel();
        self.dimensions = DimensionFields::open(capture);
        self.layout_badge(capture);
        Ok(())
    }
    fn finish_dimensions(&mut self, capture: &mut Capture, commit: bool) -> bool {
        let Some(fields) = &mut self.dimensions else {
            return true;
        };
        if commit && !fields.apply(capture) {
            return false;
        }
        self.dimensions = None;
        true
    }
    fn dimension_pointer_down(&mut self, _: &mut Capture, p: Point) -> Result<bool, Self::Error> {
        let extend = self.modifiers.shift;
        let Some(fields) = &mut self.dimensions else {
            return Ok(false);
        };
        let mut measure = Self::measure_dimension(&mut self.raster, fields.font_size());
        Ok(fields.pointer_down(p, extend, &mut measure))
    }
    fn dimension_pointer_move(&mut self, p: Point) {
        if let Some(fields) = &mut self.dimensions {
            let mut measure = Self::measure_dimension(&mut self.raster, fields.font_size());
            fields.pointer_move(p, &mut measure);
        }
    }
    fn dimension_pointer_up(&mut self) -> bool {
        self.dimensions.as_mut().is_some_and(|f| {
            f.pointer_up();
            true
        })
    }
    // `Editor::key` sends keys to open fields first; this only keeps the rest from them.
    fn dimension_key(&mut self, _: &mut Capture, _: u32) -> bool {
        self.dimensions.is_some()
    }
}

/// Scripted run on a real desktop: gestures, then evidence, then exit.
enum Diagnostic {
    /// `--linux-diagnostic`: a capture, one step per frame, evidence files in `out`, every
    /// stage timed.
    Capture {
        out: PathBuf,
        step: u8,
        watch: Watch,
    },
    /// Its children, each started on a document: moves the first object and saves.
    Document,
}

/// What the scripted capture measures (`timing`).
struct Watch {
    timings: timing::Timings,
    /// When the editor started, for the first frame; `None` once it is on screen.
    started: Option<Instant>,
    /// Paint (present included) and present durations of the frames since `clear`.
    frames: Vec<Duration>,
    presents: Vec<Duration>,
    /// Pointer moves that changed nothing on screen, from the event to the decision.
    still: Vec<Duration>,
}
impl Watch {
    fn clear(&mut self) {
        self.frames.clear();
        self.presents.clear();
        self.still.clear();
    }
}

/// The capture as pixels, made on the first paint of each capture shown (never for the
/// whole desktop of a placing window, which shows only a `placeholder`).
struct Pixels {
    backdrop: Pixmap,
    /// The backdrop under the shade, whose rows lay the shade outside the region.
    shaded: Shaded,
    /// The frame painted over them.
    frame: Pixmap,
}

/// What leaves once the window is off screen (`Editor::leave`).
enum Output {
    /// Ctrl+S, without asking, as on Windows (`Editor::quick_save`).
    Quick,
    /// The button and Ctrl+Shift+S ask where, in the desktop's file chooser, as Windows does.
    /// Without a chooser, the save is the one of Ctrl+S.
    Choose,
    Copy(Image),
}

/// The window closed while `output` is written, and how to open it again if that fails.
struct Hidden {
    output: Output,
    /// Set by the turn of the loop that hid the window: the next turn, once the compositor
    /// was told, does the work.
    armed: bool,
    restore: WindowAttributes,
    /// The desktop's file chooser, once asked (`Output::Choose`).
    chooser: Option<Chooser>,
}

/// A file chooser on its way or open: what its thread reports, and the clock of the wait.
struct Chooser {
    progress: mpsc::Receiver<save_as::Progress>,
    waiting: save_as::Waiting,
}

/// How a file chooser is opened: the portal's, or a diagnostic's stand-in.
type Ask = fn(save_as::Proposal, save_as::Report);

struct Editor {
    /// For a document, an empty stand-in until `resumed` decodes its frame.
    capture: Capture,
    document: Option<Document>,
    native: Native,
    pixels: Option<Pixels>,
    window: Option<Rc<Window>>,
    /// The new-text pointer at the window's scale; made with the window and on each change.
    new_text_cursor: Option<CustomCursor>,
    surface: Option<softbuffer::Surface<Rc<Window>, Rc<Window>>>,
    /// The frame on screen and what changed since, for presenting only the difference.
    presenter: Presenter,
    diagnostic: Option<Diagnostic>,
    /// Preferences at start; the stroke width and custom colour are stored back on exit.
    settings: Settings,
    /// False in diagnostics and when the settings file could not be read (kept as is).
    persist: bool,
    /// Why the last action failed; shown at the top until the next press or key.
    notice: Option<String>,
    error: Option<Box<dyn Error>>,
    /// Until when a fresh capture waits, in a plain window, to learn its monitor: Wayland
    /// names it only once the window is shown, and GNOME shows a plain window (unlike a
    /// full-screen one) on the monitor under the pointer.
    placing: Option<Instant>,
    /// The fingerprint of the frame on screen when it had one (`frame::Scene`): a pointer
    /// move that keeps it repaints nothing.
    shown: Option<u64>,
    /// The deadline the loop last slept until (`wake`).
    slept_for: Option<Instant>,
    /// Whether the input method is on (a text field is open), and where it was told the
    /// caret is.
    ime: Option<(PhysicalPosition<i32>, PhysicalSize<u32>)>,
    /// The window hidden while a save or copy completes.
    hidden: Option<Hidden>,
    /// Wakes the loop when a thread (file chooser, Google Lens) has news.
    proxy: EventLoopProxy<()>,
    ask: Ask,
    /// The Google Lens search under way, which reports how it ended.
    lens: Option<mpsc::Receiver<lens::Searched>>,
}

/// Edits the fresh capture `image` with the fonts loading since before the capture; a
/// diagnostic goes on timing into `timings`.
pub fn run(
    image: Image,
    fonts: Loading,
    diagnostic: Option<(PathBuf, timing::Timings)>,
) -> Result<(), Box<dyn Error>> {
    let diagnostic = diagnostic.map(|(out, timings)| Diagnostic::Capture {
        out,
        step: 0,
        watch: Watch {
            timings,
            started: Some(Instant::now()),
            frames: Vec::new(),
            presents: Vec::new(),
            still: Vec::new(),
        },
    });
    start(image, fonts, None, diagnostic)
}

fn start(
    image: Image,
    fonts: Loading,
    document: Option<Document>,
    diagnostic: Option<Diagnostic>,
) -> Result<(), Box<dyn Error>> {
    image.check()?;
    // Diagnostics run with defaults and never touch the user's preferences.
    let (settings, persist, unreadable) = match diagnostic {
        Some(_) => (Settings::default(), false, None),
        None => match settings::load() {
            Ok(settings) => (settings, true, None),
            Err(error) => (Settings::default(), false, Some(error)),
        },
    };
    // Diagnostics stay in English so that their output does not depend on the PC; unreadable
    // settings leave the session's language, in which the damage is then reported.
    if diagnostic.is_none() {
        crate::language::apply(&settings);
    }
    let notice = unreadable
        .map(|error| Text::with(Key::ErrorSettingsUnreadable, &[("detail", &error)]).to_string());
    // The event loop connects to the compositor while the fonts finish loading.
    let event_loop = EventLoop::new()?;
    let waiting = Instant::now();
    let (raster, loaded) = fonts.wait();
    let mut diagnostic = diagnostic;
    if let Some(Diagnostic::Capture { watch, .. }) = &mut diagnostic {
        watch.timings.record(timing::FONTS, loaded);
        watch.timings.record(timing::FONTS_WAIT, waiting.elapsed());
    }
    let mut editor = Editor {
        pixels: None,
        capture: Capture::new(image),
        document,
        native: Native {
            raster,
            field: None,
            dimensions: None,
            modifiers: Modifiers::default(),
            caret: caret::Blink::new(Instant::now(), Some(caret::DEFAULT_PERIOD)),
            caret_due: None,
        },
        window: None,
        new_text_cursor: None,
        surface: None,
        presenter: Presenter::new(),
        diagnostic,
        settings,
        persist,
        notice,
        error: None,
        placing: None,
        shown: None,
        slept_for: None,
        ime: None,
        hidden: None,
        proxy: event_loop.create_proxy(),
        ask: save_as::ask,
        lens: None,
    };
    editor.prepare();
    event_loop.run_app(&mut editor)?;
    editor.persist_preferences();
    editor.error.map_or(Ok(()), Err)
}

/// Shows the opaque `frame` in `window`, scaled to its size (1:1 on one monitor): only
/// what changed since the frame on screen is copied and handed to the compositor, and a
/// frame equal to it is not presented at all, except on X11: that server keeps no copy of a
/// window, so a redraw may mean that it lost the pixels (painted before the window was
/// mapped, or uncovered) and an equal frame is presented whole.
pub(crate) fn present(
    presenter: &mut Presenter,
    frame: &Pixmap,
    window: &Window,
    surface: &mut softbuffer::Surface<Rc<Window>, Rc<Window>>,
) -> Result<(), Box<dyn Error>> {
    let size = window.inner_size();
    let (Some(w), Some(h)) = (NonZeroU32::new(size.width), NonZeroU32::new(size.height)) else {
        return Ok(());
    };
    surface.resize(w, h)?;
    let frame_size = (frame.width(), frame.height());
    let buffer_size = (size.width, size.height);
    let mut buffer = surface.buffer_mut()?;
    // Opaque frame: premultiplied RGBA equals straight RGB.
    let age = buffer.age();
    let mut plan = presenter.plan(frame.data(), frame_size, buffer_size, age);
    if plan.is_none() && on_x11(window) {
        presenter.forget();
        plan = presenter.plan(frame.data(), frame_size, buffer_size, age);
    }
    let Some(plan) = plan else {
        return Ok(());
    };
    let refresh = plan.refresh.to_buffer(frame_size, buffer_size);
    blit(frame.data(), frame_size, &mut buffer, buffer_size, refresh);
    let changed = plan.changed.to_buffer(frame_size, buffer_size);
    let damage = match (
        NonZeroU32::new(changed.width),
        NonZeroU32::new(changed.height),
    ) {
        (Some(width), Some(height)) => softbuffer::Rect {
            x: changed.x,
            y: changed.y,
            width,
            height,
        },
        // A change the squeezed window does not sample: the compositor redraws it all.
        _ => softbuffer::Rect {
            x: 0,
            y: 0,
            width: w,
            height: h,
        },
    };
    buffer.present_with_damage(&[damage])?;
    presenter.shown(frame.data(), &plan);
    Ok(())
}

fn on_x11(window: &Window) -> bool {
    window.window_handle().is_ok_and(|handle| {
        matches!(
            handle.as_raw(),
            RawWindowHandle::Xlib(_) | RawWindowHandle::Xcb(_)
        )
    })
}

/// The desktop squeezed to `width` × `height` (nearest pixel) under its shade: what a
/// window shows while it learns its monitor, at the cost of its own pixels only.
fn placeholder(image: &Image, width: u32, height: u32) -> Option<Pixmap> {
    let mut pixmap = Pixmap::new(width, height)?;
    let keep = 1. - SHADE.alpha;
    let dim = |v: u8| (f32::from(v) * keep).round() as u8;
    let (iw, ih) = (u64::from(image.width), u64::from(image.height));
    for (i, to) in pixmap
        .data_mut()
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .enumerate()
    {
        let (x, y) = (i as u64 % u64::from(width), i as u64 / u64::from(width));
        let sx = x * iw / u64::from(width);
        let sy = y * ih / u64::from(height);
        let at = ((sy * iw + sx) * 4) as usize;
        let p = &image.pixels[at..at + 4];
        *to = [dim(p[2]), dim(p[1]), dim(p[0]), 255];
    }
    Some(pixmap)
}

/// The confirmation of a save, as Windows words it: where an image went, or that the editable
/// document keeps the screen.
fn confirmation((path, editable): (PathBuf, bool)) -> String {
    if editable {
        tr(Key::NoticeSavedEditable).to_owned()
    } else {
        saved_in(&path)
    }
}

/// Where the new file went, for its confirmation: the folder, the home folder written
/// `~`, and the file's name.
fn saved_in(path: &Path) -> String {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let folder = path.parent().unwrap_or(path);
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let folder = match home.as_deref().and_then(|h| folder.strip_prefix(h).ok()) {
        Some(rest) if rest.as_os_str().is_empty() => "~".to_owned(),
        Some(rest) => format!("~/{}", rest.display()),
        None => folder.display().to_string(),
    };
    Text::with(Key::NoticeSavedIn, &[("folder", &folder), ("name", &name)]).to_string()
}

/// The capture flattened with its annotations, cropped to its region.
fn flattened(raster: &mut Raster, capture: &Capture) -> Result<Image, Box<dyn Error>> {
    let region = capture
        .region
        .ok_or_else(|| crate::failure::visible(Text::new(Key::ErrorNoRegion)))?;
    let editor = &capture.editor;
    Ok(raster
        .export(
            &capture.image,
            editor.background(),
            editor.objects(),
            region,
        )
        .map_err(|e| e.0)?)
}

/// A monitor in desktop pixels.
fn area(monitor: &MonitorHandle) -> monitors::Area {
    monitors::Area {
        x: monitor.position().x,
        y: monitor.position().y,
        width: monitor.size().width,
        height: monitor.size().height,
    }
}

/// The new-text pointer at the system's 32-pixel cursor size times `scale`.
fn new_text_cursor(event_loop: &ActiveEventLoop, scale: f64) -> Option<CustomCursor> {
    let image = shotoshot_ui::cursor_image::new_text((32. * scale).round() as u32);
    let side = u16::try_from(image.size).ok()?;
    let (x, y) = image.hotspot;
    let source = CustomCursor::from_rgba(image.rgba, side, side, x as u16, y as u16).ok()?;
    Some(event_loop.create_custom_cursor(source))
}

fn cursor_icon(kind: CursorKind) -> CursorIcon {
    match kind {
        CursorKind::Arrow => CursorIcon::Default,
        CursorKind::Cross => CursorIcon::Crosshair,
        // Only while the drawn pointer is missing (`Editor::cursor`).
        CursorKind::IBeam | CursorKind::NewText => CursorIcon::Text,
        CursorKind::Hand => CursorIcon::Pointer,
        CursorKind::Move => CursorIcon::Move,
        CursorKind::ResizeNwse => CursorIcon::NwseResize,
        CursorKind::ResizeNesw => CursorIcon::NeswResize,
        CursorKind::ResizeNs => CursorIcon::NsResize,
        CursorKind::ResizeWe => CursorIcon::EwResize,
    }
}

impl Editor {
    fn fail(&mut self, event_loop: &ActiveEventLoop, error: Box<dyn Error>) {
        self.error.get_or_insert(error);
        event_loop.exit();
    }
    /// A failed action keeps the session open and says why, as on Windows; diagnostics
    /// stop on it instead.
    fn report(&mut self, event_loop: &ActiveEventLoop, error: Box<dyn Error>) {
        if self.diagnostic.is_some() {
            return self.fail(event_loop, error);
        }
        // In the interface's language, as everything else the user reads.
        let language = shotoshot_text::language();
        self.notice = Some(failure::text_in(error.as_ref(), language));
        self.redraw();
    }
    /// Stores a changed stroke width, eraser size or custom colour, and a first turn of the
    /// wheel, keeping every other preference.
    fn persist_preferences(&mut self) {
        if !self.persist {
            return;
        }
        let width = self.capture.stroke_width_setting();
        let width = (width != self.settings.capture_stroke_width).then_some(width);
        let eraser = self.capture.eraser_size_setting();
        let eraser = (eraser != self.settings.capture_eraser_size).then_some(eraser);
        let color = self
            .capture
            .custom_color_changed
            .then_some(self.capture.custom_color);
        let mut saved = settings::save_editor(width, eraser, color);
        if saved.is_ok() && !self.settings.wheel_learned && !self.capture.wheel_hint {
            saved = settings::save_wheel_learned();
            self.settings.wheel_learned = saved.is_ok();
        }
        if let Some(unfolded) = self.capture.fold_to_remember()
            && saved.is_ok()
            && unfolded != self.settings.toolbar_unfolded
        {
            saved = settings::save_toolbar_unfolded(unfolded);
            if saved.is_ok() {
                self.settings.toolbar_unfolded = unfolded;
            }
        }
        if let Err(error) = saved {
            let message = Text::with(Key::ErrorSettingsUnsaved, &[("detail", &error)]);
            notice::report(&format!("Shotoshot: {message}"));
        }
    }
    /// Starts the capture with the remembered stroke width, eraser size and custom colour.
    fn prepare(&mut self) {
        self.capture.custom_color = self.settings.last_custom_color;
        self.capture.editor.style.width = self.settings.capture_stroke_width as f64;
        self.capture.editor.eraser_size = self.settings.capture_eraser_size as f64;
        self.capture.wheel_hint = !self.settings.wheel_learned;
        self.capture.interface_size = settings::factor(&self.settings);
        self.capture
            .use_mini_toolbar(self.settings.mini_toolbar, self.settings.toolbar_unfolded);
        // No live capture on Linux yet: no button for it, and F2 does nothing.
        self.capture.live_available = false;
    }
    /// Replaces the capture being edited; its pixels are made at its first paint.
    fn show(&mut self, capture: Capture) -> Result<(), Box<dyn Error>> {
        capture.image.check()?;
        self.pixels = None;
        self.shown = None;
        self.capture = capture;
        self.prepare();
        Ok(())
    }
    /// Once the window's monitor is known, fills it and edits only it, at 1:1. Past the
    /// limit, fills the monitor the compositor chooses with the whole desktop, squeezed.
    fn place(&mut self, event_loop: &ActiveEventLoop) -> Result<(), Box<dyn Error>> {
        let (Some(limit), Some(window)) = (self.placing, self.window.clone()) else {
            return Ok(());
        };
        let current = window.current_monitor();
        if current.is_none() && Instant::now() < limit {
            return Ok(());
        }
        self.placing = None;
        window.set_fullscreen(Some(Fullscreen::Borderless(current.clone())));
        let all: Vec<_> = event_loop.available_monitors().map(|m| area(&m)).collect();
        let size = (self.capture.image.width, self.capture.image.height);
        if let Some(current) = current
            && let Some(crop) = monitors::locate(size, &all, area(&current), current.name())
            && let Some(image) = monitors::crop(&self.capture.image, crop.area)
        {
            self.show(Capture::new(image))?;
            self.set_scale(crop.scale.unwrap_or(window.scale_factor()));
        }
        self.redraw();
        Ok(())
    }
    fn redraw(&self) {
        if let Some(window) = &self.window {
            window.request_redraw();
        }
    }
    /// The window covers one monitor: its display scale sizes the whole interface.
    fn set_scale(&mut self, scale: f64) {
        let image = &self.capture.image;
        self.capture.monitors = vec![Monitor {
            bounds: shotoshot_core::Rect {
                min: Point::default(),
                max: Point {
                    x: image.width as f64,
                    y: image.height as f64,
                },
            },
            scale,
        }];
    }
    /// Window position to capture position.
    fn to_capture(&self, x: f64, y: f64) -> Point {
        let size = self.window.as_ref().map(|w| w.inner_size());
        let (w, h) = size.map_or((1., 1.), |s| {
            (s.width.max(1) as f64, s.height.max(1) as f64)
        });
        Point {
            x: x * self.capture.image.width as f64 / w,
            y: y * self.capture.image.height as f64 / h,
        }
    }
    /// What a frame needs settled before it is drawn or summed up: the toolbar's motion
    /// started (a redraw can come before `about_to_wait`) and the size badge laid out.
    fn settle(&mut self, now: Instant) {
        let current = self
            .capture
            .toolbar_color(self.native.field.as_ref().map(TextField::shown_color));
        let field_ink = self.native.field.as_ref().map(TextField::shown_ink);
        self.capture.observe_toolbar(current, field_ink, now);
        self.native.layout_badge(&mut self.capture);
    }
    fn paint(&mut self) -> Result<(), Box<dyn Error>> {
        let now = Instant::now();
        self.settle(now);
        if self.pixels.is_none() {
            let backdrop = pixmap_from_bgra(&self.capture.image).map_err(|e| e.0)?;
            self.pixels = Some(Pixels {
                shaded: Shaded::new(&mut self.native.raster, &backdrop),
                frame: Pixmap::new(backdrop.width(), backdrop.height()).ok_or("no frame")?,
                backdrop,
            });
        }
        let Some(pixels) = &mut self.pixels else {
            return Ok(());
        };
        // The shade comes from the shaded copy when it can, else through the canvas.
        let laid = pixels
            .shaded
            .start(&pixels.backdrop, &mut pixels.frame, &self.capture);
        let native = &mut self.native;
        // Text field first, then size fields; each its own state so a switch starts solid.
        let state = native
            .field
            .as_ref()
            .map(|f| {
                let [a, b, c] = f.caret_state();
                [2, a, b, c]
            })
            .or_else(|| native.dimensions.as_ref().map(|d| d.caret_state()));
        let caret = state.is_some_and(|state| native.caret.follow(now, state));
        native.caret_due = state.and_then(|_| native.caret.next_change(now));
        let mut scene = Scene {
            capture: &self.capture,
            field: native.field.as_ref(),
            dimensions: native.dimensions.as_ref(),
            notice: self.notice.as_deref(),
            caret,
            now,
            shade: !laid,
        };
        let raster = &mut native.raster;
        scene
            .draw(&mut raster.canvas(&mut pixels.frame))
            .map_err(|e| e.0)?;
        // The fingerprint goes by what is drawn, whoever laid the shade.
        scene.shade = true;
        self.shown = scene
            .fingerprint(&mut raster.canvas(&mut pixels.frame))
            .map_err(|e| e.0)?;
        let (Some(window), Some(surface)) = (&self.window, &mut self.surface) else {
            return Ok(());
        };
        let presenting = Instant::now();
        present(&mut self.presenter, &pixels.frame, window, surface)?;
        if let Some(Diagnostic::Capture { watch, .. }) = &mut self.diagnostic {
            let done = Instant::now();
            watch.presents.push(done - presenting);
            watch.frames.push(done - now);
            if let Some(started) = watch.started.take() {
                watch.timings.record(timing::FIRST_FRAME, done - started);
            }
        }
        Ok(())
    }
    /// While the window learns its monitor: the squeezed desktop, not a painted frame of it.
    fn paint_placeholder(&mut self) -> Result<(), Box<dyn Error>> {
        let (Some(window), Some(surface)) = (&self.window, &mut self.surface) else {
            return Ok(());
        };
        let size = window.inner_size();
        let (width, height) = (size.width.max(1), size.height.max(1));
        let frame = placeholder(&self.capture.image, width, height).ok_or("no placeholder")?;
        present(&mut self.presenter, &frame, window, surface)?;
        if let Some(Diagnostic::Capture { watch, .. }) = &mut self.diagnostic
            && let Some(started) = watch.started.take()
        {
            watch.timings.record(timing::FIRST_FRAME, started.elapsed());
        }
        Ok(())
    }
    /// Whether the frame would now differ from the one on screen; true when that cannot be
    /// told (no fingerprint).
    fn changed(&mut self) -> bool {
        let Some(shown) = self.shown else {
            return true;
        };
        let now = Instant::now();
        self.settle(now);
        let Some(pixels) = &mut self.pixels else {
            return true;
        };
        let native = &mut self.native;
        let scene = Scene {
            capture: &self.capture,
            field: native.field.as_ref(),
            dimensions: native.dimensions.as_ref(),
            notice: self.notice.as_deref(),
            caret: false,
            now,
            shade: true,
        };
        let sum = scene.fingerprint(&mut native.raster.canvas(&mut pixels.frame));
        !matches!(sum, Ok(Some(sum)) if sum == shown)
    }
    /// A pointer move or modifier change: repainted only when the frame changes.
    fn moved(&mut self) {
        if self.changed() {
            self.redraw();
        }
    }
    fn pointer_down(&mut self, p: Point, event_loop: &ActiveEventLoop) {
        self.notice = None;
        let modifiers = self.native.modifiers;
        match self.capture.pointer_down(&mut self.native, p, modifiers) {
            Ok(Some(action)) => self.run(action, event_loop),
            Ok(None) => {}
            Err(error) => self.fail(event_loop, error),
        }
    }
    fn pointer_move(&mut self, p: Point) {
        let modifiers = self.native.modifiers;
        self.capture.pointer_move(&mut self.native, p, modifiers);
        let target = self.capture.hover_target(p);
        self.capture.hover_hint.update(target, Instant::now());
        if let Some(window) = &self.window {
            let over_badge = !self.capture.selecting
                && self
                    .capture
                    .dimensions_bounds()
                    .is_some_and(|r| r.contains(p));
            // The text being typed is not an object yet; a click in it places the caret.
            let raster = &mut self.native.raster;
            let over_field = self.native.field.as_ref().is_some_and(|field| {
                let size = field.size as f64;
                field.contains(p, &mut |s| raster.measure_annotation_text(s, size))
            });
            window.set_cursor(self.cursor(if over_badge || over_field {
                CursorKind::IBeam
            } else {
                self.capture.cursor(p)
            }));
        }
    }
    fn cursor(&self, kind: CursorKind) -> Cursor {
        match (kind, &self.new_text_cursor) {
            (CursorKind::NewText, Some(drawn)) => drawn.clone().into(),
            _ => cursor_icon(kind).into(),
        }
    }
    fn pointer_up(&mut self, p: Point) {
        let modifiers = self.native.modifiers;
        self.capture.pointer_up(&mut self.native, p, modifiers);
    }
    /// Applies a toolbar or shortcut action; the native ones are handled here.
    fn run(&mut self, action: Action, event_loop: &ActiveEventLoop) {
        let commit = !matches!(action, Action::Close);
        if !self.native.finish_dimensions(&mut self.capture, commit) {
            return;
        }
        match action {
            Action::Save | Action::QuickSave => {
                if self.capture.region.is_none() {
                    let refused = failure::visible(Text::new(Key::ErrorNoRegion));
                    return self.report(event_loop, refused.into());
                }
                let output = if action == Action::Save {
                    Output::Choose
                } else {
                    Output::Quick
                };
                self.leave(output, event_loop);
            }
            Action::Copy => match self.export() {
                Ok(image) => self.leave(Output::Copy(image), event_loop),
                Err(error) => self.report(event_loop, error),
            },
            Action::CopyColor(rgb) => {
                let hex = format!("#{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2]);
                if let Err(error) = clipboard::copy_text(&hex) {
                    self.report(event_loop, error);
                }
            }
            Action::Close => event_loop.exit(),
            Action::GoogleSearch => self.search(event_loop),
            // Not available on Linux: live capture.
            Action::Live => {}
            other => self.capture.action(&mut self.native, other),
        }
    }
    fn export(&mut self) -> Result<Image, Box<dyn Error>> {
        flattened(&mut self.native.raster, &self.capture)
    }
    /// Google Lens, as on Windows: the annotated crop goes to a local page that the browser
    /// sends, on this click only; the capture stays open.
    fn search(&mut self, event_loop: &ActiveEventLoop) {
        if self.lens.is_some() {
            return;
        }
        let image = match self.export() {
            Ok(image) => image,
            Err(error) => return self.report(event_loop, error),
        };
        let (sent, received) = mpsc::channel();
        let proxy = self.proxy.clone();
        let started = std::thread::Builder::new()
            .name("Shotoshot Google Lens".into())
            .spawn(move || {
                let _ = sent.send(lens::search(&image));
                let _ = proxy.send_event(());
            });
        if let Err(error) = started {
            return self.report(event_loop, error.into());
        }
        self.capture.searching = true;
        self.lens = Some(received);
        self.notice = Some(tr(Key::NoticeSearching).to_owned());
        self.redraw();
    }
    /// Ends the search under way once it reports. Opened, the capture steps aside for the
    /// browser (minimized: on Windows the browser comes in front of it); the taskbar or the
    /// window switcher brings it back.
    fn follow_search(&mut self, event_loop: &ActiveEventLoop) {
        let Some(received) = &self.lens else {
            return;
        };
        let searched = match received.try_recv() {
            Ok(searched) => Some(searched),
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => None,
        };
        self.lens = None;
        self.capture.searching = false;
        self.notice = None;
        let failed = match searched {
            Some(lens::Searched::Opened) => {
                if let Some(window) = &self.window {
                    window.set_minimized(true);
                }
                return self.redraw();
            }
            Some(lens::Searched::NoBrowser) => Text::new(Key::ErrorLensBrowser),
            Some(lens::Searched::Failed(detail)) => {
                Text::with(Key::ErrorLensFailed, &[("detail", &detail)])
            }
            None => Text::new(Key::ErrorLensInterrupted),
        };
        self.report(event_loop, failure::visible(failed).into());
    }
    /// Closes the window, then writes or copies `output` (`about_to_wait`, the turn after):
    /// the user is back on the desktop while the file is encoded. The capture's diagnostic,
    /// which goes on after its saves, does it at once, window kept; a document's takes the
    /// user's way.
    fn leave(&mut self, output: Output, event_loop: &ActiveEventLoop) {
        // A file chooser needs the window gone, in the diagnostic too.
        let goes_on = matches!(self.diagnostic, Some(Diagnostic::Capture { .. }))
            && !matches!(output, Output::Choose);
        if goes_on || self.window.is_none() {
            let delivered = self.deliver(output);
            return self.left(delivered, None, event_loop);
        }
        let Some(window) = self.window.take() else {
            return;
        };
        let restore = match window.fullscreen() {
            Some(fullscreen) => self.attributes().with_fullscreen(Some(fullscreen)),
            None => self
                .attributes()
                .with_resizable(false)
                .with_inner_size(window.inner_size()),
        };
        // Wayland cannot hide a window: it goes, and comes back only if this fails.
        self.surface = None;
        drop(window);
        self.hidden = Some(Hidden {
            output,
            armed: false,
            restore,
            chooser: None,
        });
    }
    /// Writes or copies `output`; the confirmation to show, as Windows does. A save that was to
    /// be asked is written without asking: there is no file chooser.
    fn deliver(&mut self, output: Output) -> Result<String, Box<dyn Error>> {
        Ok(match output {
            Output::Quick | Output::Choose => confirmation(self.quick_save()?),
            Output::Copy(image) => {
                clipboard::copy_image(&image)?;
                tr(Key::NoticeCopied).to_owned()
            }
        })
    }
    /// The hidden window's turn: writes or copies, or for a save asks the desktop's file
    /// chooser where and waits for it without blocking the loop.
    fn settle_hidden(&mut self, mut hidden: Hidden, event_loop: &ActiveEventLoop) {
        let Output::Choose = hidden.output else {
            event_loop.set_control_flow(ControlFlow::Wait);
            let delivered = self.deliver(hidden.output);
            return self.left(delivered, Some(hidden.restore), event_loop);
        };
        let now = Instant::now();
        if hidden.chooser.is_none() {
            let Ok(proposal) = save_as::propose(&self.save_folder()) else {
                // An unreadable folder: the save without a chooser says what fails.
                return self.chosen(save_as::Answer::Unavailable, hidden.restore, event_loop);
            };
            let (sent, received) = mpsc::channel();
            let proxy = self.proxy.clone();
            (self.ask)(
                proposal,
                Box::new(move |progress| {
                    let _ = sent.send(progress);
                    let _ = proxy.send_event(());
                }),
            );
            hidden.chooser = Some(Chooser {
                progress: received,
                waiting: save_as::Waiting::new(now),
            });
        }
        let Some(chooser) = &mut hidden.chooser else {
            return;
        };
        let mut answer = None;
        while answer.is_none() {
            match chooser.progress.try_recv() {
                Ok(save_as::Progress::Asked) => chooser.waiting.asked(),
                Ok(save_as::Progress::Answered(given)) => answer = Some(given),
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => answer = Some(chooser.waiting.gone()),
            }
        }
        match answer.or_else(|| chooser.waiting.verdict(now)) {
            Some(answer) => self.chosen(answer, hidden.restore, event_loop),
            None => {
                let deadline = chooser.waiting.deadline();
                self.hidden = Some(hidden);
                event_loop.set_control_flow(ControlFlow::WaitUntil(deadline));
            }
        }
    }
    /// Acts on the chooser's `answer`: writes the file chosen and remembers its folder; a
    /// cancel brings the editor back as it was; without a chooser, saves in the default folder.
    fn chosen(
        &mut self,
        answer: save_as::Answer,
        restore: WindowAttributes,
        event_loop: &ActiveEventLoop,
    ) {
        event_loop.set_control_flow(ControlFlow::Wait);
        let delivered = match answer {
            save_as::Answer::Cancelled => {
                if let Err(error) = self.open_window(event_loop, restore) {
                    self.fail(event_loop, error);
                }
                return;
            }
            save_as::Answer::Chosen(path, listed) => self.save_at(&path, listed),
            save_as::Answer::Unavailable => self.deliver(Output::Choose),
        };
        self.left(delivered, Some(restore), event_loop);
    }
    /// Writes the file chosen at `path`. As on Windows, a numbered name never replaces another
    /// file (the next number is taken), any other name replaces the file there; the folder is
    /// remembered for the next save.
    fn save_at(&mut self, path: &Path, listed: save_as::Listed) -> Result<String, Box<dyn Error>> {
        let editable = listed == save_as::Listed::Document;
        let bytes = self.bytes(editable)?;
        let numbered = shotoshot_ui::capture_name::number(path).is_some();
        let path = files::save_at(&bytes, path, numbered)?;
        self.settings.save_editable = editable;
        if let Some(folder) = path.parent() {
            self.settings.folder = folder.to_path_buf();
            if self.persist
                && let Err(error) = settings::save_destination(folder, editable)
            {
                let unsaved = Text::with(Key::ErrorSettingsUnsaved, &[("detail", &error)]);
                notice::report(unsaved.as_str());
            }
        }
        Ok(confirmation((path, editable)))
    }
    /// Ends the session once `delivered`; a failure opens the window again (`restore`,
    /// when it went) and says why.
    fn left(
        &mut self,
        delivered: Result<String, Box<dyn Error>>,
        restore: Option<WindowAttributes>,
        event_loop: &ActiveEventLoop,
    ) {
        match delivered {
            Ok(confirmation) => {
                if self.diagnostic.is_none() {
                    notice::confirm(&confirmation);
                }
                event_loop.exit();
            }
            Err(error) => {
                if let Some(restore) = restore
                    && let Err(error) = self.open_window(event_loop, restore)
                {
                    return self.fail(event_loop, error);
                }
                self.report(event_loop, error);
            }
        }
    }
    /// Ctrl+S, and a save where no file chooser answers, as on Windows: a reopened document
    /// back into its file, otherwise the next "NNN" of the save folder in the type the last
    /// save wrote. Returns the file written and whether it is editable.
    fn quick_save(&mut self) -> Result<(PathBuf, bool), Box<dyn Error>> {
        if let Some(path) = self.document.as_ref().map(|d| d.path.clone()) {
            files::replace(&self.bytes(true)?, &path)?;
            return Ok((path, true));
        }
        let folder = self.save_folder();
        self.save_numbered(self.settings.save_editable, &folder)
    }
    /// The next "NNN" in `folder`, an editable document or a PNG.
    fn save_numbered(
        &mut self,
        editable: bool,
        folder: &Path,
    ) -> Result<(PathBuf, bool), Box<dyn Error>> {
        let bytes = self.bytes(editable)?;
        Ok((files::save_numbered(&bytes, folder, editable)?, editable))
    }
    /// The file of the capture: an editable document, or the flattened PNG.
    fn bytes(&mut self, editable: bool) -> Result<Vec<u8>, Box<dyn Error>> {
        if editable {
            self.capture
                .region
                .ok_or_else(|| failure::visible(Text::new(Key::ErrorNoRegion)))?;
            document::packed(&mut self.native.raster, &self.capture)
        } else {
            png_io::encode(&self.export()?)
        }
    }
    /// Where a save goes when nothing was chosen, as on Windows: the last folder saved in
    /// while it exists, else the Desktop.
    fn save_folder(&self) -> PathBuf {
        let home = std::env::var_os("HOME").map_or_else(|| PathBuf::from("."), PathBuf::from);
        let desktop = user_dir("XDG_DESKTOP_DIR", "Desktop");
        save_as::save_folder(&self.settings.folder, &desktop, &home)
    }
    fn key(&mut self, vk: Option<u32>, text: Option<&str>, event_loop: &ActiveEventLoop) {
        self.notice = None;
        let m = self.native.modifiers;
        if let Some(fields) = &mut self.native.dimensions {
            let raster = &mut self.native.raster;
            let size = fields.font_size();
            let mut measure = |s: &str| raster.measure_text(s, size);
            let key = vk.map(|vk| fields.key(vk, m, &mut measure));
            let mut insert = |s: &str| fields.insert(s, &mut measure);
            let result = match &key {
                Some(DimensionKey::Field(handled)) => {
                    follow_up(Some(handled.clone()), text, m.ctrl, &mut insert)
                }
                None => follow_up(None, text, m.ctrl, &mut insert),
                _ => Ok(()),
            };
            match key {
                Some(DimensionKey::Commit) => {
                    self.native.finish_dimensions(&mut self.capture, true);
                }
                Some(DimensionKey::Cancel) => {
                    self.native.finish_dimensions(&mut self.capture, false);
                }
                _ => {}
            }
            if let Err(error) = result {
                self.report(event_loop, error);
            }
            return;
        }
        if let Some(field) = &mut self.native.field {
            match vk {
                // Escape settles the text, as on Windows: typed text is never dropped.
                Some(27) => return self.native.finish_text(&mut self.capture, true),
                Some(13) if m.ctrl => return self.native.finish_text(&mut self.capture, true),
                _ => {}
            }
            let (raster, size) = (&mut self.native.raster, field.size as f64);
            let handled =
                vk.map(|vk| field.key(vk, m, &mut |s| raster.measure_annotation_text(s, size)));
            if let Err(error) = follow_up(handled, text, m.ctrl, &mut |s| field.insert(s)) {
                self.report(event_loop, error);
            }
            return;
        }
        let Some(vk) = vk else {
            return;
        };
        match self.capture.key(&mut self.native, vk, m) {
            KeyOutcome::Ignored | KeyOutcome::Handled => {}
            KeyOutcome::Action(a) => self.run(a, event_loop),
            KeyOutcome::CopyAnnotations => {
                let objects = self.capture.editor.copy_selected();
                if objects.is_empty() {
                    self.run(Action::Copy, event_loop);
                } else {
                    self.capture.copied_objects = objects;
                    self.capture.paste_count = 0;
                }
            }
            KeyOutcome::PasteAnnotations => {
                self.capture.paste_count = self.capture.paste_count.saturating_add(1);
                let offset = 16. * self.capture.paste_count as f64;
                let objects = self.capture.clipboard();
                self.capture.editor.paste_objects(
                    &objects,
                    Point {
                        x: offset,
                        y: offset,
                    },
                );
            }
            KeyOutcome::Close => event_loop.exit(),
        }
    }
    /// Times pointer moves that change nothing on screen, back and forth by a pixel around
    /// `rest` (an empty spot of the region, select tool in hand): each must decide to
    /// repaint nothing, and quickly.
    fn still_moves(&mut self, rest: Point) -> Result<(), Box<dyn Error>> {
        self.run_tool(shotoshot_core::Tool::Select);
        self.pointer_move(rest);
        // The toolbar marks the new tool with a short motion, and a hint may be fading:
        // frames that do change. The measure starts once all is still.
        let settled = Instant::now() + Duration::from_secs(2);
        self.paint()?;
        while let Some(ms) = self.capture.next_tick(Instant::now()) {
            if Instant::now() > settled {
                return Err("the editor never came to rest".into());
            }
            std::thread::sleep(Duration::from_millis(u64::from(ms)));
            self.paint()?;
        }
        let mut still = Vec::new();
        for i in 0..MEASURED_FRAMES {
            let p = rest
                + Point {
                    x: f64::from(i % 2),
                    y: 0.,
                };
            let moving = Instant::now();
            self.pointer_move(p);
            let changed = self.changed();
            still.push(moving.elapsed());
            if changed {
                // Rare on the Pi under load (1 run in 6 on 2026-12-14, not reproduced): the
                // state printed says which clock or element moved the next time it happens.
                let again = self.changed();
                let state = format!(
                    "again {again}, field {}, dimensions {}, notice {:?}, tick {:?}",
                    self.native.field.is_some(),
                    self.native.dimensions.is_some(),
                    self.notice,
                    self.capture.next_tick(Instant::now()),
                );
                return Err(format!(
                    "a pointer move to {p:?} changing nothing would repaint ({state})"
                )
                .into());
            }
        }
        if let Some(Diagnostic::Capture { watch, .. }) = &mut self.diagnostic {
            watch.still = still;
            watch
                .timings
                .record_median(timing::STILL_MOVE, &watch.still);
        }
        println!("pointer: {MEASURED_FRAMES} moves changing nothing, none repainted");
        Ok(())
    }
    fn run_tool(&mut self, tool: shotoshot_core::Tool) {
        self.capture.action(&mut self.native, Action::Tool(tool));
    }
    /// One scripted interaction per frame, so each state is really presented.
    fn diagnostic_step(&mut self, event_loop: &ActiveEventLoop) -> Result<(), Box<dyn Error>> {
        let (out, step) = match &self.diagnostic {
            None => return Ok(()),
            Some(Diagnostic::Document) => {
                document::move_first_object(&mut self.capture)?;
                self.run(Action::QuickSave, event_loop);
                return Ok(());
            }
            Some(Diagnostic::Capture { out, step, .. }) => (out.clone(), *step),
        };
        let (w, h) = (
            self.capture.image.width as f64,
            self.capture.image.height as f64,
        );
        let at = |fx: f64, fy: f64| Point {
            x: w * fx,
            y: h * fy,
        };
        match step {
            0 => {
                self.pointer_down(at(0.2, 0.2), event_loop);
                self.pointer_move(at(0.7, 0.65));
                self.pointer_up(at(0.7, 0.65));
            }
            1 => {
                // Size badge: width by expression, height after Tab.
                let bounds = self.capture.dimensions_bounds().ok_or("no size badge")?;
                let size = self.capture.region.ok_or("no region")?.size();
                let press = bounds.min + Point { x: 10., y: 10. };
                self.pointer_down(press, event_loop);
                self.pointer_up(press);
                let (w, h) = (size.x.round(), size.y.round());
                self.key(None, Some(&format!("{w}-40")), event_loop);
                self.key(Some(9), None, event_loop);
                self.key(None, Some(&format!("({h}+10)-10")), event_loop);
            }
            2 => {
                let frame = self.pixels.as_ref().ok_or("not painted")?;
                let frame = shotoshot_raster::image_from_pixmap(&frame.frame, 0, 0);
                png_io::save(&frame, &out.join("dimensions.png"))?;
                let typed = self
                    .native
                    .dimensions
                    .as_ref()
                    .ok_or("size fields closed")?;
                let [w, h] = typed.texts().map(str::to_owned);
                let before = self.capture.region.ok_or("no region")?.size();
                self.key(Some(13), None, event_loop);
                if self.native.dimensions.is_some() {
                    return Err(format!("size fields refused {w} x {h}").into());
                }
                let after = self.capture.region.ok_or("no region")?.size();
                if after
                    != (Point {
                        x: before.x.round() - 40.,
                        y: before.y.round(),
                    })
                {
                    return Err(format!("size fields gave {} x {}", after.x, after.y).into());
                }
                println!("dimensions: {w} x {h} applied, {} x {}", after.x, after.y);
            }
            3 => {
                self.run(Action::Tool(shotoshot_core::Tool::Rectangle), event_loop);
                self.pointer_down(at(0.25, 0.3), event_loop);
                self.pointer_up(at(0.4, 0.45));
                self.run(Action::Tool(shotoshot_core::Tool::Arrow), event_loop);
                self.pointer_down(at(0.6, 0.55), event_loop);
                self.pointer_up(at(0.42, 0.4));
            }
            4 => {
                self.run(Action::Tool(shotoshot_core::Tool::Text), event_loop);
                self.pointer_down(at(0.45, 0.25), event_loop);
                if let Some(field) = &mut self.native.field {
                    field.insert("Shotoshot on Linux");
                }
                self.pointer_move(at(0.5, 0.5));
            }
            5 => {
                // Save asks the desktop's file chooser with the window gone; this one is
                // cancelled at once, and the capture must come back as it was.
                self.ask = cancelled_chooser;
                self.run(Action::Save, event_loop);
                if self.window.is_some() || self.hidden.is_none() {
                    return Err("Save did not leave the screen to the file chooser".into());
                }
            }
            6 => {
                let typed = self.native.field.as_ref().map(TextField::text);
                if typed != Some("Shotoshot on Linux") || self.capture.region.is_none() {
                    return Err("the capture did not come back as it was after a cancel".into());
                }
                println!("save: file chooser cancelled, capture back as it was");
            }
            _ => {
                let frame = self.pixels.as_ref().ok_or("not painted")?;
                let frame = shotoshot_raster::image_from_pixmap(&frame.frame, 0, 0);
                png_io::save(&frame, &out.join("frame.png"))?;
                // The compositor's own view proves the window is really on screen.
                let grim = std::process::Command::new("grim")
                    .arg(out.join("screen.png"))
                    .status();
                println!(
                    "screen: {}",
                    if grim.is_ok_and(|s| s.success()) {
                        "grim ok"
                    } else {
                        "grim unavailable"
                    }
                );
                // The loaded frame, measured as the user sees it: pointer moving over the
                // selection, with the shapes, the text being typed and the toolbar.
                if let Some(Diagnostic::Capture { watch, .. }) = &mut self.diagnostic {
                    watch.clear();
                }
                for i in 0..MEASURED_FRAMES {
                    let drift = 0.01 * i as f64;
                    self.pointer_move(at(0.5 + drift, 0.5 + drift));
                    self.paint()?;
                }
                let exporting = Instant::now();
                let exported = self.export()?;
                let exporting = exporting.elapsed();
                if let Some(Diagnostic::Capture { watch, .. }) = &mut self.diagnostic {
                    watch.timings.record_median(timing::FRAME, &watch.frames);
                    watch
                        .timings
                        .record_median(timing::PRESENT, &watch.presents);
                    watch.timings.record(timing::EXPORT, exporting);
                }
                self.native.finish_text(&mut self.capture, true);
                self.still_moves(at(0.3, 0.6))?;
                let (saved, _) = self.save_numbered(false, &out)?;
                println!(
                    "editor: {} objects, saved {}, export {}x{}",
                    self.capture.editor.objects().len(),
                    saved.display(),
                    exported.width,
                    exported.height
                );
                self.document_diagnostic(&out, event_loop)?;
                // Another client must read the copy while the helper owns the clipboard.
                // Read at once: the copy returns only once another program can read it.
                let expected = self.export()?;
                let copying = Instant::now();
                let mut copied = clipboard::copy_image(&expected)?;
                let copying = copying.elapsed();
                let read = clipboard::image_size();
                let _ = copied.helper.kill();
                let _ = copied.helper.wait();
                if !copied.ready {
                    return Err("the clipboard helper never confirmed its copy".into());
                }
                let (w, h) = read?;
                if (w, h) != (expected.width as usize, expected.height as usize) {
                    return Err(format!("clipboard holds {w}x{h}").into());
                }
                if let Some(Diagnostic::Capture { watch, .. }) = &mut self.diagnostic {
                    watch.timings.record(timing::COPY, copying);
                }
                println!("clipboard: {w}x{h} read back");
                if let Some(Diagnostic::Capture { watch, .. }) = &self.diagnostic {
                    watch.timings.report()?;
                }
                event_loop.exit();
                return Ok(());
            }
        }
        if let Some(Diagnostic::Capture { step, .. }) = &mut self.diagnostic {
            *step += 1;
        }
        self.redraw();
        Ok(())
    }
}

/// The diagnostic's file chooser: cancelled as soon as asked (a real one waits for a person).
fn cancelled_chooser(_: save_as::Proposal, report: save_as::Report) {
    report(save_as::Progress::Asked);
    report(save_as::Progress::Answered(save_as::Answer::Cancelled));
}

/// Typed text and clipboard work left after a key reached an inline field.
fn follow_up(
    handled: Option<FieldKey>,
    typed: Option<&str>,
    ctrl: bool,
    insert: &mut dyn FnMut(&str),
) -> Result<(), Box<dyn Error>> {
    match handled {
        Some(FieldKey::Ignored) | None if !ctrl => {
            if let Some(typed) = typed {
                insert(typed);
            }
        }
        Some(FieldKey::Copy(text)) if !text.is_empty() => {
            clipboard::copy_text(&text)?;
        }
        Some(FieldKey::Paste) => {
            if let Some(text) = clipboard::paste_text() {
                insert(&text);
            }
        }
        _ => {}
    }
    Ok(())
}

/// An XDG user folder from `~/.config/user-dirs.dirs`, else `~/<fallback>`.
pub fn user_dir(key: &str, fallback: &str) -> PathBuf {
    let home = std::env::var_os("HOME").map_or_else(|| PathBuf::from("."), PathBuf::from);
    let prefix = format!("{key}=");
    let configured = std::fs::read_to_string(home.join(".config/user-dirs.dirs"))
        .ok()
        .and_then(|dirs| {
            dirs.lines()
                .find_map(|l| l.strip_prefix(prefix.as_str()).map(str::to_owned))
                .map(|v| {
                    v.trim_matches('"')
                        .replace("$HOME", &home.to_string_lossy())
                })
        });
    configured.map_or_else(|| home.join(fallback), PathBuf::from)
}

impl Editor {
    /// What every window of the editor starts from: title, no frame, Shotoshot's name.
    fn attributes(&self) -> WindowAttributes {
        named(
            Window::default_attributes()
                .with_title("Shotoshot")
                .with_decorations(false),
        )
    }
    /// Opens the window and its surface with `attributes`, drawn from scratch.
    fn open_window(
        &mut self,
        event_loop: &ActiveEventLoop,
        attributes: WindowAttributes,
    ) -> Result<(), Box<dyn Error>> {
        let window = Rc::new(event_loop.create_window(attributes)?);
        let context = softbuffer::Context::new(window.clone())?;
        self.surface = Some(softbuffer::Surface::new(&context, window.clone())?);
        self.presenter = Presenter::new();
        self.shown = None;
        self.ime = None;
        self.new_text_cursor = new_text_cursor(event_loop, window.scale_factor());
        window.set_cursor(CursorIcon::Crosshair);
        self.window = Some(window);
        self.redraw();
        Ok(())
    }
    /// The input method follows the text field: on while one is open, told where its caret
    /// is so its window comes beside it, off otherwise (the canvas's keys are shortcuts).
    fn follow_ime(&mut self) {
        let Some(window) = &self.window else {
            return;
        };
        let area = self.native.field.as_ref().map(|field| {
            let (raster, size) = (&mut self.native.raster, field.size as f64);
            let caret = field.caret_box(&mut |s| raster.measure_annotation_text(s, size));
            let size = window.inner_size();
            let (w, h) = (size.width.max(1) as f64, size.height.max(1) as f64);
            let (sx, sy) = (
                w / self.capture.image.width as f64,
                h / self.capture.image.height as f64,
            );
            let min = PhysicalPosition::new((caret.min.x * sx) as i32, (caret.min.y * sy) as i32);
            let height = (caret.size().y * sy).ceil().max(1.) as u32;
            (min, PhysicalSize::new(1, height))
        });
        if area == self.ime {
            return;
        }
        if area.is_some() != self.ime.is_some() {
            window.set_ime_allowed(area.is_some());
        }
        if let Some((position, size)) = area {
            window.set_ime_cursor_area(position, size);
        }
        self.ime = area;
    }
    /// What the input method sends to the open text field.
    fn ime(&mut self, ime: Ime, event_loop: &ActiveEventLoop) {
        match ime {
            Ime::Preedit(text, _) => {
                if let Some(field) = &mut self.native.field {
                    field.set_preedit(&text);
                }
            }
            Ime::Commit(text) => {
                if let Some(field) = &mut self.native.field {
                    field.set_preedit("");
                }
                self.key(None, Some(&text), event_loop);
            }
            Ime::Enabled => {}
            Ime::Disabled => {
                if let Some(field) = &mut self.native.field {
                    field.set_preedit("");
                }
            }
        }
        self.redraw();
    }
}

impl ApplicationHandler for Editor {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() || self.hidden.is_some() {
            return;
        }
        let reopened = match self.open_document(event_loop) {
            Ok(place) => place,
            Err(error) => return self.fail(event_loop, error),
        };
        // A diagnostic takes the path of several monitors even on one, so the Pi runs it.
        let several = event_loop.available_monitors().nth(1).is_some();
        let wait = reopened.is_none() && (several || self.diagnostic.is_some());
        let mut attributes = self.attributes();
        // The desktop hands the launch's activation token over: with it, GNOME and KDE give
        // the new window the keyboard. It serves once, so the processes started later
        // (message windows) do not reuse it.
        if let Some(token) = event_loop.read_token_from_env() {
            attributes = attributes.with_activation_token(token);
            reset_activation_token_env();
        }
        let attributes = match reopened {
            Some(Place::Window(size)) => attributes.with_resizable(false).with_inner_size(size),
            Some(Place::Monitor(monitor)) => {
                attributes.with_fullscreen(Some(Fullscreen::Borderless(Some(monitor))))
            }
            None if wait => attributes
                .with_resizable(false)
                .with_inner_size(LogicalSize::new(320, 180)),
            None => attributes.with_fullscreen(Some(Fullscreen::Borderless(None))),
        };
        if let Err(error) = self.open_window(event_loop, attributes) {
            return self.fail(event_loop, error);
        }
        self.placing = wait.then(|| Instant::now() + PLACING_LIMIT);
        if let Some(window) = &self.window {
            self.set_scale(window.scale_factor());
        }
        // X11 knows the monitor at once; Wayland once shown (`about_to_wait`).
        if let Err(error) = self.place(event_loop) {
            self.fail(event_loop, error);
        }
    }
    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                self.set_scale(scale_factor);
                self.new_text_cursor = new_text_cursor(event_loop, scale_factor);
                self.redraw();
            }
            WindowEvent::RedrawRequested => {
                // Until it knows its monitor, the window shows the desktop squeezed; the
                // script starts on the monitor's own capture.
                if self.placing.is_some() {
                    if let Err(error) = self.paint_placeholder() {
                        self.fail(event_loop, error);
                    }
                    return;
                }
                if let Err(error) = self.paint() {
                    return self.fail(event_loop, error);
                }
                if let Err(error) = self.diagnostic_step(event_loop) {
                    self.fail(event_loop, error);
                }
            }
            WindowEvent::ModifiersChanged(m) => {
                let state: ModifiersState = m.state();
                self.native.modifiers = Modifiers {
                    shift: state.shift_key(),
                    alt: state.alt_key(),
                    ctrl: state.control_key(),
                };
                let modifiers = self.native.modifiers;
                self.capture.editor.update_modifiers(modifiers);
                self.moved();
            }
            WindowEvent::CursorMoved { position, .. } => {
                let p = self.to_capture(position.x, position.y);
                self.pointer_move(p);
                self.moved();
            }
            WindowEvent::MouseInput {
                state,
                button: MouseButton::Left,
                ..
            } => {
                let p = self.capture.pointer;
                match state {
                    ElementState::Pressed => self.pointer_down(p, event_loop),
                    ElementState::Released => self.pointer_up(p),
                }
                self.redraw();
            }
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Right,
                ..
            } => {
                let p = self.capture.pointer;
                if self.capture.secondary_down(&mut self.native, p) {
                    self.redraw();
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let lines = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y as f64,
                    MouseScrollDelta::PixelDelta(p) => p.y / 40.,
                };
                // Touchpads report fractions of a line; the capture sums them into notches.
                let travel = (lines * f64::from(wheel::NOTCH)).round() as i16;
                if travel != 0 {
                    if let Err(error) = self.capture.wheel(&mut self.native, travel) {
                        self.fail(event_loop, error);
                    }
                    self.redraw();
                }
            }
            // Synthetic: a key already held when the window opened (the capture shortcut, Ctrl+C),
            // which X11 reports again; the user did not press it here.
            WindowEvent::KeyboardInput {
                event,
                is_synthetic: false,
                ..
            } if event.state == ElementState::Pressed => {
                let vk = keymap::virtual_key(&event.logical_key, event.physical_key);
                self.key(vk, event.text.as_deref(), event_loop);
                self.redraw();
            }
            WindowEvent::Ime(ime) => self.ime(ime, event_loop),
            _ => {}
        }
    }
    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        // A save or copy waits one turn after the window went, so that the compositor took
        // it off the screen before the file is encoded.
        if let Some(hidden) = &mut self.hidden
            && !hidden.armed
        {
            hidden.armed = true;
            return event_loop.set_control_flow(ControlFlow::Poll);
        }
        if let Some(hidden) = self.hidden.take() {
            return self.settle_hidden(hidden, event_loop);
        }
        self.follow_search(event_loop);
        // Any Wayland event wakes the loop, the window's arrival on a monitor included.
        if let Err(error) = self.place(event_loop) {
            return self.fail(event_loop, error);
        }
        self.follow_ime();
        // Wake only at deadlines: hover-hint delays and fade frames, the toolbar's one-shot
        // motion, caret blinks and the placing limit; otherwise sleep until input.
        let now = Instant::now();
        let current = self
            .capture
            .toolbar_color(self.native.field.as_ref().map(TextField::shown_color));
        let field_ink = self.native.field.as_ref().map(TextField::shown_ink);
        self.capture.observe_toolbar(current, field_ink, now);
        let animation = self
            .capture
            .next_tick(now)
            .map(|ms| now + Duration::from_millis(ms as u64));
        let wake = wake::wake(
            now,
            self.slept_for,
            &[animation, self.native.caret_due, self.placing],
        );
        self.slept_for = wake.until;
        event_loop.set_control_flow(wake.until.map_or(ControlFlow::Wait, ControlFlow::WaitUntil));
        if wake.redraw {
            self.redraw();
        }
    }
}
