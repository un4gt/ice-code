use alacritty_terminal::term::TermMode;
use iced::keyboard::{Key, Modifiers, key::Named};

pub(super) fn encode(
    key: &Key,
    typed: Option<&str>,
    modifiers: Modifiers,
    mode: TermMode,
) -> Option<Vec<u8>> {
    let parameter = 1
        + u8::from(modifiers.shift())
        + 2 * u8::from(modifiers.alt())
        + 4 * u8::from(modifiers.control());
    if let Key::Named(named) = key {
        let cursor = match named {
            Named::ArrowUp => Some('A'),
            Named::ArrowDown => Some('B'),
            Named::ArrowRight => Some('C'),
            Named::ArrowLeft => Some('D'),
            Named::Home => Some('H'),
            Named::End => Some('F'),
            _ => None,
        };
        if let Some(letter) = cursor {
            return Some(if parameter > 1 {
                format!("\x1b[1;{parameter}{letter}").into_bytes()
            } else if mode.contains(TermMode::APP_CURSOR) {
                vec![27, b'O', letter as u8]
            } else {
                vec![27, b'[', letter as u8]
            });
        }
        let f1_f4 = match named {
            Named::F1 => Some('P'),
            Named::F2 => Some('Q'),
            Named::F3 => Some('R'),
            Named::F4 => Some('S'),
            _ => None,
        };
        if let Some(letter) = f1_f4 {
            return Some(if parameter > 1 {
                format!("\x1b[1;{parameter}{letter}").into_bytes()
            } else {
                vec![27, b'O', letter as u8]
            });
        }
        let number = match named {
            Named::Insert => 2,
            Named::Delete => 3,
            Named::PageUp => 5,
            Named::PageDown => 6,
            Named::F5 => 15,
            Named::F6 => 17,
            Named::F7 => 18,
            Named::F8 => 19,
            Named::F9 => 20,
            Named::F10 => 21,
            Named::F11 => 23,
            Named::F12 => 24,
            _ => 0,
        };
        if number != 0 {
            return Some(if parameter > 1 {
                format!("\x1b[{number};{parameter}~").into_bytes()
            } else {
                format!("\x1b[{number}~").into_bytes()
            });
        }
        match named {
            Named::Enter => return Some(with_alt(vec![b'\r'], modifiers)),
            Named::Backspace => return Some(with_alt(vec![0x7f], modifiers)),
            Named::Tab if modifiers.shift() => return Some(b"\x1b[Z".to_vec()),
            Named::Tab => return Some(with_alt(vec![b'\t'], modifiers)),
            Named::Escape => return Some(vec![27]),
            _ => {}
        }
    }

    if modifiers.control()
        && modifiers.alt()
        && let Some(typed) = typed.filter(|text| !text.chars().any(char::is_control))
    {
        // AltGr supplies composed text as Ctrl+Alt on Windows.
        return Some(typed.as_bytes().to_vec());
    }
    if modifiers.control() {
        let control = match key.as_ref() {
            Key::Character(" " | "@" | "2") | Key::Named(Named::Space) => 0,
            Key::Character("?" | "8") => 0x7f,
            Key::Character(ascii) if ascii.len() == 1 => {
                let byte = ascii.as_bytes()[0].to_ascii_uppercase();
                if !(b'@'..=b'_').contains(&byte) {
                    return None;
                }
                byte & 31
            }
            _ => return None,
        };
        return Some(with_alt(vec![control], modifiers));
    }
    let text = typed.or_else(|| match key.as_ref() {
        Key::Character(text) => Some(text),
        Key::Named(Named::Space) => Some(" "),
        _ => None,
    })?;
    Some(with_alt(text.as_bytes().to_vec(), modifiers))
}

pub(super) fn paste(text: &str, mode: TermMode) -> Vec<u8> {
    if mode.contains(TermMode::BRACKETED_PASTE) {
        // A literal ESC can terminate bracketed paste inside the shell.
        let text = text.replace(['\x1b', '\x03'], "");
        format!("\x1b[200~{text}\x1b[201~").into_bytes()
    } else {
        text.replace("\r\n", "\r").replace('\n', "\r").into_bytes()
    }
}

pub(super) fn mouse(
    mode: TermMode,
    col: usize,
    row: usize,
    button: u8,
    modifiers: Modifiers,
    release: bool,
) -> Vec<u8> {
    let flags = 4 * u8::from(modifiers.shift())
        + 8 * u8::from(modifiers.alt())
        + 16 * u8::from(modifiers.control());
    if mode.contains(TermMode::SGR_MOUSE) {
        let suffix = if release { 'm' } else { 'M' };
        return format!("\x1b[<{};{};{}{suffix}", button + flags, col + 1, row + 1).into_bytes();
    }
    let code = if release { 3 } else { button };
    let mut report = vec![27, b'[', b'M', 32 + code + flags];
    for coordinate in [col + 33, row + 33] {
        if mode.contains(TermMode::UTF8_MOUSE) {
            let character = char::from_u32(coordinate as u32).expect("terminal coordinate");
            report.extend_from_slice(character.encode_utf8(&mut [0; 4]).as_bytes());
        } else if let Ok(byte) = u8::try_from(coordinate) {
            report.push(byte);
        } else {
            return Vec::new();
        }
    }
    report
}

fn with_alt(mut bytes: Vec<u8>, modifiers: Modifiers) -> Vec<u8> {
    if modifiers.alt() {
        bytes.insert(0, 27);
    }
    bytes
}
