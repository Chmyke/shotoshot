//! ROLE: Linux side of the interface language: the locale of the session, and the application
//! of the stored choice when a process starts.
//! INVARIANTS: Reads four environment variables and nothing else (law 2).
use shotoshot_core::settings::Settings;
use shotoshot_text::{Language, set_language};

/// The first non-empty of `LC_ALL`, `LC_MESSAGES` and `LANG`, in the order POSIX gives them
/// precedence for message catalogs.
fn pick(lc_all: Option<&str>, lc_messages: Option<&str>, lang: Option<&str>) -> String {
    [lc_all, lc_messages, lang]
        .into_iter()
        .flatten()
        .find(|value| !value.is_empty())
        .unwrap_or_default()
        .to_owned()
}

/// The first entry of GNU's `LANGUAGE` priority list (`fr:de_DE:en`) that is a language of
/// Shotoshot, else `locale`. As gettext does, the list is ignored under the C locale.
fn preferred(language: Option<&str>, locale: String) -> String {
    let base = locale.split(['.', '@']).next().unwrap_or("");
    if matches!(base, "" | "C" | "POSIX") {
        return locale;
    }
    let known = |entry: &&str| {
        Language::from_system(entry) != Language::En
            || entry.split(['_', '-', '.', '@']).next() == Some("en")
    };
    language
        .unwrap_or_default()
        .split(':')
        .find(known)
        .map_or(locale, str::to_owned)
}

/// The locale name of the session (`fr_FR.UTF-8`), or an empty string when none is set.
pub fn system_tag() -> String {
    let read = |name| std::env::var(name).ok();
    let locale = pick(
        read("LC_ALL").as_deref(),
        read("LC_MESSAGES").as_deref(),
        read("LANG").as_deref(),
    );
    preferred(read("LANGUAGE").as_deref(), locale)
}

/// Makes the language of `settings` (or the session's, for the automatic choice) the language
/// of this process. Called once, right after the settings are loaded.
pub fn apply(settings: &Settings) {
    set_language(settings.language.resolve(&system_tag()));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefers_lc_all_then_lc_messages_then_lang() {
        assert_eq!(pick(Some("de_DE"), Some("fr_FR"), Some("it_IT")), "de_DE");
        assert_eq!(pick(Some(""), Some("fr_FR"), Some("it_IT")), "fr_FR");
        assert_eq!(pick(None, Some("fr_FR"), Some("it_IT")), "fr_FR");
        assert_eq!(pick(None, Some(""), Some("it_IT")), "it_IT");
        assert_eq!(pick(None, None, Some("it_IT")), "it_IT");
        assert_eq!(pick(None, None, None), "");
        assert_eq!(pick(Some(""), Some(""), Some("")), "");
    }

    #[test]
    fn the_language_list_comes_first_unless_the_locale_is_c() {
        let fr = || "fr_FR.UTF-8".to_owned();
        assert_eq!(preferred(Some("de_DE:fr"), fr()), "de_DE");
        // Entries Shotoshot does not speak are skipped; English is one it does.
        assert_eq!(preferred(Some("eo:pt_BR:fr"), fr()), "pt_BR");
        assert_eq!(preferred(Some("eo:en_GB"), fr()), "en_GB");
        assert_eq!(preferred(Some("eo:"), fr()), "fr_FR.UTF-8");
        assert_eq!(preferred(Some(""), fr()), "fr_FR.UTF-8");
        assert_eq!(preferred(None, fr()), "fr_FR.UTF-8");
        for c in ["C", "C.UTF-8", "POSIX", ""] {
            assert_eq!(preferred(Some("de"), c.to_owned()), c);
        }
    }

    #[test]
    fn a_picked_locale_selects_its_language() {
        let tag = pick(None, None, Some("pl_PL.UTF-8"));
        assert_eq!(Language::from_system(&tag), Language::Pl);
        assert_eq!(Language::from_system(&pick(None, None, None)), Language::En);
    }
}
