use ice::provider::inventory::Skill;
use ice_ui::style::mix_color;
use iced::{Color, color};
pub fn skill_pill_palette(dark: bool, shell: Color) -> (Color, Color) {
    let ink = if dark {
        color!(0xc4b5fd)
    } else {
        color!(0x7c3aed)
    };
    let background = mix_color(shell, ink, if dark { 0.14 } else { 0.08 });
    (background, ink)
}
pub fn format_skill_display_name(skill: &Skill) -> String {
    if let Some(display) = skill
        .display_name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
    {
        return display.to_owned();
    }
    let formatted: Vec<String> = skill
        .name
        .split(['-', '_', ' '])
        .filter(|part| !part.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => {
                    let mut word = String::new();
                    word.extend(first.to_uppercase());
                    word.push_str(chars.as_str());
                    word
                }
                None => String::new(),
            }
        })
        .collect();
    if formatted.is_empty() {
        skill.name.clone()
    } else {
        formatted.join(" ")
    }
}
