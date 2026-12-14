//! ROLE: Message window for what happens outside the editor: failures (capture refused,
//! instant capture) and the confirmation of an action that closed it.
//! Linux desktops may lack a notification service (Raspberry Pi OS has none), so Shotoshot
//! shows its own, as Windows does.
//! OWNER: `lib::run` on error, the editor after a save. Closes after its delay, a click or
//! a key.
use crate::editor::{named, present};
use shotoshot_core::{Point, Rect};
use shotoshot_raster::{Loading, Raster, present::Presenter};
use shotoshot_ui::{draw_notice, notice_size};
use std::{
    error::Error,
    rc::Rc,
    time::{Duration, Instant},
};
use tiny_skia::{Color, Pixmap};
use winit::{
    application::ApplicationHandler,
    dpi::LogicalSize,
    event::{ElementState, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
    window::{Window, WindowId},
};

/// How long a failure stays up unless dismissed.
pub const DURATION: Duration = Duration::from_secs(6);
/// How long a confirmation stays up: read at a glance, as on Windows.
pub const BRIEF: Duration = Duration::from_secs(2);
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
/// A failure in its window, falling back to the desktop's notifications, then to the terminal,
/// when no process can start.
pub fn report(message: &str) {
    if let Err(error) = spawn(ARG, message)
        && !notify(message, DURATION)
    {
        eprintln!("{message} (message window unavailable: {error})");
    }
}
/// A confirmation in its window. The action it confirms is done either way.
pub fn confirm(message: &str) {
    if let Err(error) = spawn(CONFIRMATION, message)
        && !notify(message, BRIEF)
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
    message: String,
    /// The box at 100 %, which sizes the window in logical pixels.
    logical: (u32, u32),
    /// The box drawn for the window's scale, and that scale.
    frame: Option<(f64, Pixmap)>,
    deadline: Instant,
    window: Option<Rc<Window>>,
    surface: Option<softbuffer::Surface<Rc<Window>, Rc<Window>>>,
    presenter: Presenter,
    error: Option<Box<dyn Error>>,
}

/// Shows `message` for `duration` in its window, or through the desktop's notifications when
/// the window cannot open.
pub fn show(message: &str, duration: Duration) -> Result<(), Box<dyn Error>> {
    window(message, duration).or_else(|error| {
        if notify(message, duration) {
            Ok(())
        } else {
            Err(error)
        }
    })
}

fn window(message: &str, duration: Duration) -> Result<(), Box<dyn Error>> {
    // The fonts load while the event loop connects to the compositor.
    let fonts = Loading::start();
    let event_loop = EventLoop::new()?;
    let (mut raster, _) = fonts.wait();
    // Sized at 100 % before any window exists; drawn at the window's scale once it does.
    let logical = box_size(&mut raster, message, 1.)?;
    let mut notice = Notice {
        raster,
        message: message.to_owned(),
        logical,
        frame: None,
        deadline: Instant::now() + duration,
        window: None,
        surface: None,
        presenter: Presenter::new(),
        error: None,
    };
    event_loop.run_app(&mut notice)?;
    notice.error.map_or(Ok(()), Err)
}

/// The message box's size in pixels at `scale`, as the text needs it.
fn box_size(raster: &mut Raster, message: &str, scale: f64) -> Result<(u32, u32), Box<dyn Error>> {
    let mut scratch = Pixmap::new(1, 1).ok_or("no pixmap")?;
    let size = notice_size(&mut raster.canvas(&mut scratch), message, scale).map_err(|e| e.0)?;
    Ok((size.x.ceil() as u32, size.y.ceil() as u32))
}

/// The message box at `scale`, filling `size` (the window's pixels).
fn draw(
    raster: &mut Raster,
    message: &str,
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
    draw_notice(&mut raster.canvas(&mut frame), bounds, message, scale).map_err(|e| e.0)?;
    Ok(frame)
}

impl Notice {
    fn paint(&mut self) -> Result<(), Box<dyn Error>> {
        let (Some(window), Some(surface)) = (&self.window, &mut self.surface) else {
            return Ok(());
        };
        let scale = window.scale_factor();
        let size = window.inner_size();
        let size = (size.width, size.height);
        let stale = self
            .frame
            .as_ref()
            .is_none_or(|(at, frame)| *at != scale || (frame.width(), frame.height()) != size);
        if stale {
            let frame = draw(&mut self.raster, &self.message, scale, size)?;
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
        let attributes = named(
            Window::default_attributes()
                .with_title("Shotoshot")
                .with_decorations(false)
                .with_resizable(false)
                .with_inner_size(LogicalSize::new(width, height)),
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
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                event_loop.exit()
            }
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
        let (w1, h1) = box_size(&mut raster, message, 1.).unwrap();
        let (w2, h2) = box_size(&mut raster, message, 2.).unwrap();
        // Twice the pixels on a monitor at 200 %, give or take the rounding of the glyphs.
        assert!(w2.abs_diff(2 * w1) <= 4, "{w1} then {w2}");
        assert!(h2.abs_diff(2 * h1) <= 4, "{h1} then {h2}");
        // The window at 200 % is the 100 % box in logical pixels: the text fits it.
        let frame = draw(&mut raster, message, 2., (2 * w1, 2 * h1)).unwrap();
        assert_eq!((frame.width(), frame.height()), (2 * w1, 2 * h1));
        let inked = |frame: &Pixmap| {
            frame
                .pixels()
                .iter()
                .filter(|p| p.red() > 120 && p.red() > p.blue() + 40)
                .count()
        };
        let small = draw(&mut raster, message, 1., (w1, h1)).unwrap();
        let (big, little) = (inked(&frame), inked(&small));
        assert!(
            big > little * 3,
            "text drawn larger: {little} then {big} pixels"
        );
    }
}
