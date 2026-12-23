//! ROLE: Message window for what happens outside the editor: failures (capture refused,
//! instant capture) and the confirmation of an action that closed it.
//! Linux desktops may lack a notification service (Raspberry Pi OS has none), so Shotoshot
//! shows its own, as Windows does.
//! OWNER: `lib::run` on error, the editor after a save. Closes after its delay, a click or
//! a key.
//! INVARIANTS: On X11 it never takes the keyboard from the window being used
//! (override-redirect, as notifications do); Wayland leaves focus and place to the compositor.
use crate::editor::{named, present};
use shotoshot_core::{Point, Rect};
use shotoshot_raster::{Loading, Raster, present::Presenter};
use shotoshot_ui::{Tone, draw_notice, notice_size};
use std::{
    error::Error,
    rc::Rc,
    time::{Duration, Instant},
};
use tiny_skia::{Color, Pixmap};
use winit::{
    application::ApplicationHandler,
    dpi::{LogicalSize, PhysicalPosition, PhysicalSize},
    event::{ElementState, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
    monitor::MonitorHandle,
    platform::x11::{ActiveEventLoopExtX11, WindowAttributesExtX11, WindowType},
    window::{Window, WindowId},
};

/// How long a failure stays up at least, unless dismissed.
const DURATION: Duration = Duration::from_secs(6);
/// Reading time of a failure, per character: a long one stays up longer.
const PER_CHARACTER: Duration = Duration::from_millis(90);
/// How long a confirmation stays up: read at a glance, as on Windows.
const BRIEF: Duration = Duration::from_secs(2);
/// Widest line of a message, in logical pixels: a long one breaks instead of leaving the
/// screen.
const LINE: f64 = 520.;
/// Text size `draw_notice` uses, which decides where the lines break.
const TEXT_SIZE: f64 = 13.;
/// Distance to the bottom of the monitor, in logical pixels.
const BOTTOM: f64 = 72.;
/// `shotoshot --notice <message>` shows the window and exits.
pub const ARG: &str = "--notice";
/// `shotoshot --confirmation <message>` does the same, briefly.
pub const CONFIRMATION: &str = "--confirmation";

/// Shows `message` from its own process: winit allows one event loop per process, and
/// the one that speaks (editor, capture) may already have used it. `kind` is `ARG` or
/// `CONFIRMATION`.
pub fn spawn(kind: &str, message: &str) -> std::io::Result<std::process::Child> {
    std::process::Command::new(crate::program::path()?)
        .arg(kind)
        .arg(message)
        .spawn()
}
fn duration(message: &str, tone: Tone) -> Duration {
    match tone {
        Tone::Done | Tone::News => BRIEF,
        Tone::Failure => DURATION.max(PER_CHARACTER * message.chars().count() as u32),
    }
}
/// A failure in its window, falling back to the desktop's notifications, then to the terminal,
/// when no process can start.
pub fn report(message: &str) {
    if let Err(error) = spawn(ARG, message)
        && !notify(message, duration(message, Tone::Failure))
    {
        eprintln!("{message} (message window unavailable: {error})");
    }
}
/// A confirmation in its window. The action it confirms is done either way.
pub fn confirm(message: &str) {
    if let Err(error) = spawn(CONFIRMATION, message)
        && !notify(message, duration(message, Tone::Done))
    {
        eprintln!("{message} (message window unavailable: {error})");
    }
}

/// `message` through the desktop's notification service, when `notify-send` is installed: what
/// is left when Shotoshot's own window cannot open (a library missing). Whether it was shown.
fn notify(message: &str, duration: Duration) -> bool {
    std::process::Command::new("notify-send")
        .arg("--app-name=Shotoshot")
        .arg("--icon=shotoshot")
        .arg(format!("--expire-time={}", duration.as_millis()))
        .arg("--")
        .arg(message)
        .stdin(std::process::Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

struct Notice {
    raster: Raster,
    /// The message, broken into lines.
    message: String,
    tone: Tone,
    /// The interface size chosen in Settings.
    interface_size: f64,
    /// The box on a monitor at 100 %, which sizes the window in logical pixels.
    logical: (u32, u32),
    /// The box drawn for the window's scale, and that scale.
    frame: Option<(f64, Pixmap)>,
    deadline: Instant,
    window: Option<Rc<Window>>,
    surface: Option<softbuffer::Surface<Rc<Window>, Rc<Window>>>,
    presenter: Presenter,
    error: Option<Box<dyn Error>>,
}

/// Shows `message` for as long as its `tone` asks in its window, or through the desktop's notifications when
/// the window cannot open.
pub fn show(message: &str, tone: Tone) -> Result<(), Box<dyn Error>> {
    window(message, tone).or_else(|error| {
        if notify(message, duration(message, tone)) {
            Ok(())
        } else {
            Err(error)
        }
    })
}

fn window(message: &str, tone: Tone) -> Result<(), Box<dyn Error>> {
    // The fonts load while the event loop connects to the compositor.
    let fonts = Loading::start();
    let event_loop = EventLoop::new()?;
    let (mut raster, _) = fonts.wait();
    // Sized at 100 % before any window exists; drawn at the window's scale once it does.
    let lines = raster.wrapped_text(message, TEXT_SIZE, LINE);
    let interface_size = crate::settings::interface_size();
    let logical = box_size(&mut raster, &lines, tone, interface_size)?;
    let mut notice = Notice {
        raster,
        message: lines,
        tone,
        interface_size,
        logical,
        frame: None,
        deadline: Instant::now() + duration(message, tone),
        window: None,
        surface: None,
        presenter: Presenter::new(),
        error: None,
    };
    event_loop.run_app(&mut notice)?;
    notice.error.map_or(Ok(()), Err)
}

/// The message box's size in pixels at `scale`, as the text needs it.
fn box_size(
    raster: &mut Raster,
    message: &str,
    tone: Tone,
    scale: f64,
) -> Result<(u32, u32), Box<dyn Error>> {
    let mut scratch = Pixmap::new(1, 1).ok_or("no pixmap")?;
    let size =
        notice_size(&mut raster.canvas(&mut scratch), message, scale, tone).map_err(|e| e.0)?;
    Ok((size.x.ceil() as u32, size.y.ceil() as u32))
}

/// The message box at `scale`, filling `size` (the window's pixels).
fn draw(
    raster: &mut Raster,
    message: &str,
    tone: Tone,
    scale: f64,
    (width, height): (u32, u32),
) -> Result<Pixmap, Box<dyn Error>> {
    let mut frame = Pixmap::new(width.max(1), height.max(1)).ok_or("message too large")?;
    // The window is opaque: its corners take the box colour.
    frame.fill(Color::from_rgba8(25, 25, 28, 255));
    let bounds = Rect {
        min: Point::default(),
        max: Point {
            x: f64::from(frame.width()),
            y: f64::from(frame.height()),
        },
    };
    draw_notice(&mut raster.canvas(&mut frame), bounds, message, scale, tone).map_err(|e| e.0)?;
    Ok(frame)
}

/// Top left corner of a box of `size` at the bottom centre of the monitor at `origin`.
fn bottom_center(
    origin: PhysicalPosition<i32>,
    monitor: PhysicalSize<u32>,
    size: (u32, u32),
    scale: f64,
) -> PhysicalPosition<i32> {
    let free = |all: u32, taken: u32| all.saturating_sub(taken) as i32;
    let rise = (BOTTOM * scale).round() as i32;
    PhysicalPosition::new(
        origin.x + free(monitor.width, size.0) / 2,
        origin.y + (free(monitor.height, size.1) - rise).max(0),
    )
}

/// The monitor being used on X11: the one under the pointer, else the first one.
fn monitor_in_use(event_loop: &ActiveEventLoop) -> Option<MonitorHandle> {
    let pointer = crate::x11::pointer().ok();
    let mut monitors: Vec<_> = event_loop.available_monitors().collect();
    let under = monitors.iter().position(|m| {
        let (at, size) = (m.position(), m.size());
        pointer.is_some_and(|(x, y)| {
            (at.x..at.x + size.width as i32).contains(&x)
                && (at.y..at.y + size.height as i32).contains(&y)
        })
    });
    (!monitors.is_empty()).then(|| monitors.swap_remove(under.unwrap_or(0)))
}

impl Notice {
    fn paint(&mut self) -> Result<(), Box<dyn Error>> {
        let (Some(window), Some(surface)) = (&self.window, &mut self.surface) else {
            return Ok(());
        };
        let scale = window.scale_factor() * self.interface_size;
        let size = window.inner_size();
        let size = (size.width, size.height);
        let stale = self
            .frame
            .as_ref()
            .is_none_or(|(at, frame)| *at != scale || (frame.width(), frame.height()) != size);
        if stale {
            let frame = draw(&mut self.raster, &self.message, self.tone, scale, size)?;
            self.frame = Some((scale, frame));
        }
        if let Some((_, frame)) = &self.frame {
            present(&mut self.presenter, frame, window, surface)?;
        }
        Ok(())
    }
}

impl ApplicationHandler for Notice {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        // Logical: the desktop gives it the pixels of its monitor's scale (HiDPI).
        let (width, height) = self.logical;
        let mut attributes = named(
            Window::default_attributes()
                .with_title("Shotoshot")
                .with_decorations(false)
                .with_resizable(false)
                .with_inner_size(LogicalSize::new(width, height)),
        );
        if event_loop.is_x11() {
            attributes = attributes
                .with_override_redirect(true)
                .with_x11_window_type(vec![WindowType::Notification]);
            if let Some(monitor) = monitor_in_use(event_loop) {
                let scale = monitor.scale_factor();
                let size = LogicalSize::new(width, height).to_physical::<u32>(scale);
                attributes = attributes.with_position(bottom_center(
                    monitor.position(),
                    monitor.size(),
                    (size.width, size.height),
                    scale,
                ));
            }
        }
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
    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::RedrawRequested => {
                if let Err(error) = self.paint() {
                    self.error = Some(error);
                    event_loop.exit();
                }
            }
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => {
                if let Some(window) = &self.window {
                    window.request_redraw();
                }
            }
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                ..
            } => event_loop.exit(),
            // Synthetic: a key already held when the window opened (the capture shortcut, Ctrl+C),
            // which X11 reports again; the user did not press it here.
            WindowEvent::KeyboardInput {
                event,
                is_synthetic: false,
                ..
            } if event.state == ElementState::Pressed => event_loop.exit(),
            _ => {}
        }
    }
    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if Instant::now() >= self.deadline {
            event_loop.exit();
        } else {
            event_loop.set_control_flow(ControlFlow::WaitUntil(self.deadline));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_message_box_follows_the_monitor_scale() {
        let mut raster = Raster::new();
        let message = "Image saved in ~/Pictures: 001.png";
        let (w1, h1) = box_size(&mut raster, message, Tone::Failure, 1.).unwrap();
        let (w2, h2) = box_size(&mut raster, message, Tone::Failure, 2.).unwrap();
        // Twice the pixels on a monitor at 200 %, give or take the rounding of the glyphs.
        assert!(w2.abs_diff(2 * w1) <= 4, "{w1} then {w2}");
        assert!(h2.abs_diff(2 * h1) <= 4, "{h1} then {h2}");
        // The window at 200 % is the 100 % box in logical pixels: the text fits it.
        let frame = draw(&mut raster, message, Tone::Failure, 2., (2 * w1, 2 * h1)).unwrap();
        assert_eq!((frame.width(), frame.height()), (2 * w1, 2 * h1));
        let inked = |frame: &Pixmap| {
            frame
                .pixels()
                .iter()
                .filter(|p| p.red() > 120 && p.red() > p.blue() + 40)
                .count()
        };
        let small = draw(&mut raster, message, Tone::Failure, 1., (w1, h1)).unwrap();
        let (big, little) = (inked(&frame), inked(&small));
        assert!(
            big > little * 3,
            "text drawn larger: {little} then {big} pixels"
        );
    }

    #[test]
    fn a_long_message_breaks_into_lines_and_stays_up_longer() {
        let mut raster = Raster::new();
        let message = "Shotoshot cannot set a shortcut on this desktop. In its keyboard \
                       settings, bind a key to: /home/someone/.local/bin/shotoshot --capture";
        let lines = raster.wrapped_text(message, TEXT_SIZE, LINE);
        assert!(lines.lines().count() >= 2);
        let (width, _) = box_size(&mut raster, &lines, Tone::Failure, 1.).unwrap();
        assert!(f64::from(width) <= LINE + 26., "{width}");
        assert!(duration(message, Tone::Failure) > Duration::from_secs(10));
        assert_eq!(duration("Not saved", Tone::Failure), DURATION);
        assert_eq!(duration(message, Tone::Done), BRIEF);
    }

    #[test]
    fn the_box_sits_at_the_bottom_centre_of_its_monitor() {
        let at = |size| {
            bottom_center(
                PhysicalPosition::new(1920, 0),
                PhysicalSize::new(1280, 800),
                size,
                1.,
            )
        };
        assert_eq!(at((280, 40)), PhysicalPosition::new(2420, 688));
        // Never above or left of the monitor, whatever its size.
        assert_eq!(at((2000, 900)), PhysicalPosition::new(1920, 0));
    }
}
