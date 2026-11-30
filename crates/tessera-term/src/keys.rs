//! Turns a key press into the bytes a terminal program expects. No UI types: callers pass the
//! key name and modifiers.

/// Modifiers that matter to a terminal. Cmd is not here: Cmd shortcuts belong to the app.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Mods {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

/// The bytes to send for a key, or None when the key sends nothing. `key` is the key's name
/// ("a", "enter", "up"); `text` is the character it produces when typed, if any.
pub fn key_bytes(key: &str, text: Option<&str>, mods: Mods) -> Option<Vec<u8>> {
    let named: Option<&[u8]> = match key {
        "enter" => Some(b"\r"),
        "escape" => Some(b"\x1b"),
        "tab" if mods.shift => Some(b"\x1b[Z"),
        "tab" => Some(b"\t"),
        "backspace" => Some(b"\x7f"),
        "delete" => Some(b"\x1b[3~"),
        "up" => Some(b"\x1b[A"),
        "down" => Some(b"\x1b[B"),
        "right" => Some(b"\x1b[C"),
        "left" => Some(b"\x1b[D"),
        "home" => Some(b"\x1b[H"),
        "end" => Some(b"\x1b[F"),
        "pageup" => Some(b"\x1b[5~"),
        "pagedown" => Some(b"\x1b[6~"),
        _ => None,
    };
    if let Some(b) = named {
        return Some(if mods.alt { [b"\x1b".as_slice(), b].concat() } else { b.to_vec() });
    }
    let ch = text.filter(|t| !t.is_empty()).or(if key.chars().count() == 1 { Some(key) } else { None })?;
    if mods.ctrl {
        // Ctrl-letter is the letter's low five bits; Ctrl-Space is NUL.
        let c = ch.chars().next()?;
        let byte = match c {
            ' ' | '@' => 0,
            'a'..='z' => c as u8 - b'a' + 1,
            'A'..='Z' => c as u8 - b'A' + 1,
            '[' => 0x1b,
            '\\' => 0x1c,
            ']' => 0x1d,
            _ => return None,
        };
        return Some(if mods.alt { vec![0x1b, byte] } else { vec![byte] });
    }
    Some(if mods.alt { [b"\x1b".as_slice(), ch.as_bytes()].concat() } else { ch.as_bytes().to_vec() })
}

#[cfg(test)]
mod tests {
    use super::*;
    const NONE: Mods = Mods { ctrl: false, alt: false, shift: false };

    #[test]
    fn plain_text_and_shifted_text_send_the_typed_character() {
        assert_eq!(key_bytes("a", Some("a"), NONE), Some(b"a".to_vec()));
        assert_eq!(key_bytes("a", Some("A"), Mods { shift: true, ..NONE }), Some(b"A".to_vec()));
        assert_eq!(key_bytes("space", Some(" "), NONE), Some(b" ".to_vec()));
        assert_eq!(key_bytes("é", Some("é"), NONE), Some("é".as_bytes().to_vec()));
    }

    #[test]
    fn control_letters_become_control_bytes() {
        let ctrl = Mods { ctrl: true, ..NONE };
        assert_eq!(key_bytes("c", Some("c"), ctrl), Some(vec![3]));
        assert_eq!(key_bytes("d", None, ctrl), Some(vec![4]));
        assert_eq!(key_bytes("space", Some(" "), ctrl), Some(vec![0]));
        assert_eq!(key_bytes("1", Some("1"), ctrl), None, "no byte invented for Ctrl-1");
    }

    #[test]
    fn named_keys_send_the_usual_sequences() {
        assert_eq!(key_bytes("enter", None, NONE), Some(b"\r".to_vec()));
        assert_eq!(key_bytes("up", None, NONE), Some(b"\x1b[A".to_vec()));
        assert_eq!(key_bytes("backspace", None, NONE), Some(vec![0x7f]));
        assert_eq!(key_bytes("tab", None, Mods { shift: true, ..NONE }), Some(b"\x1b[Z".to_vec()));
        assert_eq!(key_bytes("f13", None, NONE), None, "unknown keys send nothing");
    }

    #[test]
    fn alt_prefixes_escape() {
        let alt = Mods { alt: true, ..NONE };
        assert_eq!(key_bytes("b", Some("b"), alt), Some(b"\x1bb".to_vec()));
        assert_eq!(key_bytes("left", None, alt), Some(b"\x1b\x1b[D".to_vec()));
    }
}
