use ice::provider::{UsageLimits, UsageWindow};
use ice_ui::Element;
use ice_ui::tooltip::tooltip;
use iced::{
    Center, Color, Fill, Length, border,
    widget::{Space, column, container, row},
};
use shadcn_iced::{button::Size, icon::lucide};
use time::OffsetDateTime;
use uuid::Uuid;

use super::{
    ButtonStyle, Colors, SettingsMessage, card, i18n, navigation, rem, style, text_sm, text_xs,
    ui_font_medium, ui_text,
};

pub(super) struct Control<'a> {
    pub refresh: Option<&'a Refresh>,
    pub on_press: Option<SettingsMessage>,
}

pub(super) struct Refresh {
    pub ticket: Uuid,
    before: Option<Box<UsageLimits>>,
    observed_at: Option<String>,
    phase: Phase,
}

enum Phase {
    Requesting,
    Syncing,
    Updated,
    Failed(String),
}

impl Refresh {
    pub fn new(ticket: Uuid, before: Option<Box<UsageLimits>>) -> Self {
        Self {
            ticket,
            before,
            observed_at: None,
            phase: Phase::Requesting,
        }
    }

    pub fn pending(&self) -> bool {
        matches!(self.phase, Phase::Requesting | Phase::Syncing)
    }

    pub fn finished(&mut self, result: Result<(), String>) {
        if matches!(self.phase, Phase::Requesting) {
            self.phase = match result {
                Err(error) => Phase::Failed(error),
                Ok(()) if self.observed_at.is_some() => Phase::Updated,
                Ok(()) => Phase::Syncing,
            };
        }
    }

    pub fn sync_timeout(&mut self, ticket: Uuid) {
        if self.ticket == ticket && matches!(self.phase, Phase::Syncing) {
            self.phase = Phase::Failed(i18n::providers().quota_sync_timeout.to_owned());
        }
    }

    // The catalog and the command reply travel independently. Keep the comparison
    // only for the first fresh snapshot, never for a later background probe.
    pub fn observe(&mut self, limits: Option<&UsageLimits>, status: Option<&str>) -> bool {
        let current = limits.map(|limits| &limits.checked_at);
        if let Some(observed) = &self.observed_at {
            return current == Some(observed);
        }
        if current == self.before.as_ref().map(|limits| &limits.checked_at) {
            return true;
        }
        if !self.pending() {
            return false;
        }
        if let Some(stamp) = current {
            self.observed_at = Some(stamp.clone());
            if matches!(self.phase, Phase::Syncing) {
                self.phase = Phase::Updated;
            }
            return true;
        }
        if let Some(error) = status {
            self.phase = Phase::Failed(error.to_owned());
            return true;
        }
        false
    }
}

#[derive(Debug, PartialEq)]
enum Change {
    Remaining(f64),
    Reset,
    Added,
}

fn remaining(window: &UsageWindow) -> f64 {
    ((100.0 - window.used_percent).clamp(0.0, 100.0) * 10.0).round() / 10.0
}

fn change(before: &UsageLimits, window: &UsageWindow) -> Option<Change> {
    let Some(old) = before.windows.iter().find(|old| {
        old.id == window.id
            && old.group == window.group
            && old.kind == window.kind
            && old.window_duration_mins == window.window_duration_mins
    }) else {
        return Some(Change::Added);
    };
    if remaining(old) != remaining(window) {
        Some(Change::Remaining(remaining(old)))
    } else if old.resets_at != window.resets_at {
        Some(Change::Reset)
    } else {
        None
    }
}

struct GroupBucket<'a> {
    name: Option<String>,
    description: Option<&'a str>,
    windows: Vec<(&'a UsageWindow, String)>,
}

pub(super) fn view(
    limits: Option<&UsageLimits>,
    status: Option<&str>,
    control: Option<Control<'_>>,
    cs: Colors,
) -> Option<Element<'static, SettingsMessage>> {
    let refresh = control.as_ref().and_then(|control| control.refresh);
    if limits.is_none() && status.is_none() && refresh.is_none() {
        return None;
    }
    let locale = i18n::current();
    let t = locale.providers();
    let now = OffsetDateTime::now_utc();
    let updated = refresh.filter(|r| matches!(r.phase, Phase::Updated));
    let before = updated.and_then(|r| r.before.as_deref());
    let error = refresh.and_then(|r| match &r.phase {
        Phase::Failed(error) => Some(error.as_str()),
        _ => None,
    });
    let checked = control
        .as_ref()
        .and(limits)
        .and_then(|limits| locale.quota_checked_at(&limits.checked_at, now));
    let summary = updated.map(|_| {
        let text = match (before, limits) {
            (Some(old), Some(current))
                if old.windows.len() == current.windows.len()
                    && current
                        .windows
                        .iter()
                        .all(|window| change(old, window).is_none()) =>
            {
                t.quota_unchanged
            }
            (Some(_), Some(_)) => t.quota_changed,
            _ => t.quota_updated,
        };
        row![
            lucide::CHECK.sized(13).color(cs.success),
            ui_text(text).size(text_xs()).color(cs.success),
        ]
        .spacing(4)
        .align_y(Center)
    });
    let button = control.map(|control| {
        if refresh.is_some_and(Refresh::pending) {
            style::control_with(
                row![
                    ice_ui::motion::spinner(13.0, cs.text),
                    ui_text(t.refreshing_instance)
                        .size(text_xs())
                        .color(cs.text),
                ]
                .spacing(5)
                .align_y(Center),
                ButtonStyle::Quiet,
            )
            .size(Size::Xs)
            .disabled(true)
        } else {
            let label = if error.is_some() {
                locale.common().retry
            } else {
                locale.common().refresh
            };
            style::control(label, ButtonStyle::Outline)
                .icon(lucide::REFRESH_CW)
                .size(Size::Xs)
                .disabled(control.on_press.is_none())
                .on_press_maybe(control.on_press)
        }
    });

    let info_tip = limits
        .and_then(|l| l.description.as_deref())
        .map(|desc| tooltip(lucide::INFO.sized(12).color(cs.muted), desc.to_owned()));
    let header = row![
        row![
            row![
                ui_text(t.quota_title)
                    .size(text_sm())
                    .font(ui_font_medium()),
                info_tip,
            ]
            .spacing(6)
            .align_y(Center),
            checked.map(|text| ui_text(text).size(text_xs()).color(cs.muted)),
            summary,
        ]
        .spacing(10)
        .align_y(Center)
        .width(Fill)
        .wrap(),
        button.map(|button| tooltip(button, t.refresh_quota)),
    ]
    .spacing(8)
    .align_y(Center)
    .width(Fill);

    let mut section = column![header].spacing(8).width(Fill);
    if let Some(error) = error {
        section = section.push(
            ui_text(format!("{} · {error}", t.quota_failed))
                .size(text_xs())
                .color(cs.danger),
        );
    } else if let Some(status) = status {
        section = section.push(ui_text(status.to_owned()).size(text_xs()).color(cs.muted));
    }
    if let Some(limits) = limits {
        let groups = group_windows(&limits.windows);
        for group in groups {
            section = section.push(group_card(&group, before, locale, now, cs));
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
    before: Option<&UsageLimits>,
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
        let difference = before.and_then(|old| change(old, window));
        rows = rows.push(window_row(
            window,
            fallback_label,
            difference,
            locale,
            now,
            cs,
        ));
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
    difference: Option<Change>,
    locale: i18n::Locale,
    now: OffsetDateTime,
    cs: Colors,
) -> Element<'static, SettingsMessage> {
    let remaining = remaining(window);
    let label = locale.quota_window_name(&window.kind, window.window_duration_mins, fallback_label);
    let percent_text = locale.quota_percent_left(remaining);
    let t = locale.providers();
    let bar_color = quota_bar_color(remaining, cs);
    let percent_color = if remaining <= 5.0 {
        cs.danger
    } else if remaining <= 20.0 {
        AMBER
    } else if let Some(Change::Remaining(old)) = difference {
        if remaining > old {
            cs.success
        } else {
            cs.accent_surface_foreground
        }
    } else {
        cs.text
    };
    let percent = ui_text(percent_text)
        .size(text_xs())
        .font(ui_font_medium())
        .color(percent_color);
    let value: Element<'static, SettingsMessage> = match difference {
        Some(Change::Remaining(old)) => style::surface(
            row![
                ui_text(i18n::Locale::quota_percent(old))
                    .size(text_xs())
                    .color(cs.muted),
                lucide::ARROW_RIGHT
                    .sized(12)
                    .color(cs.accent_surface_foreground),
                percent,
            ]
            .spacing(4)
            .align_y(Center),
            cs.accent.scale_alpha(if cs.dark { 0.22 } else { 0.1 }),
            4.0,
        )
        .padding([1, 5])
        .into(),
        _ => percent.into(),
    };
    let note = match difference {
        Some(Change::Added) => Some(t.quota_new),
        Some(Change::Reset) => Some(t.quota_reset_changed),
        _ => None,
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
            value,
            note.map(|text| ui_text(format!("· {text}")).size(text_xs()).color(cs.muted)),
        ]
        .spacing(5)
        .align_y(Center)
        .width(Fill)
        .wrap(),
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
    fn refresh_waits_for_both_reply_and_new_catalog_in_either_order() {
        let before = UsageLimits {
            checked_at: "2026-12-19T10:00:00Z".into(),
            windows: vec![sample_window("5h", "session", "5-hour", None, 1.0)],
            description: None,
        };
        let mut next = before.clone();
        next.checked_at = "2026-12-19T11:00:00Z".into();
        for reply_first in [true, false] {
            let ticket = Uuid::new_v4();
            let mut refresh = Refresh::new(ticket, Some(Box::new(before.clone())));
            if reply_first {
                refresh.finished(Ok(()));
                assert!(refresh.observe(Some(&before), None));
                assert!(refresh.pending());
                assert!(refresh.observe(Some(&next), None));
            } else {
                assert!(refresh.observe(Some(&next), None));
                assert!(refresh.pending());
                refresh.finished(Ok(()));
            }
            refresh.sync_timeout(ticket);
            assert!(matches!(refresh.phase, Phase::Updated));
            assert!(refresh.observe(Some(&next), None));
            assert!(!refresh.observe(Some(&before), None));
        }
    }

    #[test]
    fn quota_changes_match_groups_and_windows_at_display_precision() {
        let before = UsageLimits {
            checked_at: String::new(),
            windows: vec![
                sample_window("5h", "session", "5-hour", Some("Gemini"), 1.0),
                sample_window("5h", "session", "5-hour", Some("Claude"), 20.0),
            ],
            description: None,
        };
        let mut window = before.windows[1].clone();
        window.used_percent = 20.00001;
        assert_eq!(change(&before, &window), None);
        window.resets_at = Some("2026-12-20T12:00:00Z".into());
        assert_eq!(change(&before, &window), Some(Change::Reset));
        window.used_percent = 20.1;
        assert_eq!(change(&before, &window), Some(Change::Remaining(80.0)));
        assert_eq!(
            i18n::Locale::En.quota_percent_left(remaining(&window)),
            "79.9% left"
        );
        window.id = "new".into();
        assert_eq!(change(&before, &window), Some(Change::Added));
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
