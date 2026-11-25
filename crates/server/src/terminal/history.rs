use std::{
    io::{self, Read},
    str,
};

pub(super) fn read(mut input: impl Read, mut output: impl FnMut(&str)) {
    let mut buffer = [0; 8192];
    let mut pending = 0;
    loop {
        let count = match input.read(&mut buffer[pending..]) {
            Ok(0) => break,
            Ok(count) => count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        };
        let mut bytes = &buffer[..pending + count];
        while let Err(error) = str::from_utf8(bytes) {
            let valid_end = error.valid_up_to();
            let Some(invalid_length) = error.error_len() else {
                break;
            };
            output(str::from_utf8(&bytes[..valid_end]).expect("valid UTF-8 prefix"));
            output("\u{fffd}");
            bytes = &bytes[valid_end + invalid_length..];
        }
        match str::from_utf8(bytes) {
            Ok(text) => {
                output(text);
                pending = 0;
            }
            Err(error) => {
                let valid_end = error.valid_up_to();
                output(str::from_utf8(&bytes[..valid_end]).expect("valid UTF-8 prefix"));
                let start = pending + count - bytes.len() + valid_end;
                pending = bytes.len() - valid_end;
                buffer.copy_within(start..start + pending, 0);
            }
        }
    }
    if pending != 0 {
        output("\u{fffd}");
    }
}

#[derive(Clone, Copy)]
enum Escape {
    Ground,
    Start,
    Intermediate,
    Csi,
    String,
    StringEnd,
}

pub(crate) fn retained(text: &str, limit: usize) -> &str {
    if text.len() <= limit {
        return text;
    }
    let minimum = text.len() - limit;
    let mut state = Escape::Ground;
    for (offset, character) in text.char_indices() {
        if offset >= minimum && matches!(state, Escape::Ground) {
            return &text[offset..];
        }
        state = match (state, character) {
            (Escape::String | Escape::StringEnd, '\x07' | '\u{9c}' | '\x18' | '\x1a')
            | (Escape::StringEnd, '\\') => Escape::Ground,
            (Escape::String | Escape::StringEnd, '\x1b') => Escape::StringEnd,
            (Escape::String | Escape::StringEnd, _) => Escape::String,
            (_, '\x1b') => Escape::Start,
            (_, '\u{9b}') | (Escape::Start, '[') => Escape::Csi,
            (_, '\u{90}' | '\u{98}' | '\u{9d}' | '\u{9e}' | '\u{9f}')
            | (Escape::Start, ']' | 'P' | 'X' | '^' | '_') => Escape::String,
            (Escape::Start | Escape::Intermediate, '\x20'..='\x2f') => Escape::Intermediate,
            (Escape::Csi, '\x20'..='\x3f') => Escape::Csi,
            _ => Escape::Ground,
        };
    }
    ""
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_characters_split_between_pty_chunks() {
        let bytes = "A中B".as_bytes();
        let chunks = (&bytes[..2]).chain(&bytes[2..]);
        let mut output = String::new();
        read(chunks, |text| output.push_str(text));
        assert_eq!(output, "A中B");
    }

    #[test]
    fn bounded_history_starts_at_a_complete_character_and_control_boundary() {
        assert_eq!(retained("older\x1b]0;title\x07中文", 10), "中文");
        assert_eq!(retained("older\x1b[91m中文", 7), "中文");
        assert_eq!(retained("中文", 4), "文");
    }
}
