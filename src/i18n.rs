//! Linux adapter: resolves the GSettings language choice to a core `Lang`.
//! Translations live in `regenschirm_core::i18n` (embedded from `po/*.po`).
//!
//! The selected language is process-global state in core (`set_lang`), read by
//! `tr`/`tr_fmt` and all core viewmodels, so `init` must run before worker
//! threads and GTK start.

use regenschirm_core::i18n::{Lang, set_lang};

/// Must run once at startup, before any threads are spawned.
pub fn init(language: &str) {
    let resolved = match language {
        "system" | "" => system_lang(),
        other => Lang::from_code(other),
    };
    set_lang(resolved);
}

/// Resolved language code (e.g. for Nominatim and the shell widget config).
pub fn lang_code(s: &crate::settings::Settings) -> &'static str {
    resolved_lang(s).code()
}

/// Current language choice from GSettings, falling back to the system locale for
/// `system`/empty values. Used when settings change after startup.
pub fn resolved_lang(s: &crate::settings::Settings) -> Lang {
    match s.string("language").as_str() {
        "system" | "" => system_lang(),
        other => Lang::from_code(other),
    }
}

fn is_c_locale(l: &str) -> bool {
    matches!(l, "C" | "POSIX") || l.starts_with("C.")
}

fn first_locale(language: Option<&str>, vars: [Option<&str>; 3]) -> Option<String> {
    let posix = vars.into_iter().flatten().find(|l| !l.is_empty());
    // GNU gettext evaluates LANGUAGE first unless the POSIX locale is C/POSIX.
    if !posix.is_some_and(is_c_locale) {
        if let Some(first) = language.and_then(|l| l.split(':').find(|s| !s.is_empty())) {
            return Some(first.to_string());
        }
    }
    posix.map(|l| l.to_string())
}

fn system_lang() -> Lang {
    let language = std::env::var("LANGUAGE").ok();
    let vars = ["LC_ALL", "LC_MESSAGES", "LANG"].map(|k| std::env::var(k).ok());
    match first_locale(language.as_deref(), vars.each_ref().map(|v| v.as_deref())) {
        Some(loc) => Lang::from_code(&loc),
        None => Lang::En,
    }
}


/// Translate a message id using the process-global language set by `init`.
pub fn tr(msgid: &str) -> String {
    regenschirm_core::i18n::tr(msgid)
}

/// Translate then substitute `{name}` placeholders.
pub fn tr_fmt(msgid: &str, args: &[(&str, &str)]) -> String {
    regenschirm_core::i18n::tr_fmt(msgid, args)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locale_precedence() {
        let code = |loc: Option<String>| loc.map(|l| Lang::from_code(&l).code().to_string());
        assert_eq!(
            code(first_locale(
                None,
                [
                    Some("en_US.UTF-8"),
                    Some("en_US.UTF-8"),
                    Some("de_DE.UTF-8")
                ]
            )),
            Some("en".into())
        );
        assert_eq!(
            code(first_locale(
                None,
                [None, Some("de_DE.UTF-8"), Some("de_DE.UTF-8")]
            )),
            Some("de".into())
        );
        assert_eq!(
            code(first_locale(None, [None, None, Some("fr_FR.UTF-8")])),
            Some("fr".into())
        );
        assert_eq!(
            code(first_locale(None, [None, None, Some("pl_PL.UTF-8")])),
            Some("pl".into())
        );
        assert_eq!(
            code(first_locale(None, [None, None, Some("no_NO.UTF-8")])),
            Some("nb".into())
        );
        assert_eq!(
            code(first_locale(
                Some("es_ES:en"),
                [None, None, Some("de_DE.UTF-8")]
            )),
            Some("es".into())
        );
        assert_eq!(
            code(first_locale(
                Some("sv_SE:en"),
                [None, None, Some("en_US.UTF-8")]
            )),
            Some("sv".into())
        );
        assert_eq!(
            code(first_locale(Some(":da"), [None, None, Some("en_US.UTF-8")])),
            Some("da".into())
        );
        // POSIX C locale ignores LANGUAGE and falls back to English.
        assert_eq!(
            code(first_locale(Some("fi"), [None, None, Some("C.UTF-8")])),
            Some("en".into())
        );
        assert_eq!(
            code(first_locale(
                Some("fi"),
                [Some("C"), None, Some("de_DE.UTF-8")]
            )),
            Some("en".into())
        );
    }
}
