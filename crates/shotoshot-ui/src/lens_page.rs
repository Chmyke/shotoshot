//! ROLE: The local page that hands a capture to Google Lens, shared by Windows and Linux: the
//! browser sends the image itself, as Chrome's own Lens form does (`lens_form.ts`). Google binds
//! a visual search to the client that uploaded it, so a search uploaded by Shotoshot and opened
//! in the browser showed "Expired visual search" (2026-10-14). Shotoshot itself makes no network
//! request; the page lives a minute in a folder of its own, then is deleted.
//! INVARIANTS: Nothing here touches the network or the screen. Each platform writes the page,
//! opens it in the browser on the user's click only (law 4) and deletes it after
//! `PAGE_LIFETIME`.
//! PITFALL: Google refuses the form from another site's origin (HTTP 403), and a local server is
//! one; a page opened from a file posts with the origin `null`, which it accepts.
use shotoshot_text::{Key, Language, tr_in};
use std::path::Path;
use std::time::{Duration, SystemTime};

/// Followed by `&hl=` and the language of Google's page.
pub const FORM_ACTION: &str = "https://lens.google.com/v3/upload?ep=cntpubb";
const PAGE_PREFIX: &str = "lens-";
const PAGE_EXTENSION: &str = "html";
/// The program started with this switch and a page waits `PAGE_LIFETIME`, then deletes it.
pub const FORGET_PAGE: &str = "--forget-lens-page";
/// Long enough for a browser started cold to read the page.
pub const PAGE_LIFETIME: Duration = Duration::from_secs(60);
/// Google Lens refuses larger images.
pub const MAX_PNG: usize = 20 * 1024 * 1024;

pub fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, &b)| n | u32::from(b) << (16 - 8 * i));
        for i in 0..4 {
            out.push(if i <= chunk.len() {
                ALPHABET[(n >> (18 - 6 * i) & 63) as usize] as char
            } else {
                '='
            });
        }
    }
    out
}

/// `text` as HTML character data or attribute value.
pub fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Google's name for `language` in `hl`: its Chinese codes name the region, not the script.
fn google_hl(language: Language) -> &'static str {
    match language {
        Language::ZhHans => "zh-CN",
        Language::ZhHant => "zh-TW",
        _ => language.tag(),
    }
}

/// A page that hands `png` to Google Lens as soon as it opens, with the fields of Chrome's form;
/// what it says while it sends, and Google's page after it, are in `language`.
pub fn page_in(png: &[u8], start_ms: u128, language: Language) -> String {
    let hl = google_hl(language);
    let action = format!("{FORM_ACTION}&hl={hl}&st={start_ms}").replace('&', "&amp;");
    let image = base64(png);
    let tag = language.tag();
    let sending = escape(tr_in(language, Key::LensSending));
    let needs_script = escape(tr_in(language, Key::LensNeedsScript));
    format!(
        r#"<!doctype html>
<html lang="{tag}"><meta charset="utf-8"><title>Google Lens</title>
<body style="background:#202124;color:#e8eaed;font:15px 'Segoe UI',sans-serif;margin:40px">
<p>{sending}</p>
<noscript><p>{needs_script}</p></noscript>
<form id="lens" method="post" enctype="multipart/form-data" action="{action}">
<input id="image" type="file" name="encoded_image" accept="image/png" hidden>
</form>
<script>
const text = atob("{image}");
const bytes = new Uint8Array(text.length);
for (let i = 0; i < text.length; i++) bytes[i] = text.charCodeAt(i);
const files = new DataTransfer();
files.items.add(new File([bytes], "capture.png", {{ type: "image/png" }}));
document.getElementById("image").files = files.files;
document.getElementById("lens").submit();
</script>
"#
    )
}

/// The file name of a page written by process `process` at `nanos` since the epoch.
pub fn page_name(process: u32, nanos: u128) -> String {
    format!("{PAGE_PREFIX}{process}-{nanos}.{PAGE_EXTENSION}")
}

pub fn is_page(path: &Path) -> bool {
    path.extension().is_some_and(|e| e == PAGE_EXTENSION)
        && path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with(PAGE_PREFIX))
}

/// Deletes the pages older than their lifetime that a forgetter could not remove (shutdown,
/// failed start). Anything else in `folder` is left alone.
pub fn forget_stale(folder: &Path, now: SystemTime) {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };
    for path in entries.flatten().map(|e| e.path()) {
        let expired = std::fs::metadata(&path)
            .and_then(|m| m.modified())
            .is_ok_and(|t| now.duration_since(t).unwrap_or_default() >= PAGE_LIFETIME);
        if is_page(&path) && expired {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// `--forget-lens-page <page>`: once the browser has had time to read it, deletes `page`, which
/// must be a page in `folder`; any other file is refused untouched.
pub fn forget_later(page: &Path, folder: &Path) -> Result<(), String> {
    if !is_page(page) || page.parent() != Some(folder) {
        return Err("Not a Google Lens page".to_owned());
    }
    std::thread::sleep(PAGE_LIFETIME);
    match std::fs::remove_file(page) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.to_string()),
        _ => Ok(()),
    }
}

/// The base64 text a page carries, decoded (tests of each platform).
pub fn decode_base64(text: &str) -> Vec<u8> {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let digits: Vec<u32> = text
        .bytes()
        .filter(|&b| b != b'=')
        .map(|b| ALPHABET.iter().position(|&a| a == b).unwrap() as u32)
        .collect();
    let mut out = Vec::new();
    for group in digits.chunks(4) {
        let n = group
            .iter()
            .enumerate()
            .fold(0, |n, (i, &d)| n | d << (18 - 6 * i));
        for i in 0..group.len() - 1 {
            out.push((n >> (16 - 8 * i)) as u8);
        }
    }
    out
}

/// The PNG a page carries (tests of each platform).
pub fn carried_png(html: &str) -> Option<String> {
    let start = html.find("atob(\"")? + 6;
    let end = start + html[start..].find('"')?;
    Some(html[start..end].to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn base64_matches_the_standard_alphabet_and_padding() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
        let all: Vec<u8> = (0..=255).collect();
        assert_eq!(decode_base64(&base64(&all)), all);
    }
    #[test]
    fn page_posts_the_png_with_the_fields_of_chromes_lens_form() {
        let png = [0x89, b'P', b'N', b'G', 0, 255, 13, 10];
        let html = page_in(&png, 1234, Language::En);
        assert!(html.contains(
            r#"action="https://lens.google.com/v3/upload?ep=cntpubb&amp;hl=en&amp;st=1234""#
        ));
        assert!(html.contains(r#"method="post" enctype="multipart/form-data""#));
        assert!(html.contains(r#"name="encoded_image""#));
        assert_eq!(decode_base64(&carried_png(&html).unwrap()), png);
        assert!(html.contains(".submit()"));
    }
    #[test]
    fn lens_page_declares_the_language() {
        for language in Language::ALL {
            let html = page_in(b"png", 1, language);
            assert!(
                html.contains(&format!(r#"<html lang="{}">"#, language.tag())),
                "{}",
                language.tag()
            );
            for key in [Key::LensSending, Key::LensNeedsScript] {
                assert!(html.contains(&escape(tr_in(language, key))), "{}", key.id());
            }
        }
        let english = page_in(b"png", 1, Language::En);
        assert!(english.contains("<p>Sending the capture to Google Lens...</p>"));
        assert_eq!(escape(r#"a<b>&"c""#), "a&lt;b&gt;&amp;&quot;c&quot;");
    }
    #[test]
    fn google_page_opens_in_the_chosen_language() {
        for (language, hl) in [
            (Language::Fr, "fr"),
            (Language::PtBr, "pt-BR"),
            (Language::ZhHans, "zh-CN"),
            (Language::ZhHant, "zh-TW"),
        ] {
            let html = page_in(b"png", 7, language);
            assert!(
                html.contains(&format!("?ep=cntpubb&amp;hl={hl}&amp;st=7\"")),
                "{}",
                language.tag()
            );
        }
    }
    #[test]
    fn stale_pages_are_deleted_and_nothing_else() {
        let folder = std::env::temp_dir().join(format!("shotoshot-lens-ui-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let page = folder.join(page_name(1, 2));
        let other = folder.join("notes.html");
        std::fs::write(&page, "x").unwrap();
        std::fs::write(&other, "x").unwrap();
        forget_stale(&folder, SystemTime::now());
        assert!(
            page.exists(),
            "a fresh page is still being read by the browser"
        );
        forget_stale(&folder, SystemTime::now() + PAGE_LIFETIME);
        assert!(!page.exists());
        assert!(other.exists());
        std::fs::remove_dir_all(&folder).unwrap();
    }
    #[test]
    fn the_forgetter_refuses_any_file_but_a_lens_page_of_its_folder() {
        let folder = std::env::temp_dir().join("Shotoshot");
        for path in [
            folder.join("settings.txt"),
            std::env::temp_dir().join("lens-1-2.html"),
            PathBuf::from("/etc/lens-1-2.html"),
        ] {
            assert!(forget_later(&path, &folder).is_err(), "{}", path.display());
        }
        assert!(is_page(&folder.join(page_name(3, 4))));
    }
}
