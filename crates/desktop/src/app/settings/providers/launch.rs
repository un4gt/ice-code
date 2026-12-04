use super::*;
use iced::widget::column;
use t3coder_core::provider::claude::IdleCompaction;
use t3coder_core::provider::instance::{Settings as Options, Variable};

pub(super) fn edit(draft: &Draft, change: impl FnOnce(&mut Options)) -> SettingsMessage {
    let mut draft = draft.clone();
    if let Some(options) = &mut draft.instance_settings {
        change(options);
    }
    message(Message::Edit(draft))
}

pub(super) fn runtime(
    draft: &Draft,
    options: &Options,
    writable: bool,
    cs: Colors,
) -> Element<'static, SettingsMessage> {
    let field = |title, help: &str, placeholder, value: &str, set: fn(&mut Options, String)| {
        let draft = draft.clone();
        detail_row(
            title,
            Some(help.into()),
            Some(
                input(placeholder, value)
                    .text_size(TEXT_SM)
                    .width(rem(14.0))
                    .padding([4, 8])
                    .on_input_maybe(writable.then_some(move |v| edit(&draft, |s| set(s, v))))
                    .on_submit(message(Message::Save))
                    .into(),
            ),
            cs,
        )
    };
    let launch = field(
        "Launch arguments",
        if draft.driver == ProviderDriver::Pi {
            "Additional CLI arguments passed to pi --mode rpc on session start."
        } else {
            "Additional CLI arguments passed on session start."
        },
        if draft.driver == ProviderDriver::Pi {
            "e.g. --approve"
        } else {
            "e.g. --chrome"
        },
        &options.launch_args,
        |s, v| s.launch_args = v,
    );
    if draft.driver != ProviderDriver::Claude {
        return column![separator(), launch].into();
    }
    let mode = draft.clone();
    column![
        separator(),
        field(
            "CLAUDE_CONFIG_DIR path",
            "Custom Claude home and configuration directory.",
            "~/.claude",
            &options.claude.home_path,
            |s, v| s.claude.home_path = v
        ),
        separator(),
        field(
            "Auto-compact after",
            "Compact after 100,000 to 1,000,000 tokens. Leave empty to use Claude’s default.",
            "e.g. 300000",
            &options.claude.auto_compact_window,
            |s, v| s.claude.auto_compact_window = v
        ),
        separator(),
        detail_row(
            "Compact idle threads",
            Some("When to compact an idle thread over 200,000 tokens.".into()),
            Some(claude::idle_compaction_select(
                options.claude.idle_compaction,
                &[
                    IdleCompaction::Default,
                    IdleCompaction::OnReturn,
                    IdleCompaction::BeforeCacheExpires,
                    IdleCompaction::Off
                ],
                writable,
                move |v| edit(&mode, |s| s.claude.idle_compaction = v)
            )),
            cs
        ),
        separator(),
        launch,
    ]
    .into()
}

pub(super) fn environment(
    draft: &Draft,
    options: &Options,
    writable: bool,
    cs: Colors,
) -> Element<'static, SettingsMessage> {
    let add = edit(draft, |s| s.environment.push(Variable::default()));
    let mut fields = column![
        detail_heading("Environment"),
        detail_row(
            "Variables",
            Some("API keys, base URLs, and other per-instance CLI settings.".into()),
            Some(
                style::control("Add variable", ButtonStyle::Quiet)
                    .icon(lucide::PLUS)
                    .size(Size::Xs)
                    .on_press_maybe(writable.then_some(add))
                    .into()
            ),
            cs
        )
    ];
    for (i, var) in options.environment.iter().enumerate() {
        if draft.driver == ProviderDriver::Antigravity
            && var.name.eq_ignore_ascii_case("GEMINI_API_KEY")
        {
            continue;
        }
        let name = draft.clone();
        let value = draft.clone();
        let sensitive = draft.clone();
        let source = draft.clone();
        fields = fields.push(
            column![
                row![
                    input("Name", &var.name)
                        .text_size(TEXT_SM)
                        .width(Fill)
                        .on_input_maybe(
                            (writable && !var.value_redacted)
                                .then_some(move |v| edit(&name, |s| s.environment[i].name = v))
                        ),
                    style::icon_control(
                        lucide::TRASH_2,
                        ButtonStyle::Quiet,
                        writable.then(|| edit(draft, |s| {
                            s.environment.remove(i);
                        }))
                    )
                    .size(Size::IconXs)
                ]
                .spacing(rem(0.5))
                .align_y(Center),
                row![
                    input(
                        if var.secret.is_some() {
                            "Source variable"
                        } else if var.value_redacted {
                            "Saved value"
                        } else {
                            "Value"
                        },
                        var.secret.as_ref().map_or(&var.value, |r| &r.reference)
                    )
                    .text_size(TEXT_SM)
                    .width(Fill)
                    .secure(var.sensitive && var.secret.is_none())
                    .on_input_maybe(writable.then_some(move |v| edit(&value, |s| {
                        s.environment[i].value_redacted = false;
                        if let Some(r) = &mut s.environment[i].secret {
                            r.reference = v;
                        } else {
                            s.environment[i].value = v;
                        }
                    }))),
                    style::control(
                        if var.secret.is_some() {
                            "Use value"
                        } else {
                            "From environment"
                        },
                        ButtonStyle::Quiet
                    )
                    .size(Size::Xs)
                    .on_press_maybe((writable && !var.value_redacted).then(|| edit(
                        &source,
                        |s| {
                            let var = &mut s.environment[i];
                            if var.secret.take().is_none() {
                                var.secret =
                                    Some(t3coder_core::provider::instance::SecretReference {
                                        provider: "env".into(),
                                        reference: var.name.clone(),
                                    });
                                var.value.clear();
                                var.sensitive = true;
                            }
                        }
                    ))),
                    text("Sensitive").size(TEXT_XS),
                    switch(var.sensitive)
                        .disabled(!writable || var.value_redacted || var.secret.is_some())
                        .on_toggle(move |v| edit(&sensitive, |s| s.environment[i].sensitive = v))
                ]
                .spacing(rem(0.5))
                .align_y(Center)
            ]
            .spacing(rem(0.25))
            .padding([rem(0.5), rem(1.0)]),
        );
    }
    fields.into()
}

pub(super) fn accent(catalog: &ProviderCatalog, fallback: iced::Color) -> iced::Color {
    catalog
        .instance_settings
        .as_ref()
        .map(|s| {
            s.accent_color
                .as_deref()
                .and_then(style::parse_color)
                .unwrap_or(if catalog.driver == ProviderDriver::Claude {
                    iced::color!(0xd97757)
                } else {
                    fallback
                })
        })
        .unwrap_or(fallback)
}

pub(super) fn colors(
    draft: &Draft,
    writable: bool,
    cs: Colors,
) -> Element<'static, SettingsMessage> {
    let mut colors = row![
        style::control("Default", ButtonStyle::Quiet)
            .size(Size::Xs)
            .on_press_maybe(writable.then(|| edit(draft, |s| s.accent_color = None)))
    ];
    for hex in [
        "#d97757", "#ba5252", "#ab841b", "#27815b", "#367fc0", "#8153b6",
    ] {
        colors = colors.push(
            style::control_with(
                text("●")
                    .size(16)
                    .color(style::parse_color(hex).unwrap_or(cs.text)),
                ButtonStyle::Quiet,
            )
            .size(Size::IconXs)
            .on_press_maybe(writable.then(|| edit(draft, |s| s.accent_color = Some(hex.into())))),
        );
    }
    detail_row("Accent color", None, Some(colors.into()), cs)
}
