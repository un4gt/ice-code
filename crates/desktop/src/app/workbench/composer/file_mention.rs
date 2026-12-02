use iced::advanced::text::editor::Position;
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use regex::Regex;
use std::sync::LazyLock;

// Reserve one em for the file icon in the shaped editor text.
const ICON_SPACE: char = '\u{2003}';
const DESTINATION: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'/')
    .remove(b':')
    .remove(b'@')
    .remove(b'!')
    .remove(b'$')
    .remove(b'&')
    .remove(b'\'')
    .remove(b'*')
    .remove(b'+')
    .remove(b',')
    .remove(b';')
    .remove(b'=')
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

pub(super) struct FileMention {
    path: String,
    label: String,
}

impl FileMention {
    pub(super) fn new(path: String) -> Self {
        // Unix filenames can contain line breaks. An inline token occupies one
        // editor line even when its serialized destination contains %0A.
        let label = path
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(&path)
            .replace(char::is_control, "�");
        Self { path, label }
    }

    pub(super) fn path(&self) -> &str {
        &self.path
    }

    pub(super) fn display_length(&self) -> usize {
        ICON_SPACE.len_utf8() + self.label.len()
    }

    fn write_display(&self, output: &mut String) {
        output.push(ICON_SPACE);
        output.push_str(&self.label);
    }

    pub(super) fn editor_text(&self) -> String {
        let mut text = String::new();
        self.write_display(&mut text);
        text.push(' ');
        text
    }

    pub(super) fn source(&self) -> String {
        let mut label = String::new();
        for c in self.label.chars() {
            if matches!(c, '\\' | '[' | ']' | '*' | '_') {
                label.push('\\');
            }
            label.push(c);
        }
        format!(
            "[{label}]({})",
            utf8_percent_encode(&self.path, DESTINATION)
        )
    }

    pub(super) fn parse_paste(value: &str) -> Option<(String, Vec<(Position, Self)>)> {
        if !value.contains("](") {
            return None;
        }
        static LINK: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"\[((?:\\[^\r\n]|[^\[\]\\\r\n])+)\]\(([^)\s]+)\)")
                .expect("file link pattern")
        });
        let mut files = Vec::new();
        let mut display = String::new();
        let mut copied = 0;
        let mut pos = Position { line: 0, column: 0 };
        for captures in LINK.captures_iter(value) {
            let matched = captures.get(0)?;
            if value[..matched.start()]
                .chars()
                .next_back()
                .is_some_and(|c| !c.is_whitespace())
                || value[matched.end()..]
                    .chars()
                    .next()
                    .is_some_and(|c| !c.is_whitespace())
            {
                continue;
            }
            let destination = &captures[2];
            // Earlier Ice versions used the full path as the label and angle brackets around the target.
            let legacy = destination
                .strip_prefix('<')
                .and_then(|s| s.strip_suffix('>'));
            let Ok(path) = percent_decode_str(legacy.unwrap_or(destination)).decode_utf8() else {
                continue;
            };
            if path.is_empty()
                || path.contains('\0')
                || url::Url::parse(&path).is_ok()
                    && !path
                        .as_bytes()
                        .get(1..3)
                        .is_some_and(|s| s == b":/" || s == b":\\")
            {
                continue;
            }
            let file = Self::new(path.into_owned());
            let mut label = String::new();
            let mut chars = captures[1].chars();
            while let Some(c) = chars.next() {
                label.push(if c == '\\' { chars.next()? } else { c });
            }
            if file.label.is_empty()
                || label != file.label && !(legacy.is_some() && label == file.path())
            {
                continue;
            }
            let prefix = &value[copied..matched.start()];
            display.push_str(prefix);
            for (range, ending) in cosmic_text::LineIter::new(prefix) {
                if ending != cosmic_text::LineEnding::None {
                    pos.line += 1;
                    pos.column = 0;
                } else {
                    pos.column += range.len();
                }
            }
            let start = pos;
            file.write_display(&mut display);
            pos.column += file.display_length();
            files.push((start, file));
            copied = matched.end();
        }
        if files.is_empty() {
            return None;
        }
        display.push_str(&value[copied..]);
        Some((display, files))
    }
}
