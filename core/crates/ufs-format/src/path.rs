//! Paths inside a synchronized folder.
//!
//! Stored form: relative, `/`-separated, Unicode NFC (macOS writes NFD, Windows/Linux usually
//! NFC — without normalization the same "й" would be two different files).

use crate::{FormatError, Result};
use unicode_normalization::UnicodeNormalization;

/// Converts an OS-relative path (`a\b\c.txt` or `a/b/c.txt`) to the stored form.
pub fn normalize(rel: &str) -> Result<String> {
    let err = |reason| FormatError::Path { path: rel.to_string(), reason };
    if rel.contains('\0') {
        return Err(err("contains NUL"));
    }
    if rel.starts_with('/') || rel.starts_with('\\') || rel.get(1..2) == Some(":") {
        return Err(err("must be relative"));
    }
    let mut parts = Vec::new();
    for p in rel.split(['/', '\\']) {
        match p {
            "" => continue,
            "." | ".." => return Err(err("must not contain . or ..")),
            _ => parts.push(p.nfc().collect::<String>()),
        }
    }
    if parts.is_empty() {
        return Err(err("is empty"));
    }
    Ok(parts.join("/"))
}

/// Key used to detect names that differ only by letter case (`Отчёт.txt` vs `отчёт.txt`),
/// which cannot coexist on Windows and default macOS volumes.
pub fn case_key(path: &str) -> String {
    path.to_lowercase()
}

/// Parent folder of a stored path (`None` for top-level entries).
pub fn parent(path: &str) -> Option<&str> {
    path.rsplit_once('/').map(|(p, _)| p)
}

/// Last component of a stored path.
pub fn file_name(path: &str) -> &str {
    path.rsplit_once('/').map(|(_, n)| n).unwrap_or(path)
}

/// Why a single name cannot be created on Windows, if it cannot.
pub fn windows_name_problem(name: &str) -> Option<&'static str> {
    if name.chars().any(|c| (c as u32) < 32 || "<>:\"|?*\\/".contains(c)) {
        return Some("contains a character forbidden on Windows: < > : \" | ? * or a control character");
    }
    if name.ends_with('.') || name.ends_with(' ') {
        return Some("ends with a dot or a space, which Windows does not allow");
    }
    let stem = name.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ((stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.len() == 4
            && matches!(stem.as_bytes()[3], b'1'..=b'9'));
    if reserved {
        return Some("is a reserved device name on Windows (CON, PRN, AUX, NUL, COM1–9, LPT1–9)");
    }
    None
}

/// Suggests a Windows-safe variant of a name (used in the question shown to the user).
pub fn windows_safe_name(name: &str) -> String {
    let mut s: String = name.chars().map(|c| if (c as u32) < 32 || "<>:\"|?*\\/".contains(c) { '_' } else { c }).collect();
    while s.ends_with('.') || s.ends_with(' ') {
        s.pop();
    }
    if s.is_empty() {
        s.push('_');
    }
    if windows_name_problem(&s).is_some() {
        s.insert(0, '_');
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalization() {
        assert_eq!(normalize("a\\b/c.txt").unwrap(), "a/b/c.txt");
        assert_eq!(normalize("a//b/").unwrap(), "a/b");
        // "й" written as и + combining breve (NFD) becomes one code point
        assert_eq!(normalize("\u{0438}\u{0306}.txt").unwrap(), "\u{0439}.txt");
        for bad in ["", "/abs", "\\abs", "C:\\x", "a/../b", "./a", "a\0b"] {
            assert!(normalize(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn helpers() {
        assert_eq!(parent("a/b/c"), Some("a/b"));
        assert_eq!(parent("c"), None);
        assert_eq!(file_name("a/b/c"), "c");
        assert_eq!(case_key("Отчёт.TXT"), "отчёт.txt");
    }

    #[test]
    fn windows_names() {
        assert!(windows_name_problem("normal name.txt").is_none());
        assert!(windows_name_problem("a:b").is_some());
        assert!(windows_name_problem("dot.").is_some());
        assert!(windows_name_problem("CON").is_some());
        assert!(windows_name_problem("con.txt").is_some());
        assert!(windows_name_problem("COM1.log").is_some());
        assert!(windows_name_problem("COM10").is_none());
        assert!(windows_name_problem("CONSOLE").is_none());
        assert_eq!(windows_safe_name("отчёт:1?.txt"), "отчёт_1_.txt");
        assert_eq!(windows_safe_name("nul"), "_nul");
        assert_eq!(windows_safe_name("x. "), "x");
    }
}
