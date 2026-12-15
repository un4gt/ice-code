use ice::provider::{UsageLimits, UsageWindow};
use ice_ui::Element;
use ice_ui::tooltip::tooltip;
use iced::{
    Center, Color, Fill, Length, border,
    widget::{Space, column, container, row},
};
use shadcn_iced::icon::lucide;
use time::OffsetDateTime;

use super::{
    Colors, SettingsMessage, card, i18n, navigation, rem, style, text_sm, text_xs, ui_font_medium,
    ui_text,
};

struct GroupBucket<'a> {
    name: Option<String>,
    description: Option<&'a str>,
    windows: Vec<(&'a UsageWindow, String)>,
}

pub(super) fn view(
    limits: Option<&UsageLimits>,
    status: Option<&str>,
    refresh: Option<Element<'static, SettingsMessage>>,
    cs: Colors,
) -> Option<Element<'static, SettingsMessage>> {
    if limits.is_none() && status.is_none() {
        return None;
    }
    let locale = i18n::current();
    let t = locale.providers();
    let now = OffsetDateTime::now_utc();

    let info_tip = limits
        .and_then(|l| l.description.as_deref())
        .map(|desc| tooltip(lucide::INFO.sized(12).color(cs.muted), desc.to_owned()));
    let header = row![
        row![
            ui_text(t.quota_title)
                .size(text_sm())
                .font(ui_font_medium()),
            info_tip,
        ]
        .spacing(6)
        .align_y(Center)
        .width(Fill),
        refresh,
    ]
    .spacing(8)
    .align_y(Center)
    .width(Fill);

    let mut section = column![header].spacing(8).width(Fill);
    if let Some(status) = status {
        section = section.push(ui_text(status.to_owned()).size(text_xs()).color(cs.muted));
    }
    if let Some(limits) = limits {
        let groups = group_windows(&limits.windows);
        for group in groups {
            section = section.push(group_card(&group, locale, now, cs));
        }
    }

    Some(
        container(section)
            .id(navigation::row_id("Quota"))
            .padding([rem(0.75), rem(1.0)])
            .width(Fill)
            .into(),
    )
}

fn group_card(
    group: &GroupBucket<'_>,
    locale: i18n::Locale,
    now: OffsetDateTime,
    cs: Colors,
) -> Element<'static, SettingsMessage> {
    let mut inner = column![].spacing(10).width(Fill);
    if let Some(name) = &group.name {
        let subtitle = group.description.map(trim_models_prefix);
        inner = inner.push(
            column![
                ui_text(name.clone()).size(text_sm()).font(ui_font_medium()),
                subtitle.map(|text| ui_text(text.to_owned()).size(text_xs()).color(cs.muted)),
            ]
            .spacing(2)
            .width(Fill),
        );
    }

    let mut rows = column![].spacing(8).width(Fill);
    for (window, fallback_label) in &group.windows {
        rows = rows.push(window_row(window, fallback_label, locale, now, cs));
    }
    inner = inner.push(rows);

    card(
        container(inner)
            .padding([rem(0.625), rem(0.75)])
            .width(Fill),
    )
    .into()
}

fn window_row(
    window: &UsageWindow,
    fallback_label: &str,
    locale: i18n::Locale,
    now: OffsetDateTime,
    cs: Colors,
) -> Element<'static, SettingsMessage> {
    let remaining = (100.0 - window.used_percent).clamp(0.0, 100.0);
    let label = locale.quota_window_name(&window.kind, window.window_duration_mins, fallback_label);
    let percent_text = locale.quota_percent_left(remaining);
    let bar_color = quota_bar_color(remaining, cs);
    let percent_color = if remaining <= 5.0 {
        cs.danger
    } else if remaining <= 20.0 {
        AMBER
    } else {
        cs.text
    };

    let reset_info = window
        .resets_at
        .as_deref()
        .and_then(|stamp| locale.quota_reset_at(stamp, now));

    let reset_widget: Option<Element<'static, SettingsMessage>> = reset_info.as_ref().map(|info| {
        tooltip(
            ui_text(info.relative.clone())
                .size(text_xs())
                .color(cs.muted),
            info.absolute.clone(),
        )
        .into()
    });

    let headline = row![
        row![
            ui_text(label).size(text_xs()).color(cs.muted),
            ui_text("·").size(text_xs()).color(cs.muted),
            ui_text(percent_text)
                .size(text_xs())
                .font(ui_font_medium())
                .color(percent_color),
        ]
        .spacing(5)
        .align_y(Center),
        Space::new().width(Fill),
        reset_widget,
    ]
    .spacing(8)
    .align_y(Center)
    .width(Fill);

    let bar = progress_bar(remaining, bar_color, cs.line);
    let mut tip_parts = Vec::new();
    if let Some(info) = &reset_info {
        tip_parts.push(info.absolute.clone());
    }
    if let Some(desc) = window.description.as_deref() {
        tip_parts.push(desc.to_owned());
    }
    let bar_element: Element<'static, SettingsMessage> = if tip_parts.is_empty() {
        bar
    } else {
        tooltip(bar, tip_parts.join("\n")).into()
    };

    column![headline, bar_element].spacing(4).width(Fill).into()
}

fn progress_bar(
    remaining_percent: f64,
    fill_color: Color,
    track_color: Color,
) -> Element<'static, SettingsMessage> {
    let clamped = remaining_percent.clamp(0.0, 100.0);
    let fill_units = (clamped * 10.0).round() as u16;
    let empty_units = 1000u16.saturating_sub(fill_units);

    let inner: Element<'static, SettingsMessage> = if fill_units == 0 {
        Space::new().width(Fill).height(6).into()
    } else if empty_units == 0 {
        style::surface(Space::new(), fill_color, 3.0)
            .width(Fill)
            .height(6)
            .into()
    } else {
        row![
            style::surface(Space::new(), fill_color, 3.0)
                .width(Length::FillPortion(fill_units))
                .height(6),
            Space::new()
                .width(Length::FillPortion(empty_units))
                .height(6),
        ]
        .width(Fill)
        .height(6)
        .into()
    };

    container(inner)
        .width(Fill)
        .height(6)
        .clip(true)
        .style(move |_| container::Style {
            background: Some(track_color.into()),
            border: border::rounded(3.0),
            ..Default::default()
        })
        .into()
}

const AMBER: Color = Color::from_rgb(0.851, 0.467, 0.024);

fn quota_bar_color(remaining_percent: f64, cs: Colors) -> Color {
    if remaining_percent <= 5.0 {
        cs.danger
    } else if remaining_percent <= 20.0 {
        AMBER
    } else {
        cs.accent
    }
}

fn window_kind_rank(kind: &str) -> u8 {
    match kind {
        "session" => 0,
        "weekly" => 1,
        "monthly" => 2,
        _ => 3,
    }
}

fn split_group_and_label(window: &UsageWindow) -> (Option<String>, String) {
    if let Some(group) = window
        .group
        .as_deref()
        .map(str::trim)
        .filter(|g| !g.is_empty())
    {
        let prefix = format!("{group} · ");
        let short = window
            .label
            .strip_prefix(&prefix)
            .unwrap_or(&window.label)
            .to_owned();
        return (Some(group.to_owned()), short);
    }
    if let Some((prefix, rest)) = window.label.split_once(" · ") {
        let group = prefix.trim();
        let short = rest.trim();
        if !group.is_empty() && !short.is_empty() {
            return (Some(group.to_owned()), short.to_owned());
        }
    }
    (None, window.label.clone())
}

fn group_windows<'a>(windows: &'a [UsageWindow]) -> Vec<GroupBucket<'a>> {
    let mut groups: Vec<GroupBucket<'a>> = Vec::new();
    for window in windows {
        let (group_name, short_label) = split_group_and_label(window);
        if let Some(bucket) = groups.iter_mut().find(|g| g.name == group_name) {
            if bucket.description.is_none() {
                bucket.description = window.group_description.as_deref();
            }
            bucket.windows.push((window, short_label));
        } else {
            groups.push(GroupBucket {
                name: group_name,
                description: window.group_description.as_deref(),
                windows: vec![(window, short_label)],
            });
        }
    }
    for group in &mut groups {
        group
            .windows
            .sort_by_key(|(window, _)| window_kind_rank(&window.kind));
    }
    groups
}

fn trim_models_prefix(description: &str) -> &str {
    description
        .strip_prefix("Models within this group:")
        .map(str::trim)
        .filter(|rest| !rest.is_empty())
        .unwrap_or(description)
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::format_description::well_known::Rfc3339;

    fn sample_window(
        id: &str,
        kind: &str,
        label: &str,
        group: Option<&str>,
        used_percent: f64,
    ) -> UsageWindow {
        UsageWindow {
            id: id.into(),
            kind: kind.into(),
            label: label.into(),
            group: group.map(str::to_owned),
            group_description: group.map(|_| "Models within this group: Model A, Model B".into()),
            description: None,
            used_percent,
            resets_at: None,
            window_duration_mins: None,
        }
    }

    #[test]
    fn groups_windows_and_orders_session_before_weekly() {
        let windows = vec![
            sample_window(
                "g-w",
                "weekly",
                "Gemini Models · Weekly",
                Some("Gemini Models"),
                29.0,
            ),
            sample_window(
                "g-5h",
                "session",
                "Gemini Models · 5-hour",
                Some("Gemini Models"),
                53.0,
            ),
            sample_window(
                "c-w",
                "weekly",
                "Claude and GPT models · Weekly",
                Some("Claude and GPT models"),
                75.0,
            ),
            sample_window(
                "c-5h",
                "session",
                "Claude and GPT models · 5-hour",
                Some("Claude and GPT models"),
                0.0,
            ),
        ];
        let grouped = group_windows(&windows);
        assert_eq!(grouped.len(), 2);
        assert_eq!(grouped[0].name.as_deref(), Some("Gemini Models"));
        assert_eq!(grouped[0].windows[0].0.kind, "session");
        assert_eq!(grouped[0].windows[1].0.kind, "weekly");
        assert_eq!(
            trim_models_prefix(grouped[0].description.unwrap_or_default()),
            "Model A, Model B"
        );
        assert_eq!(grouped[1].name.as_deref(), Some("Claude and GPT models"));
        assert_eq!(grouped[1].windows[0].0.id, "c-5h");
        assert_eq!(grouped[1].windows[1].0.id, "c-w");
    }

    #[test]
    fn legacy_windows_without_group_split_label_cleanly() {
        let windows = vec![
            sample_window("w1", "weekly", "Gemini Models · Weekly", None, 20.0),
            sample_window("w2", "session", "Gemini Models · 5-hour", None, 40.0),
        ];
        let grouped = group_windows(&windows);
        assert_eq!(grouped.len(), 1);
        assert_eq!(grouped[0].name.as_deref(), Some("Gemini Models"));
        assert_eq!(grouped[0].windows[0].1, "5-hour");
        assert_eq!(grouped[0].windows[1].1, "Weekly");
    }

    #[test]
    fn quota_reset_formats_relative_countdown_in_en_and_zh() -> Result<(), time::error::Parse> {
        let now = OffsetDateTime::parse("2026-12-07T09:00:00Z", &Rfc3339)?;
        let en = i18n::Locale::En
            .quota_reset_at("2026-12-12T21:00:00Z", now)
            .expect("valid rfc3339");
        assert_eq!(en.relative, "Resets in 5d 12h");
        let zh = i18n::Locale::ZhCn
            .quota_reset_at("2026-12-07T10:15:00Z", now)
            .expect("valid rfc3339");
        assert_eq!(zh.relative, "1 小时 15 分钟后重置");
        let past = i18n::Locale::En
            .quota_reset_at("2026-12-07T08:00:00Z", now)
            .expect("valid rfc3339");
        assert_eq!(past.relative, "Resets now");
        Ok(())
    }
}
