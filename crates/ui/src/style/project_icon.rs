use ice::orchestration::Project;
use iced::{
    Color, border, color,
    widget::{Container, container, image, text},
};
use shadcn_iced::{Icon, font, icon::lucide, tokens};
use unicode_normalization::UnicodeNormalization;

use super::{is_dark, rem, scaled};

// Keep the order and light/dark swatches in sync with Web's projectIconColors.ts.
const COLORS: [(&str, Color, Color); 18] = [
    ("gray", color!(0x4a5565), color!(0x99a1af)),
    ("red", color!(0xe7000b), color!(0xff6467)),
    ("orange", color!(0xf54900), color!(0xff8904)),
    ("amber", color!(0xe17100), color!(0xffb900)),
    ("yellow", color!(0xd08700), color!(0xfdc700)),
    ("lime", color!(0x5ea500), color!(0x9ae600)),
    ("green", color!(0x00a63e), color!(0x05df72)),
    ("emerald", color!(0x009966), color!(0x00d492)),
    ("teal", color!(0x009689), color!(0x00d5be)),
    ("cyan", color!(0x0092b8), color!(0x00d3f2)),
    ("sky", color!(0x0084d1), color!(0x00bcff)),
    ("blue", color!(0x155dfc), color!(0x51a2ff)),
    ("indigo", color!(0x4f39f6), color!(0x7c86ff)),
    ("violet", color!(0x7f22fe), color!(0xa684ff)),
    ("purple", color!(0x9810fa), color!(0xc27aff)),
    ("fuchsia", color!(0xc800de), color!(0xed6aff)),
    ("pink", color!(0xe60076), color!(0xfb64b6)),
    ("rose", color!(0xec003f), color!(0xff637e)),
];

fn project_identity(name: &str) -> (String, usize) {
    let normalized: String = name.nfkc().collect();
    let name = normalized.trim();
    let seed = if name.is_empty() { "project" } else { name };
    let color = seed
        .to_lowercase()
        .chars()
        .fold(0, |index, ch| (index * 31 + ch as usize) % COLORS.len());
    let mut words = name
        .split(|ch: char| !ch.is_alphanumeric())
        .filter(|word| !word.is_empty());
    let Some(word) = words.next() else {
        return ("PR".into(), color);
    };
    let first = word.chars().next().unwrap_or('P');
    let second = word
        .chars()
        .skip(1)
        .find(|c| c.is_numeric())
        .or_else(|| words.next_back().and_then(|last| last.chars().next()))
        .or_else(|| word.chars().next_back())
        .unwrap_or(first);
    let initials = [first, second]
        .into_iter()
        .flat_map(char::to_uppercase)
        .take(2)
        .collect();
    (initials, color)
}

fn foreground(index: usize, theme: &iced::Theme) -> Color {
    let (_, light, dark) = COLORS[index];
    if is_dark(tokens(theme).palette.sidebar) {
        dark
    } else {
        light
    }
}

fn monogram<'a, M: 'a>(label: String, index: usize) -> Container<'a, M> {
    let size = scaled(rem(1.0));
    let text_size = if label.is_ascii() {
        size * 8.25 / 16.0
    } else {
        size * 0.46
    };
    container(
        text(label)
            .size(text_size)
            .font(font::weight(font::mono(), iced::font::Weight::Bold))
            .wrapping(text::Wrapping::None),
    )
    .center(size)
    .clip(true)
    .style(move |theme| {
        let color = foreground(index, theme);
        container::Style {
            background: Some(color.scale_alpha(0.14).into()),
            text_color: Some(color),
            border: border::rounded(size * 0.25),
            ..Default::default()
        }
    })
}

pub fn project_icon<'a, M: 'a>(name: &str) -> Container<'a, M> {
    let (initials, index) = project_identity(name);
    monogram(initials, index)
}

pub fn project_icon_for<'a, M: 'a>(
    project: &Project,
    favicon: Option<&image::Handle>,
) -> Container<'a, M> {
    let size = scaled(rem(1.0));
    if let Some(icon) = &project.project_icon {
        let field = |key: &str| {
            icon.get(key)?
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        };
        if field("kind") == Some("emoji")
            && let Some(emoji) = field("emoji")
        {
            return container(text(emoji.to_owned()).size(size * 0.8))
                .center(size)
                .clip(true);
        }
        if let Some(color) = field("color")
            && let Some(index) = COLORS.iter().position(|(name, ..)| *name == color)
        {
            match field("kind") {
                Some("monogram") => {
                    if let Some(label) = field("text") {
                        return monogram(label.to_owned(), index);
                    }
                }
                Some("lucide") => {
                    if let Some(label) = field("monogramText").or_else(|| field("monogram")) {
                        return monogram(label.to_owned(), index);
                    }
                    let glyph = field("name")
                        .and_then(Icon::from_name)
                        .unwrap_or(lucide::FOLDER_CODE);
                    return container(glyph.sized(size))
                        .center(size)
                        .style(move |theme| {
                            container::Style::default().color(foreground(index, theme))
                        });
                }
                _ => {}
            }
        }
    }
    if let Some(handle) = favicon {
        return container(image(handle.clone()).width(size).height(size)).center(size);
    }
    project_icon(&project.title)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn automatic_badges_follow_web_project_identity() {
        for (name, initials, color) in [
            ("icecode", "IE", "purple"),
            ("  Ｔ３-runtime ", "T3", "indigo"),
            ("项目工作台", "项台", "orange"),
            ("x", "XX", "indigo"),
            ("---", "PR", "cyan"),
        ] {
            let (label, index) = project_identity(name);
            assert_eq!((label.as_str(), COLORS[index].0), (initials, color));
        }
    }
}
