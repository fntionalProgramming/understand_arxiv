//! What each key sends to a program in a terminal, as xterm does it.

use gpui::Keystroke;

/// `None` for the app's ⌘ shortcuts, and for keys that send nothing. The program decides whether
/// the arrow keys are `application` keys.
pub fn text(key: &Keystroke, application: bool) -> Option<String> {
    let held = key.modifiers;
    if held.platform {
        return None;
    }
    let modifiers = 1 + u8::from(held.shift) + 2 * u8::from(held.alt) + 4 * u8::from(held.control);
    let letter = |start, letter| match modifiers {
        1 => format!("\x1b{start}{letter}"),
        _ => format!("\x1b[1;{modifiers}{letter}"),
    };
    let arrow = |end| letter(if application { 'O' } else { '[' }, end);
    let number = |number| match modifiers {
        1 => format!("\x1b[{number}~"),
        _ => format!("\x1b[{number};{modifiers}~"),
    };
    let with_option = |text: &str| format!("{}{text}", if held.alt { "\x1b" } else { "" });
    Some(match key.key.as_str() {
        "enter" => with_option("\r"),
        "escape" => with_option("\x1b"),
        "backspace" => with_option("\x7f"),
        "tab" if held.shift => "\x1b[Z".into(),
        "tab" => "\t".into(),
        "up" => arrow('A'),
        "down" => arrow('B'),
        "right" => arrow('C'),
        "left" => arrow('D'),
        "end" => arrow('F'),
        "home" => arrow('H'),
        "insert" => number(2),
        "delete" => number(3),
        "pageup" => number(5),
        "pagedown" => number(6),
        "f1" => letter('O', 'P'),
        "f2" => letter('O', 'Q'),
        "f3" => letter('O', 'R'),
        "f4" => letter('O', 'S'),
        "f5" => number(15),
        "f6" => number(17),
        "f7" => number(18),
        "f8" => number(19),
        "f9" => number(20),
        "f10" => number(21),
        "f11" => number(23),
        "f12" => number(24),
        "space" if held.control => "\0".into(),
        name if held.control => {
            let code = match *name.as_bytes() {
                [c @ (b'a'..=b'z' | b'@'..=b'_')] => c & 0x1f,
                [b'-' | b'/'] => 0x1f,
                _ => return None,
            };
            with_option(&char::from(code).to_string())
        }
        _ => return key.key_char.clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_send_what_xterm_sends() {
        for (key, application, expected) in [
            ("ctrl-c", false, Some("\x03")),
            ("ctrl-[", false, Some("\x1b")),
            ("alt-enter", false, Some("\x1b\r")),
            ("shift-tab", false, Some("\x1b[Z")),
            ("up", false, Some("\x1b[A")),
            ("up", true, Some("\x1bOA")),
            ("alt-left", true, Some("\x1b[1;3D")),
            ("shift-f5", false, Some("\x1b[15;2~")),
            ("cmd-k", false, None),
        ] {
            let sent = text(&Keystroke::parse(key).unwrap(), application);
            assert_eq!(sent.as_deref(), expected, "{key}");
        }
    }
}
