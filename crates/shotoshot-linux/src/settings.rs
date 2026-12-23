//! ROLE: Linux storage of the settings file shared with Windows (`shotoshot_core::settings`),
//! at `$XDG_CONFIG_HOME/shotoshot/settings.txt` (default `~/.config`).
//! INVARIANTS: Writers hold an exclusive lock on `settings.lock` in the same folder; a
//! damaged file is reported and never overwritten.
use shotoshot_core::settings::{Settings, rename};
use shotoshot_text::LanguageChoice;
use std::path::{Path, PathBuf};

pub(crate) fn folder() -> PathBuf {
    config_home().join("shotoshot")
}
pub(crate) fn config_home() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            std::env::var_os("HOME")
                .map_or_else(|| PathBuf::from("."), PathBuf::from)
                .join(".config")
        })
}

/// One-time move of `~/.config/shotshot`, the folder of the former product name (renamed
/// on 2026-09-28). DELETE: once no pre-0.2.0 install remains.
pub fn migrate_former_name() {
    let _ = shotoshot_core::rename_migration::move_data_folder(
        &config_home().join("shotshot"),
        &folder(),
    );
}

pub fn load() -> Result<Settings, String> {
    load_in(&folder())
}
pub(crate) fn load_in(folder: &Path) -> Result<Settings, String> {
    Settings::load_from(&folder.join("settings.txt"))
}

/// The interface size chosen in Settings, as a factor; the usual one when the file is damaged.
pub(crate) fn interface_size() -> f64 {
    factor(&load().unwrap_or_default())
}
/// `size` (logical pixels) at the interface size `factor`, reduced when the window would not
/// fit `monitor`: a control out of the screen could not bring the usual size back.
pub(crate) fn window_size(
    (width, height): (f64, f64),
    factor: f64,
    monitor: Option<winit::monitor::MonitorHandle>,
) -> winit::dpi::LogicalSize<f64> {
    let room = monitor.map(|m| {
        let size = m.size().to_logical::<f64>(m.scale_factor());
        (size.width, size.height)
    });
    let factor = fitting((width, height), factor, room);
    winit::dpi::LogicalSize::new(width * factor, height * factor)
}
/// Brings a window about to take `size` back on its screen: growing, it would push its right
/// and bottom edges out. Wayland places windows itself and tells nothing: left alone.
pub(crate) fn keep_on_screen(window: &winit::window::Window, size: winit::dpi::LogicalSize<f64>) {
    let (Ok(at), Some(monitor)) = (window.outer_position(), window.current_monitor()) else {
        return;
    };
    let size = size.to_physical::<i32>(window.scale_factor());
    let (origin, room) = (monitor.position(), monitor.size());
    let place = |at: i32, size: i32, origin: i32, room: u32| {
        at.min(origin + room as i32 - size - EDGE).max(origin)
    };
    let x = place(at.x, size.width, origin.x, room.width);
    let y = place(at.y, size.height, origin.y, room.height);
    if (x, y) != (at.x, at.y) {
        window.set_outer_position(winit::dpi::PhysicalPosition::new(x, y));
    }
}
/// Pixels left at the right and bottom of a window brought back, for its frame.
const EDGE: i32 = 24;
/// `factor`, or the largest one from 1 up that leaves the window in 94 % of `room`.
fn fitting((width, height): (f64, f64), factor: f64, room: Option<(f64, f64)>) -> f64 {
    let most = room.map_or(f64::MAX, |(w, h)| (w / width).min(h / height) * 0.94);
    factor.min(most.max(1.))
}
pub(crate) fn factor(settings: &Settings) -> f64 {
    f64::from(settings.interface_scale) / 100.
}

/// Stores the editor's stroke width, eraser size and custom colour when given, keeping
/// every other preference as stored.
pub fn save_editor(
    width: Option<u32>,
    eraser: Option<u32>,
    color: Option<[u8; 3]>,
) -> Result<(), String> {
    save_editor_in(&folder(), width, eraser, color)
}
fn save_editor_in(
    folder: &Path,
    width: Option<u32>,
    eraser: Option<u32>,
    color: Option<[u8; 3]>,
) -> Result<(), String> {
    if width.is_none() && eraser.is_none() && color.is_none() {
        return Ok(());
    }
    std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    let lock = std::fs::File::create(folder.join("settings.lock")).map_err(|e| e.to_string())?;
    lock.lock().map_err(|e| e.to_string())?;
    let path = folder.join("settings.txt");
    Settings::save_editor_to(&path, color, width, eraser, None, rename)
}

/// Remembers the folder of the last save and whether it was an editable document, as Windows
/// does, keeping every other preference. Linux writes only PNG images: the image format
/// stored is PNG.
pub fn save_destination(saved_in: &Path, editable: bool) -> Result<(), String> {
    save_destination_in(&folder(), saved_in, editable)
}
fn save_destination_in(folder: &Path, saved_in: &Path, editable: bool) -> Result<(), String> {
    std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    let lock = std::fs::File::create(folder.join("settings.lock")).map_err(|e| e.to_string())?;
    lock.lock().map_err(|e| e.to_string())?;
    let destination = shotoshot_core::settings::Destination {
        folder: saved_in,
        format: shotoshot_core::settings::SaveFormat::Png,
        editable,
    };
    Settings::save_editor_to(
        &folder.join("settings.txt"),
        None,
        None,
        None,
        Some(destination),
        rename,
    )
}

/// Records that the user has resized with the wheel, keeping every other preference.
pub fn save_wheel_learned() -> Result<(), String> {
    save_wheel_learned_in(&folder())
}
fn save_wheel_learned_in(folder: &Path) -> Result<(), String> {
    std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    let lock = std::fs::File::create(folder.join("settings.lock")).map_err(|e| e.to_string())?;
    lock.lock().map_err(|e| e.to_string())?;
    Settings::save_wheel_learned_to(&folder.join("settings.txt"), rename)
}

/// Remembers whether the mini toolbar was left unfolded, keeping every other preference.
pub fn save_toolbar_unfolded(unfolded: bool) -> Result<(), String> {
    let folder = folder();
    std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
    let lock = std::fs::File::create(folder.join("settings.lock")).map_err(|e| e.to_string())?;
    lock.lock().map_err(|e| e.to_string())?;
    Settings::save_toolbar_unfolded_to(&folder.join("settings.txt"), unfolded, rename)
}

/// Changes the stored preferences with `change` under the lock, keeping every other one as
/// stored: what the Settings window does.
pub(crate) fn update_in(folder: &Path, change: impl FnOnce(&mut Settings)) -> Result<(), String> {
    std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    let lock = std::fs::File::create(folder.join("settings.lock")).map_err(|e| e.to_string())?;
    lock.lock().map_err(|e| e.to_string())?;
    let path = folder.join("settings.txt");
    let mut settings = Settings::load_from(&path)?;
    change(&mut settings);
    settings.save_to(&path, None, None, rename)
}

/// Stores the interface language chosen in the menu, keeping every other preference as stored.
pub fn save_language(choice: LanguageChoice) -> Result<(), String> {
    save_language_in(&folder(), choice)
}
fn save_language_in(folder: &Path, choice: LanguageChoice) -> Result<(), String> {
    std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    let lock = std::fs::File::create(folder.join("settings.lock")).map_err(|e| e.to_string())?;
    lock.lock().map_err(|e| e.to_string())?;
    let path = folder.join("settings.txt");
    let mut settings = Settings::load_from(&path)?;
    settings.language = choice;
    settings.save_to(&path, None, None, rename)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editor_preferences_persist_separately_and_a_damaged_file_is_kept() {
        let folder =
            std::env::temp_dir().join(format!("shotoshot-settings-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        assert_eq!(load_in(&folder).unwrap(), Settings::default());
        save_editor_in(&folder, Some(7), None, None).unwrap();
        save_editor_in(&folder, None, Some(40), None).unwrap();
        save_editor_in(&folder, None, None, Some([12, 34, 56])).unwrap();
        let stored = load_in(&folder).unwrap();
        assert_eq!(
            (
                stored.capture_stroke_width,
                stored.capture_eraser_size,
                stored.last_custom_color
            ),
            (7, 40, [12, 34, 56])
        );
        let path = folder.join("settings.txt");
        std::fs::write(&path, "damaged settings").unwrap();
        assert!(load_in(&folder).is_err());
        assert!(save_editor_in(&folder, Some(9), None, None).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "damaged settings");
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn the_language_persists_with_the_other_preferences_and_a_damaged_file_is_kept() {
        use shotoshot_text::Language;
        let folder =
            std::env::temp_dir().join(format!("shotoshot-language-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        save_editor_in(&folder, Some(7), None, None).unwrap();
        save_language_in(&folder, LanguageChoice::Fixed(Language::Ja)).unwrap();
        let stored = load_in(&folder).unwrap();
        assert_eq!(stored.language, LanguageChoice::Fixed(Language::Ja));
        assert_eq!(stored.capture_stroke_width, 7);
        save_language_in(&folder, LanguageChoice::Auto).unwrap();
        assert_eq!(load_in(&folder).unwrap().language, LanguageChoice::Auto);
        let path = folder.join("settings.txt");
        std::fs::write(&path, "damaged settings").unwrap();
        assert!(save_language_in(&folder, LanguageChoice::Fixed(Language::De)).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "damaged settings");
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_window_at_a_large_interface_size_stays_on_its_screen() {
        let window = (960., 470.);
        assert_eq!(fitting(window, 1.5, None), 1.5);
        assert_eq!(fitting(window, 1.5, Some((1920., 1080.))), 1.5);
        let reduced = fitting(window, 2., Some((1280., 800.)));
        assert!(reduced > 1.2 && 960. * reduced < 1280.);
        // Never under its usual size, whatever the screen.
        assert_eq!(fitting(window, 2., Some((800., 600.))), 1.);
    }

    #[test]
    fn the_last_save_folder_persists_with_the_other_preferences() {
        let folder =
            std::env::temp_dir().join(format!("shotoshot-destination-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        save_editor_in(&folder, Some(7), None, None).unwrap();
        save_destination_in(&folder, Path::new("/home/ana/Shots"), true).unwrap();
        let stored = load_in(&folder).unwrap();
        assert_eq!(stored.folder, PathBuf::from("/home/ana/Shots"));
        assert!(stored.save_editable, "Ctrl+S writes a document again");
        assert_eq!(stored.capture_stroke_width, 7);
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
