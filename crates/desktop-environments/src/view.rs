use super::{Event, Item, Kind, Mode, Overview};
use ice_desktop_i18n::{self as i18n, Locale};
use ice_ui::{
    Element,
    button::{self, Variant},
    ellipsized::sized_label,
    input::input,
    style::{self, ButtonStyle, Colors},
    tooltip::tooltip,
};
use iced::{
    Center, Fill, Padding,
    widget::{Column, Space, column, container, mouse_area, opaque, row, scrollable, stack, text},
};
use shadcn_iced::{button::Size, icon::lucide, primitive::Pressable};

const ROW_HEIGHT: f32 = 42.0;
const ROW_GAP: f32 = 2.0;
const VISIBLE_ROWS: usize = 6;

fn keycap(key: &'static str, cs: Colors) -> Element<'static, Event> {
    let fill = style::mix(
        cs.text,
        cs.surface_overlay,
        if cs.dark { 0.08 } else { 0.035 },
    );
    style::bordered_surface(
        style::ui_text(key)
            .size(style::text_xs())
            .color(cs.muted)
            .wrapping(text::Wrapping::None),
        fill,
        cs.border_subtle,
        style::Radius::XS,
    )
    .center_y(style::scaled(18.0))
    .padding([0, 5])
    .into()
}

fn shortcut(key: &'static str, action: &'static str, cs: Colors) -> Element<'static, Event> {
    row![
        keycap(key, cs),
        style::ui_text(action)
            .size(style::text_xs())
            .color(cs.muted)
            .wrapping(text::Wrapping::None)
    ]
    .align_y(Center)
    .spacing(5)
    .into()
}

fn label(en: &'static str, zh: &'static str) -> &'static str {
    match i18n::current() {
        Locale::En => en,
        Locale::ZhCn => zh,
    }
}

fn short(value: &str, n: usize) -> String {
    let mut s = String::new();
    let mut used = 0;
    for ch in value.chars() {
        used += if ch.is_ascii() { 1 } else { 2 };
        if used > n {
            s.push('…');
            break;
        }
        s.push(ch);
    }
    s
}

impl Item {
    pub fn glyph(&self) -> shadcn_iced::Icon {
        match self.kind {
            Kind::Local => lucide::MONITOR,
            Kind::Wsl => lucide::SQUARE_TERMINAL,
            Kind::Remote => lucide::SERVER,
        }
    }

    fn icon(&self, size: u32) -> Element<'static, Event> {
        self.glyph().sized(size).into()
    }

    pub fn full_name(&self) -> String {
        if self.host.is_empty() || self.host == self.name {
            self.name.clone()
        } else {
            format!("{} · {}", self.name, self.host)
        }
    }

    fn status(&self, cs: Colors) -> (String, iced::Color) {
        if !self.online {
            (label("Offline", "离线").into(), cs.warning_foreground)
        } else if self.waiting > 0 {
            (
                format!("{} {}", self.waiting, label("waiting", "待处理")),
                cs.warning_foreground,
            )
        } else if self.running > 0 {
            (
                format!("{} {}", self.running, label("running", "进行中")),
                cs.accent,
            )
        } else {
            (label("Online", "在线").into(), cs.success)
        }
    }

    fn picker_icon(&self, current: bool, status: &str, cs: Colors) -> Element<'static, Event> {
        let tint = if current { cs.accent } else { cs.muted };
        let tile = style::surface(
            self.icon(14),
            style::mix(tint, cs.surface_overlay, if cs.dark { 0.18 } else { 0.09 }),
            style::Radius::SM,
        )
        .center(style::scaled(26.0));
        let mut icon = stack![tile];
        if self.online {
            let dot = style::bordered_surface(
                Space::new(),
                cs.success,
                cs.surface_overlay,
                style::Radius::PILL,
            )
            .width(style::scaled(8.0))
            .height(style::scaled(8.0));
            icon = icon.push(container(dot).align_right(Fill).align_bottom(Fill));
        }
        tooltip(icon, format!("{} · {status}", self.full_name())).into()
    }

    fn picker_details(&self, cs: Colors) -> Element<'static, Event> {
        let name = sized_label(&self.name, Some(cs.text), iced::Shrink, style::text_sm());
        let mut title = row![name].align_y(Center).spacing(6).width(Fill);
        if !self.host.is_empty() && self.host != self.name {
            title = title.push(sized_label(
                &self.host,
                Some(cs.muted),
                Fill,
                style::text_xs(),
            ));
        }
        let mut details = column![title].spacing(1).width(Fill);
        if !self.last_thread.is_empty() {
            details = details.push(sized_label(
                &self.last_thread,
                Some(cs.muted),
                Fill,
                style::text_xs(),
            ));
        }
        details.into()
    }
}

impl Overview<'_> {
    pub fn strip(&self, width: f32, cs: Colors) -> Element<'static, Event> {
        let logical = width / style::ui_scale();
        let (visible, overflow, waiting) = self.segments(logical);
        let compact = logical < 268.0;
        let all_width = style::scaled(if compact { 38.0 } else { 58.0 });
        let more_width = if overflow > 0 {
            style::scaled(42.0)
        } else {
            0.0
        };
        let inset = 10.0;
        let slot =
            ((width - 2.0 * inset - all_width - more_width) / visible.len().max(1) as f32).max(0.0);
        let active = match self.state.filter {
            None => Some(0),
            Some(id) => visible
                .iter()
                .position(|item| item.id == id)
                .map(|index| index + 1),
        };
        let tint = |index| {
            if active == Some(index) {
                cs.accent
            } else {
                cs.sidebar_muted
            }
        };
        let all_button = style::control_with(
            row![
                (!compact).then(|| lucide::LAYERS.sized(13).color(tint(0))),
                style::ui_text(label("All", "全部"))
                    .size(style::text_xs())
                    .font(style::ui_font_medium())
                    .color(tint(0))
                    .wrapping(text::Wrapping::None)
            ]
            .align_y(Center)
            .spacing(4),
            ButtonStyle::Quiet,
        )
        .size(Size::Sm)
        .padding_x(2.0)
        .width(all_width)
        .on_press(Event::All);
        let online = self.items.iter().filter(|item| item.online).count();
        let summary = format!(
            "{} · {online}/{} {}",
            label("All environments", "全部运行环境"),
            self.items.len(),
            label("online", "在线")
        );
        let mut buttons = vec![tooltip(all_button, summary).into()];
        for (index, item) in visible.into_iter().enumerate() {
            let name = if compact && item.name == "Windows" {
                "Win"
            } else {
                item.name.as_str()
            };
            let (status, color) = item.status(cs);
            let indicator: Option<Element<'static, Event>> = if !item.online {
                Some(lucide::WIFI_OFF.sized(12).color(color).into())
            } else if item.waiting + item.running > 0 {
                Some(
                    style::surface(Space::new(), color, 4.0)
                        .width(5)
                        .height(5)
                        .into(),
                )
            } else {
                None
            };
            let show_icon = slot >= style::scaled(78.0);
            let name_width = (slot
                - 6.0
                - if show_icon { 17.0 } else { 0.0 }
                - if indicator.is_some() { 16.0 } else { 0.0 })
            .max(0.0);
            let color = tint(index + 1);
            let line = row![
                show_icon.then(|| item.glyph().sized(13).color(color)),
                container(sized_label(
                    name,
                    Some(color),
                    iced::Shrink,
                    style::text_xs()
                ))
                .max_width(name_width),
                indicator,
            ]
            .align_y(Center)
            .spacing(4);
            let tab = style::control_with(container(line).clip(true), ButtonStyle::Quiet)
                .size(Size::Sm)
                .padding_x(2.0)
                .width(slot)
                .on_press(Event::Select(item.id));
            buttons.push(tooltip(tab, format!("{} · {status}", item.full_name())).into());
        }
        if overflow > 0 {
            let more = style::control_with(
                row![
                    style::ui_text(format!("+{overflow}")).size(style::text_xs()),
                    lucide::CHEVRON_DOWN.sized(11)
                ]
                .align_y(Center)
                .spacing(2),
                ButtonStyle::Quiet,
            )
            .size(Size::Sm)
            .padding_x(1.0)
            .width(more_width)
            .on_press(Event::Open(Mode::More));
            let mut anchor = stack![more];
            if waiting {
                anchor = anchor.push(
                    container(
                        style::surface(Space::new(), cs.warning_foreground, 4.0)
                            .width(6)
                            .height(6),
                    )
                    .align_right(Fill),
                );
            }
            buttons.push(tooltip(anchor, label("All environments", "全部运行环境")).into());
        }
        let tabs = ice_ui::motion::tab_indicator(buttons, active, cs.accent).spacing(0.0);
        container(column![tabs, style::hairline_h(cs.sidebar_divider, 0.0)])
            .width(Fill)
            .padding(Padding::ZERO.left(inset).right(inset).bottom(3))
            .into()
    }

    pub fn title(&self, width: f32, cs: Colors) -> Option<Element<'static, Event>> {
        let item = self.active_item()?;
        let mut row = row![item.icon(14)].spacing(5).align_y(Center);
        if width > 400.0 {
            let name = if width >= 820.0 {
                item.full_name()
            } else {
                item.name.clone()
            };
            row = row.push(
                style::ui_text(short(&name, if width >= 820.0 { 24 } else { 10 }))
                    .size(style::text_xs())
                    .wrapping(text::Wrapping::None),
            );
        }
        if !item.online {
            row = row.push(lucide::WIFI_OFF.sized(14).color(cs.warning_foreground));
        }
        row = row.push(lucide::CHEVRONS_UP_DOWN.sized(12).color(cs.muted));
        let button = style::control_with(row, ButtonStyle::Outline)
            .size(Size::Xs)
            .on_press(Event::Open(Mode::Switch));
        Some(tooltip(button, format!("{} · Ctrl+Shift+E", item.full_name())).into())
    }

    fn picker_row(
        &self,
        item: &Item,
        mode: Mode,
        selected: bool,
        cs: Colors,
    ) -> Element<'static, Event> {
        let current = self.active == item.id;
        let (status, color) = item.status(cs);
        let mut content = row![
            item.picker_icon(current, &status, cs),
            item.picker_details(cs)
        ]
        .align_y(Center)
        .spacing(style::scaled(9.0))
        .width(Fill);
        if !item.online || item.waiting > 0 || item.running > 0 {
            content = content.push(
                style::ui_text(status)
                    .size(style::text_xs())
                    .wrapping(text::Wrapping::None)
                    .color(color),
            );
        }
        if current {
            content = content.push(tooltip(
                lucide::CHECK.sized(14).color(cs.accent),
                label("Current environment", "当前环境"),
            ));
        }
        let target = if mode == Mode::New {
            item.online.then_some(Event::New(item.id))
        } else {
            Some(Event::Select(item.id))
        };
        let enabled = target.is_some();
        let open = style::control_with(content, ButtonStyle::Plain)
            .without_background()
            .width(Fill)
            .height(style::scaled(ROW_HEIGHT))
            .padding_x(style::scaled(7.0))
            .disabled(!enabled)
            .on_press_maybe(target);
        let mut line = row![open].align_y(Center).width(Fill);
        if mode != Mode::New {
            let (variant, hint) = if self.pins.contains(&item.id) {
                (ButtonStyle::Selected, label("Unpin", "取消固定"))
            } else {
                (ButtonStyle::Quiet, label("Pin to top", "固定到顶部"))
            };
            line = line
                .push(tooltip(
                    style::icon_control(lucide::PIN, variant, Some(Event::Pin(item.id)))
                        .size(Size::IconXs),
                    hint,
                ))
                .padding(Padding::ZERO.right(5));
        }
        let selection = selected.then(|| {
            style::mix(
                cs.accent,
                cs.surface_overlay,
                if cs.dark { 0.14 } else { 0.065 },
            )
        });
        // The row owns the highlight. Open and Pin keep separate click targets.
        Pressable::new(line)
            .width(Fill)
            .clip_background(true)
            .style(move |theme, status| {
                let mut appearance = button::style(theme, status, Variant::Ghost);
                appearance.border.radius = style::Radius::MD.into();
                if let Some(fill) = selection {
                    appearance.background = Some(fill.into());
                } else if !enabled {
                    appearance.background = None;
                }
                appearance
            })
            .into()
    }

    fn picker_header(
        &self,
        mode: Mode,
        match_count: usize,
        compact: bool,
        cs: Colors,
    ) -> Element<'static, Event> {
        let placeholder = if mode == Mode::New {
            label("New thread in…", "选择新会话的运行环境")
        } else if mode == Mode::More && (compact || self.items.len() > VISIBLE_ROWS) {
            label("Search…", "搜索环境")
        } else {
            label("Find by name, host or thread", "搜索环境、主机或上次会话")
        };
        let search = input(placeholder, &self.state.query)
            .id("environment-filter")
            .chromeless(true)
            .padding([style::scaled(7.0), 0.0])
            .text_size(style::text_sm())
            .on_input(Event::Query)
            .width(Fill);
        let count = if !self.state.query.trim().is_empty() {
            Some(format!("{} / {}", match_count, self.items.len()))
        } else if self.items.len() > VISIBLE_ROWS {
            Some(format!(
                "{} {}",
                self.items.len(),
                label("environments", "个环境")
            ))
        } else {
            None
        };
        row![lucide::SEARCH.sized(14).color(cs.muted), search]
            .push(count.map(|value| {
                style::ui_text(value)
                    .size(style::text_xs())
                    .color(cs.muted)
                    .wrapping(text::Wrapping::None)
            }))
            .push(
                style::control_with(keycap("Esc", cs), ButtonStyle::Quiet)
                    .padding(2)
                    .height(style::scaled(25.0))
                    .on_press(Event::Close),
            )
            .align_y(Center)
            .spacing(8)
            .padding([0, 12])
            .height(style::scaled(38.0))
            .into()
    }

    pub fn picker(
        &self,
        viewport: iced::Size,
        thread_list: std::ops::Range<f32>,
        cs: Colors,
    ) -> Option<Element<'static, Event>> {
        let mode = self.state.mode?;
        let new = mode == Mode::New;
        let popup = mode == Mode::More;
        let width = if popup {
            (thread_list.end.min(viewport.width - thread_list.start) - thread_list.start).max(1.0)
        } else {
            style::scaled(372.0).min((viewport.width - 20.0).max(1.0))
        };
        let matches = self.matches();
        let compact = width < style::scaled(276.0);
        let header = self.picker_header(mode, matches.len(), compact, cs);

        let mut list = Column::new().spacing(style::scaled(ROW_GAP));
        if matches.is_empty() {
            list = list.push(
                container(
                    style::ui_text(label("No matching environment", "没有匹配的环境"))
                        .size(style::text_sm())
                        .color(cs.muted),
                )
                .center_x(Fill)
                .center_y(style::scaled(ROW_HEIGHT)),
            );
        }
        let selection = self
            .state
            .index
            .min(self.selectable_count().saturating_sub(1));
        let mut index = 0;
        for item in matches {
            let selectable = !new || item.online;
            list = list.push(self.picker_row(item, mode, selectable && index == selection, cs));
            if selectable {
                index += 1;
            }
        }

        let top = if popup {
            style::scaled(94.0).min(viewport.height * 0.24)
        } else {
            0.0
        };
        let max_height = (viewport.height - top - style::scaled(102.0)).clamp(
            style::scaled(ROW_HEIGHT),
            style::scaled(VISIBLE_ROWS as f32 * (ROW_HEIGHT + ROW_GAP) - ROW_GAP),
        );
        let items = container(
            scrollable(list.width(Fill))
                .id("environment-options")
                .direction(scrollable::Direction::Vertical(
                    shadcn_iced::scroll_area::scrollbar().spacing(4),
                ))
                .style(ice_ui::scrolling::style)
                .width(Fill),
        )
        .max_height(max_height);
        let mut footer = row![
            shortcut("↑ ↓", label("Select", "选择"), cs),
            shortcut(
                "Enter",
                if new {
                    label("Create", "新建")
                } else {
                    label("Open", "打开")
                },
                cs
            ),
        ]
        .align_y(Center)
        .spacing(style::scaled(12.0))
        .padding([0, 12])
        .height(style::scaled(32.0));
        if !new && !compact && self.previous().is_some() {
            footer = footer.push(Space::new().width(Fill)).push(shortcut(
                "Ctrl+`",
                label("Previous", "快速往返"),
                cs,
            ));
        }
        let content = column![
            header,
            style::hairline_h(cs.border_subtle, 1.0),
            container(items).padding(style::scaled(6.0)),
            style::hairline_h(cs.border_subtle, 1.0),
            footer,
        ];
        let panel = opaque(
            style::elevated_surface(
                content,
                cs.surface_overlay,
                cs.border,
                style::Radius::LG,
                style::ShadowLevel::Floating,
                cs.dark,
            )
            .width(width),
        );
        let position = if popup {
            container(panel).padding(Padding::ZERO.left(thread_list.start).top(top))
        } else {
            container(panel).center(Fill)
        };
        let backdrop = mouse_area(container(Space::new()).width(Fill).height(Fill).style(
            move |_| {
                container::Style::default().background(iced::Color::BLACK.scale_alpha(if popup {
                    0.05
                } else {
                    0.15
                }))
            },
        ))
        .on_press(Event::Close);
        Some(
            stack![opaque(backdrop), position]
                .width(Fill)
                .height(Fill)
                .into(),
        )
    }
}
