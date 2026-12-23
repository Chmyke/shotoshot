//! ROLE: Linux platform layer: capture, window, clipboard, files and resident process.
//! OWNER: The `shotoshot` binary on Linux.
#![cfg(target_os = "linux")]
mod clipboard;
mod desktop_shortcut;
mod editor;
mod failure;
mod files;
mod keymap;
mod language;
mod lens;
mod magnifier;
mod monitors;
mod notice;
mod png_io;
mod portal;
mod program;
mod resident;
mod runtime;
mod save_as;
mod screencopy;
mod settings;
mod settings_window;
mod shm_file;
mod shortcut_setup;
mod timing;
mod update;
mod x11;
use shotoshot_ui::Tone;
use std::{error::Error, path::PathBuf, time::Instant};

/// Runs the command line; a failure the user did not ask for (not a cancelled portal
/// dialog) is also shown in a message window, since a shortcut has no terminal.
pub fn run() -> Result<(), Box<dyn Error>> {
    // A file name need not be UTF-8: only the switches are read as text.
    let args: Vec<String> = std::env::args_os()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let result = dispatch(&args);
    if let Err(error) = &result
        && !unattended(&args)
        && !portal::cancelled(error.as_ref())
    {
        let text = failure::text_in(error.as_ref(), shotoshot_text::language());
        notice::report(&format!("Shotoshot: {text}"));
    }
    result
}

/// Whether a process started with `args` speaks to nobody: a child that serves the clipboard
/// or shows a message it was handed, or a diagnostic (`--linux-*`, in English so that its
/// output does not depend on the PC). Its failures only reach the terminal.
fn unattended(args: &[String]) -> bool {
    args.iter().any(|a| {
        a == clipboard::SERVE
            || a == shotoshot_ui::lens_page::FORGET_PAGE
            || a == notice::ARG
            || a == notice::CONFIRMATION
            || a == QUIT
            || a.starts_with("--linux-")
    })
}

/// `shotoshot --quit` stops the resident of this user (installer, launcher action). Silent: the
/// installer reads its status, and nothing running is not a failure.
const QUIT: &str = "--quit";

fn dispatch(args: &[String]) -> Result<(), Box<dyn Error>> {
    // Whatever fails from here on is said in the stored language (the session's when the
    // settings cannot be read: the editor then reports the damage).
    if !unattended(args) {
        language::apply(&settings::load().unwrap_or_default());
    }
    if args.iter().any(|a| a == clipboard::SERVE) {
        return clipboard::serve();
    }
    if let Some(i) = args
        .iter()
        .position(|a| a == shotoshot_ui::lens_page::FORGET_PAGE)
    {
        let page = args.get(i + 1).ok_or("no Google Lens page to forget")?;
        return lens::forget_later(std::path::Path::new(page));
    }
    if args.iter().any(|a| a == QUIT) {
        return resident::quit();
    }
    for (kind, tone) in [
        (notice::ARG, Tone::Failure),
        (notice::CONFIRMATION, Tone::Done),
    ] {
        if let Some(i) = args.iter().position(|a| a == kind) {
            let message = args
                .get(i + 1)
                .ok_or("a message window needs its message")?;
            return notice::show(message, tone);
        }
    }
    if let Some(i) = args.iter().position(|a| a == "--linux-diagnostic") {
        let out = args
            .get(i + 1)
            .map(PathBuf::from)
            .ok_or("--linux-diagnostic needs an output folder")?;
        return diagnostic(&out);
    }
    if args.iter().any(|a| a == "--linux-x11-probe") {
        // Diagnostic of the X11 path only: size and transfer, not content.
        let (image, transfer) = x11::screenshot_by()?;
        println!("x11: {}x{} ({transfer})", image.width, image.height);
        return Ok(());
    }
    if args.iter().any(|a| a == "--linux-magnifier-probe") {
        // Diagnostic in the labwc session: switched on as the menu does, held, then off; the
        // script checks labwc's files byte for byte against its copy.
        return magnifier::probe();
    }
    if args.iter().any(|a| a == "--linux-magnifier-off") {
        // Uninstall: labwc's files without Shotoshot's magnifier.
        return magnifier::forget();
    }
    if let Some(i) = args.iter().position(|a| a == "--linux-setup-probe") {
        // Diagnostic: the window drawn for a moment (its frame saved), then Print Screen
        // bound in the desktop and given back.
        let out = args
            .get(i + 1)
            .map(PathBuf::from)
            .ok_or("--linux-setup-probe needs an output folder")?;
        shortcut_setup::run(Some(out))?;
        return desktop_shortcut::probe();
    }
    if args.iter().any(|a| a == "--linux-shortcut-off") {
        // Uninstall: the desktop's own shortcuts as they were.
        return desktop_shortcut::restore();
    }
    if args.iter().any(|a| a == "--linux-shortcut-keep") {
        // Update over a version that never asked: no window, the key stays as it is.
        return desktop_shortcut::keep();
    }
    if args.iter().any(|a| a == shortcut_setup::ARG) {
        return shortcut_setup::run(None);
    }
    if args.iter().any(|a| a == "--instant") {
        return instant();
    }
    if args.iter().any(|a| a == settings_window::ARG) {
        return settings_window::run(None);
    }
    if let Some(i) = args.iter().position(|a| a == settings_window::PROBE) {
        // Diagnostic: the window in a throwaway configuration changes two rows itself.
        let out = args
            .get(i + 1)
            .map(PathBuf::from)
            .ok_or("--linux-settings-probe needs an output folder")?;
        return settings_window::run(Some(out));
    }
    settings::migrate_former_name();
    // A first argument that is not a switch is a document: what the desktop passes when a
    // `.shoto` file is opened. It is edited in this process, resident or not.
    if let Some(path) = std::env::args_os()
        .nth(1)
        .filter(|a| !a.to_string_lossy().starts_with("--"))
    {
        let probe = args.iter().any(|a| a == editor::PROBE);
        return editor::open(std::path::Path::new(&path), probe);
    }
    // `shotoshot` starts the resident; with one already running, or with `--capture`
    // (the command to bind to a desktop shortcut), it captures now.
    if !args.iter().any(|a| a == "--capture") && resident::run()? {
        return Ok(());
    }
    // The fonts load while the compositor takes the screenshot.
    let fonts = shotoshot_raster::Loading::start();
    editor::run(capture()?, fonts, None)
}

/// Saves the whole desktop as the next "NNN.png" on the Desktop, without editing, and says
/// so with the file's name, as Windows does (blind test of 2026-11-05: "did it work?").
fn instant() -> Result<(), Box<dyn Error>> {
    let image = capture()?;
    let folder = editor::user_dir("XDG_DESKTOP_DIR", "Desktop");
    let path = files::save_numbered(&png_io::encode(&image)?, &folder, false)?;
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let saved =
        shotoshot_text::Text::with(shotoshot_text::Key::NoticeInstantSaved, &[("name", &name)]);
    notice::confirm(saved.as_str());
    Ok(())
}

/// Scripted end-to-end check on a real desktop: every step writes evidence into `out`, and
/// each stage is timed against its budget (`timing`), so that a Linux gain or loss is proven.
fn diagnostic(out: &std::path::Path) -> Result<(), Box<dyn Error>> {
    std::fs::create_dir_all(out)?;
    let mut timings = timing::Timings::new();
    let fonts = shotoshot_raster::Loading::start();
    let started = Instant::now();
    let (image, source) = capture_by()?;
    let budget = match source {
        Source::Screencopy => timing::CAPTURE_DIRECT,
        _ => timing::CAPTURE,
    };
    timings.record(budget, started.elapsed());
    println!(
        "capture: {}x{} ({})",
        image.width,
        image.height,
        source.name()
    );
    // The full-screen capture is the stable measure of a PNG written and read back.
    let file = out.join("capture.png");
    let started = Instant::now();
    png_io::save(&image, &file)?;
    timings.record(timing::ENCODE, started.elapsed());
    let started = Instant::now();
    let reloaded = png_io::load(&file)?;
    timings.record(timing::DECODE, started.elapsed());
    if reloaded.pixels != image.pixels {
        return Err("the saved capture does not read back pixel for pixel".into());
    }
    editor::run(image, fonts, Some((out.to_path_buf(), timings)))?;
    // Both message windows must open on the real desktop too, from their own process.
    for (kind, message) in [
        (notice::ARG, "Shotoshot diagnostic: message window"),
        (
            notice::CONFIRMATION,
            shotoshot_text::tr(shotoshot_text::Key::NoticeSavedEditable),
        ),
    ] {
        let status = notice::spawn(kind, message)?.wait()?;
        if !status.success() {
            return Err(format!("message window {kind} failed: {status}").into());
        }
    }
    println!("notice: failure and confirmation shown");
    // The Settings window, in a configuration of its own: the user's stays untouched.
    settings_window::diagnostic_step(out)
}

/// The whole desktop.
fn capture() -> Result<shotoshot_ui::Image, Box<dyn Error>> {
    capture_by().map(|(image, _)| image)
}

/// How the desktop was captured.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Source {
    X11,
    Screencopy,
    Portal,
}
impl Source {
    fn name(self) -> &'static str {
        match self {
            Self::X11 => "x11",
            Self::Screencopy => "screencopy",
            Self::Portal => "portal",
        }
    }
}

/// The whole desktop and how it was taken. X11 sessions capture the root window directly and
/// fall back to the portal (desktops with one). Wayland compositors that copy their outputs
/// for clients (wlroots) are asked directly, the others through the portal; never X11, which
/// XWayland would show black.
fn capture_by() -> Result<(shotoshot_ui::Image, Source), Box<dyn Error>> {
    let x11_session = std::env::var("XDG_SESSION_TYPE").is_ok_and(|t| t == "x11")
        || (std::env::var_os("WAYLAND_DISPLAY").is_none() && std::env::var_os("DISPLAY").is_some());
    let portal = || portal::screenshot().map(|image| (image, Source::Portal));
    if x11_session {
        x11::screenshot()
            .map(|image| (image, Source::X11))
            .or_else(|error| portal().map_err(|_| error))
    } else {
        screencopy::screenshot()
            .map(|image| (image, Source::Screencopy))
            .or_else(|_| portal())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_children_and_diagnostics_are_unattended() {
        let args = |list: &[&str]| -> Vec<String> {
            std::iter::once("shotoshot")
                .chain(list.iter().copied())
                .map(str::to_owned)
                .collect()
        };
        for attended in [
            &[][..],
            &["--capture"],
            &["--instant"],
            &["--settings"],
            &["/home/me/a.shoto"],
        ] {
            assert!(!unattended(&args(attended)), "{attended:?}");
        }
        for silent in [
            &[clipboard::SERVE][..],
            &[
                shotoshot_ui::lens_page::FORGET_PAGE,
                "/run/user/1/shotoshot-lens/lens-1-2.html",
            ],
            &[notice::ARG, "message"],
            &[notice::CONFIRMATION, "message"],
            &["--linux-diagnostic", "/tmp/out"],
            &["--linux-x11-probe"],
            &[QUIT],
            &["--linux-settings-probe", "/tmp/out"],
            &["/home/me/a.shoto", editor::PROBE],
        ] {
            assert!(unattended(&args(silent)), "{silent:?}");
        }
    }
}
