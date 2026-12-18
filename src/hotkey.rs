//! Hotkeys as text, like `Ctrl+Alt+1`: made from a key press in the window, checked, and
//! understood by the background app (the `global-hotkey` crate reads the same text).

/// Keys a hotkey can end with, as they are written.
const KEYS: &[&str] = &[
    "Space",
    "ArrowUp",
    "ArrowDown",
    "ArrowLeft",
    "ArrowRight",
    "Home",
    "End",
    "PageUp",
    "PageDown",
    "Insert",
    "Delete",
    "Minus",
    "Equal",
    "Comma",
    "Period",
    "Slash",
    "Backslash",
    "Semicolon",
    "Quote",
    "BracketLeft",
    "BracketRight",
    "Backquote",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Mods {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
}

/// `Ctrl+Alt+1` from its parts, in a fixed order. `None` if `key` can't be a hotkey.
pub fn format(mods: Mods, key: &str) -> Option<String> {
    let key = canonical_key(key)?;
    let mut parts: Vec<&str> = Vec::new();
    for (on, name) in [(mods.ctrl, "Ctrl"), (mods.alt, "Alt"), (mods.shift, "Shift"), (mods.win, "Win")] {
        if on {
            parts.push(name);
        }
    }
    parts.push(&key);
    Some(parts.join("+"))
}

fn canonical_key(key: &str) -> Option<String> {
    let up = key.to_ascii_uppercase();
    if up.len() == 1 && up.chars().all(|c| c.is_ascii_alphanumeric()) {
        return Some(up);
    }
    if let Some(n) = up.strip_prefix('F').and_then(|n| n.parse::<u8>().ok()).filter(|n| (1..=24).contains(n)) {
        return Some(format!("F{n}"));
    }
    KEYS.iter().find(|k| k.eq_ignore_ascii_case(key)).map(|k| k.to_string())
}

/// Read `Ctrl+Alt+1` back into its parts.
pub fn parse(text: &str) -> Option<(Mods, String)> {
    let mut mods = Mods::default();
    let mut key = None;
    for part in text.split('+').map(str::trim) {
        match part.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => mods.ctrl = true,
            "alt" => mods.alt = true,
            "shift" => mods.shift = true,
            "win" | "super" => mods.win = true,
            _ if key.is_none() => key = Some(canonical_key(part)?),
            _ => return None,
        }
    }
    Some((mods, key?))
}

/// Why these keys shouldn't be a hotkey: they would be gone for typing in every program.
pub fn problem(text: &str) -> Option<&'static str> {
    let Some((mods, key)) = parse(text) else { return Some("That key can't be a hotkey.") };
    let function_key = key.starts_with('F') && key.len() > 1 && key[1..].chars().all(|c| c.is_ascii_digit());
    if !function_key && !(mods.ctrl || mods.alt || mods.win) {
        return Some("Hold Ctrl, Alt or Win with it, or you can't type this key any more.");
    }
    None
}

/// The same text the `global-hotkey` crate reads.
pub fn for_global_hotkey(text: &str) -> Option<String> {
    let (mods, key) = parse(text)?;
    let mut parts = Vec::new();
    for (on, name) in [(mods.ctrl, "Control"), (mods.alt, "Alt"), (mods.shift, "Shift"), (mods.win, "Super")] {
        if on {
            parts.push(name.to_string());
        }
    }
    parts.push(key);
    Some(parts.join("+"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_and_parses() {
        let m = Mods { ctrl: true, alt: true, ..Default::default() };
        assert_eq!(format(m, "1").as_deref(), Some("Ctrl+Alt+1"));
        assert_eq!(format(m, "a").as_deref(), Some("Ctrl+Alt+A"));
        assert_eq!(format(m, "pageup").as_deref(), Some("Ctrl+Alt+PageUp"));
        assert_eq!(format(m, "Escape"), None);
        assert_eq!(parse("alt + ctrl + f5"), Some((m, "F5".into())));
        assert_eq!(parse("Ctrl+A+B"), None);
        assert_eq!(parse("Ctrl+Alt"), None);
    }

    #[test]
    fn keeps_typing_keys_free() {
        for keys in ["A", "Shift+A", "Space", "Nope+1"] {
            assert!(problem(keys).is_some(), "{keys}");
        }
        for keys in ["Ctrl+Alt+P", "F9", "Shift+F9", "Alt+1", "Win+Shift+2"] {
            assert!(problem(keys).is_none(), "{keys}");
        }
    }

    #[test]
    fn global_hotkey_text() {
        assert_eq!(for_global_hotkey("Ctrl+Win+ArrowLeft").as_deref(), Some("Control+Super+ArrowLeft"));
    }
}
