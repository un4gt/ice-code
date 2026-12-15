//! Shared layout for requests displayed above the draft editor.

use ice_desktop_client::typography::Typography;
use ice_ui::{Element, input::input};
use iced::{
    Center, Color, Fill, Font, Padding, Pixels,
    widget::{Column, Space, Text, column, container, row, text},
};
use shadcn_iced::{
    Icon,
    button::Size,
    primitive::{FocusWithin, composition},
};

use crate::{
    i18n, scrolling,
    style::{self, ButtonStyle, Colors, Radius, ShadowLevel},
};

#[derive(Clone, Copy)]
pub(super) struct Prompt {
    pub colors: Colors,
    pub line_height: f32,
    size: f32,
    font: Font,
    max_height: f32,
}

impl Prompt {
    pub fn new(typography: Typography, window_height: f32, colors: Colors) -> Self {
        let size = typography.input_size();
        Self {
            colors,
            size,
            font: typography.input_font.font(),
            line_height: (size * 1.45).round(),
            max_height: (window_height * 0.48).clamp(220.0, 440.0),
        }
    }

    pub fn label<'a>(self, value: impl text::IntoFragment<'a>) -> Text<'a> {
        text(value)
            .size(self.size)
            .font(self.font)
            .line_height(Pixels(self.line_height))
            .color(self.colors.text)
            .width(Fill)
    }

    pub fn icon_size(self) -> f32 {
        (self.size + 2.0).min(self.line_height)
    }

    fn control_height(self) -> f32 {
        Size::Sm.height().max(self.line_height + 10.0)
    }

    pub fn control_padding(self) -> Padding {
        Padding::from([(self.control_height() - self.line_height) / 2.0, 10.0])
    }

    // Button reserves its own one-pixel border on each side.
    pub fn option_padding(self) -> Padding {
        let padding = self.control_padding();
        Padding::from([padding.top - 1.0, padding.left - 1.0])
    }

    pub fn field<'a, M: Clone + 'a>(
        self,
        placeholder: &str,
        value: &str,
        secure: bool,
        on_input: Option<impl Fn(String) -> M + 'a>,
    ) -> Element<'a, M> {
        // The stock shadcn input fixes the line height at 20px for every font size.
        let field = input(placeholder, value)
            .text_size(self.size)
            .padding(self.control_padding())
            .secure(secure)
            .on_input_maybe(on_input)
            .into_text_input()
            .font(self.font)
            .line_height(Pixels(self.line_height));
        FocusWithin::new(composition(field), |theme, status| {
            shadcn_iced::input::ring(theme, status, false)
        })
        .into()
    }

    pub fn action<'a, M: Clone + 'a>(
        self,
        label: &str,
        variant: ButtonStyle,
        message: Option<M>,
    ) -> Element<'a, M> {
        style::control(label, variant)
            .size(Size::Sm)
            .height(self.control_height())
            .text_size(self.size)
            .disabled(message.is_none())
            .on_press_maybe(message)
            .into()
    }

    pub fn card<'a, M: Clone + 'a>(
        self,
        (icon, color): (Icon, Color),
        title: impl text::IntoFragment<'a>,
        body: Column<'a, M>,
        error: Option<&'a str>,
        secondary: Option<(&str, Option<M>)>,
        primary: (&str, Option<M>),
    ) -> Element<'a, M> {
        let cs = self.colors;
        let header = row![
            icon.sized(self.icon_size()).color(color),
            self.label(title).font(style::font_heading(i18n::current())),
        ]
        .align_y(Center)
        .spacing(8);
        let actions = row![
            Space::new().width(Fill),
            secondary.map(|(label, message)| self.action(label, ButtonStyle::Plain, message)),
            self.action(primary.0, ButtonStyle::Primary, primary.1),
        ]
        .align_y(Center)
        .spacing(8);

        let padding = Padding::from([12, 14]);
        let spacing = 8.0;
        let fixed = padding.y() + self.line_height + self.control_height() + 2.0 * spacing;
        let body = body.padding(Padding::ZERO.right(4)).width(Fill);
        let content = column![
            header,
            container(scrolling::vertical(body, |scroll| scroll.width(Fill)))
                .max_height(self.max_height - fixed)
                .width(Fill),
            error.map(|error| self.label(error).color(cs.danger)),
            actions,
        ]
        .spacing(spacing)
        .width(Fill);
        style::elevated_surface_alpha(
            content,
            cs.elevated,
            cs.border,
            Radius::XL,
            ShadowLevel::Floating,
            cs.dark,
            cs.opacity,
        )
        .padding(padding)
        .width(Fill)
        .into()
    }
}
