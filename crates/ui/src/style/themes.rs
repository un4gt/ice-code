use iced::Color;

/// Which built-in palette family a resolved theme belongs to.
/// Used for exact theme-specific surface refinements from `refrence/t3code`
/// (e.g. Stock light/dark composer rules, Berry light inline code, Berry dark pink sidebar border).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ThemeKind {
    Standard,
    Berry,
    Themed,
}

/// Complete 56-role color palette matching `THEME_COLOR_ROLES` in `refrence/t3code`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ThemePalette {
    pub dark: bool,
    pub kind: ThemeKind,
    pub canvas: Color,
    pub chrome: Color,
    pub toolbar: Color,
    pub toolbar_foreground: Color,
    pub toolbar_border: Color,
    pub toolbar_control: Color,
    pub toolbar_control_foreground: Color,
    pub toolbar_control_hover: Color,
    pub surface: Color,
    pub surface_raised: Color,
    pub surface_overlay: Color,
    pub text: Color,
    pub text_muted: Color,
    pub border: Color,
    pub input: Color,
    pub focus: Color,
    pub accent: Color,
    pub accent_foreground: Color,
    pub secondary: Color,
    pub secondary_foreground: Color,
    pub muted: Color,
    pub muted_foreground: Color,
    pub placeholder: Color,
    pub secondary_label: Color,
    pub icon_muted: Color,
    pub error: Color,
    pub error_foreground: Color,
    pub error_surface: Color,
    pub warning: Color,
    pub warning_foreground: Color,
    pub warning_surface: Color,
    pub update: Color,
    pub update_foreground: Color,
    pub update_surface: Color,
    pub accent_surface: Color,
    pub accent_surface_foreground: Color,
    pub message_surface: Color,
    pub message_foreground: Color,
    pub message_action: Color,
    pub message_action_foreground: Color,
    pub message_action_hover: Color,
    pub code_background: Color,
    pub code_foreground: Color,
    pub search_match_background: Color,
    pub search_match_foreground: Color,
    pub search_match_active_background: Color,
    pub search_match_active_foreground: Color,
    pub sidebar: Color,
    pub sidebar_foreground: Color,
    pub sidebar_muted_foreground: Color,
    pub sidebar_control_surface: Color,
    pub sidebar_row_hover: Color,
    pub sidebar_row_active: Color,
    pub sidebar_row_selected: Color,
    pub sidebar_border: Color,
    pub terminal_background: Color,
    pub terminal_foreground: Color,
    pub terminal_cursor: Color,
    pub terminal_selection: Color,
    pub terminal_scrollbar: Color,
    pub terminal_scrollbar_hover: Color,
}

/// Raw literal palette strings mirroring `refrence/t3code/packages/shared/src/themePalettes.ts`
/// and `apps/web/src/index.css`.
struct RawPalette {
    dark: bool,
    kind: ThemeKind,
    canvas: &'static str,
    chrome: &'static str,
    toolbar: &'static str,
    toolbar_foreground: &'static str,
    toolbar_border: &'static str,
    toolbar_control: &'static str,
    toolbar_control_foreground: &'static str,
    toolbar_control_hover: &'static str,
    surface: &'static str,
    surface_raised: &'static str,
    surface_overlay: &'static str,
    text: &'static str,
    text_muted: &'static str,
    border: &'static str,
    input: &'static str,
    focus: &'static str,
    accent: &'static str,
    accent_foreground: &'static str,
    secondary: &'static str,
    secondary_foreground: &'static str,
    muted: &'static str,
    muted_foreground: &'static str,
    placeholder: &'static str,
    secondary_label: &'static str,
    icon_muted: &'static str,
    error: &'static str,
    error_foreground: &'static str,
    error_surface: &'static str,
    warning: &'static str,
    warning_foreground: &'static str,
    warning_surface: &'static str,
    update: &'static str,
    update_foreground: &'static str,
    update_surface: &'static str,
    accent_surface: &'static str,
    accent_surface_foreground: &'static str,
    message_surface: &'static str,
    message_foreground: &'static str,
    message_action: &'static str,
    message_action_foreground: &'static str,
    message_action_hover: &'static str,
    code_background: &'static str,
    code_foreground: &'static str,
    search_match_background: &'static str,
    search_match_foreground: &'static str,
    search_match_active_background: &'static str,
    search_match_active_foreground: &'static str,
    sidebar: &'static str,
    sidebar_foreground: &'static str,
    sidebar_muted_foreground: &'static str,
    sidebar_control_surface: &'static str,
    sidebar_row_hover: &'static str,
    sidebar_row_active: &'static str,
    sidebar_row_selected: &'static str,
    sidebar_border: &'static str,
    terminal_background: &'static str,
    terminal_foreground: &'static str,
    terminal_cursor: &'static str,
    terminal_selection: &'static str,
    terminal_scrollbar: &'static str,
    terminal_scrollbar_hover: &'static str,
}

impl RawPalette {
    fn decode(&self) -> ThemePalette {
        let c = |raw: &str| parse_color(raw).unwrap_or(Color::BLACK);
        ThemePalette {
            dark: self.dark,
            kind: self.kind,
            canvas: c(self.canvas),
            chrome: c(self.chrome),
            toolbar: c(self.toolbar),
            toolbar_foreground: c(self.toolbar_foreground),
            toolbar_border: c(self.toolbar_border),
            toolbar_control: c(self.toolbar_control),
            toolbar_control_foreground: c(self.toolbar_control_foreground),
            toolbar_control_hover: c(self.toolbar_control_hover),
            surface: c(self.surface),
            surface_raised: c(self.surface_raised),
            surface_overlay: c(self.surface_overlay),
            text: c(self.text),
            text_muted: c(self.text_muted),
            border: c(self.border),
            input: c(self.input),
            focus: c(self.focus),
            accent: c(self.accent),
            accent_foreground: c(self.accent_foreground),
            secondary: c(self.secondary),
            secondary_foreground: c(self.secondary_foreground),
            muted: c(self.muted),
            muted_foreground: c(self.muted_foreground),
            placeholder: c(self.placeholder),
            secondary_label: c(self.secondary_label),
            icon_muted: c(self.icon_muted),
            error: c(self.error),
            error_foreground: c(self.error_foreground),
            error_surface: c(self.error_surface),
            warning: c(self.warning),
            warning_foreground: c(self.warning_foreground),
            warning_surface: c(self.warning_surface),
            update: c(self.update),
            update_foreground: c(self.update_foreground),
            update_surface: c(self.update_surface),
            accent_surface: c(self.accent_surface),
            accent_surface_foreground: c(self.accent_surface_foreground),
            message_surface: c(self.message_surface),
            message_foreground: c(self.message_foreground),
            message_action: c(self.message_action),
            message_action_foreground: c(self.message_action_foreground),
            message_action_hover: c(self.message_action_hover),
            code_background: c(self.code_background),
            code_foreground: c(self.code_foreground),
            search_match_background: c(self.search_match_background),
            search_match_foreground: c(self.search_match_foreground),
            search_match_active_background: c(self.search_match_active_background),
            search_match_active_foreground: c(self.search_match_active_foreground),
            sidebar: c(self.sidebar),
            sidebar_foreground: c(self.sidebar_foreground),
            sidebar_muted_foreground: c(self.sidebar_muted_foreground),
            sidebar_control_surface: c(self.sidebar_control_surface),
            sidebar_row_hover: c(self.sidebar_row_hover),
            sidebar_row_active: c(self.sidebar_row_active),
            sidebar_row_selected: c(self.sidebar_row_selected),
            sidebar_border: c(self.sidebar_border),
            terminal_background: c(self.terminal_background),
            terminal_foreground: c(self.terminal_foreground),
            terminal_cursor: c(self.terminal_cursor),
            terminal_selection: c(self.terminal_selection),
            terminal_scrollbar: c(self.terminal_scrollbar),
            terminal_scrollbar_hover: c(self.terminal_scrollbar_hover),
        }
    }
}

impl ThemePalette {
    pub(crate) fn apply_role(&mut self, role: &str, color: Color) {
        match role {
            "canvas" => self.canvas = color,
            "chrome" => self.chrome = color,
            "toolbar" => self.toolbar = color,
            "toolbarForeground" => self.toolbar_foreground = color,
            "toolbarBorder" => self.toolbar_border = color,
            "toolbarControl" => self.toolbar_control = color,
            "toolbarControlForeground" => self.toolbar_control_foreground = color,
            "toolbarControlHover" => self.toolbar_control_hover = color,
            "surface" => self.surface = color,
            "surfaceRaised" => self.surface_raised = color,
            "surfaceOverlay" => self.surface_overlay = color,
            "text" => self.text = color,
            "textMuted" => self.text_muted = color,
            "border" => self.border = color,
            "input" => self.input = color,
            "focus" => self.focus = color,
            "accent" => self.accent = color,
            "accentForeground" => self.accent_foreground = color,
            "secondary" => self.secondary = color,
            "secondaryForeground" => self.secondary_foreground = color,
            "muted" => self.muted = color,
            "mutedForeground" => self.muted_foreground = color,
            "placeholder" => self.placeholder = color,
            "secondaryLabel" => self.secondary_label = color,
            "iconMuted" => self.icon_muted = color,
            "error" => self.error = color,
            "errorForeground" => self.error_foreground = color,
            "errorSurface" => self.error_surface = color,
            "warning" => self.warning = color,
            "warningForeground" => self.warning_foreground = color,
            "warningSurface" => self.warning_surface = color,
            "update" => self.update = color,
            "updateForeground" => self.update_foreground = color,
            "updateSurface" => self.update_surface = color,
            "accentSurface" => self.accent_surface = color,
            "accentSurfaceForeground" => self.accent_surface_foreground = color,
            "messageSurface" => self.message_surface = color,
            "messageForeground" => self.message_foreground = color,
            "messageAction" => self.message_action = color,
            "messageActionForeground" => self.message_action_foreground = color,
            "messageActionHover" => self.message_action_hover = color,
            "codeBackground" => self.code_background = color,
            "codeForeground" => self.code_foreground = color,
            "searchMatchBackground" => self.search_match_background = color,
            "searchMatchForeground" => self.search_match_foreground = color,
            "searchMatchActiveBackground" => self.search_match_active_background = color,
            "searchMatchActiveForeground" => self.search_match_active_foreground = color,
            "sidebar" => self.sidebar = color,
            "sidebarForeground" => self.sidebar_foreground = color,
            "sidebarMutedForeground" => self.sidebar_muted_foreground = color,
            "sidebarControlSurface" => self.sidebar_control_surface = color,
            "sidebarRowHover" => self.sidebar_row_hover = color,
            "sidebarRowActive" => self.sidebar_row_active = color,
            "sidebarRowSelected" => self.sidebar_row_selected = color,
            "sidebarBorder" => self.sidebar_border = color,
            "terminalBackground" => self.terminal_background = color,
            "terminalForeground" => self.terminal_foreground = color,
            "terminalCursor" => self.terminal_cursor = color,
            "terminalSelection" => self.terminal_selection = color,
            "terminalScrollbar" => self.terminal_scrollbar = color,
            "terminalScrollbarHover" => self.terminal_scrollbar_hover = color,
            _ => {}
        }
    }
}

pub(crate) fn is_known_role(role: &str) -> bool {
    matches!(
        role,
        "canvas"
            | "chrome"
            | "toolbar"
            | "toolbarForeground"
            | "toolbarBorder"
            | "toolbarControl"
            | "toolbarControlForeground"
            | "toolbarControlHover"
            | "surface"
            | "surfaceRaised"
            | "surfaceOverlay"
            | "text"
            | "textMuted"
            | "border"
            | "input"
            | "focus"
            | "accent"
            | "accentForeground"
            | "secondary"
            | "secondaryForeground"
            | "muted"
            | "mutedForeground"
            | "placeholder"
            | "secondaryLabel"
            | "iconMuted"
            | "error"
            | "errorForeground"
            | "errorSurface"
            | "warning"
            | "warningForeground"
            | "warningSurface"
            | "update"
            | "updateForeground"
            | "updateSurface"
            | "accentSurface"
            | "accentSurfaceForeground"
            | "messageSurface"
            | "messageForeground"
            | "messageAction"
            | "messageActionForeground"
            | "messageActionHover"
            | "codeBackground"
            | "codeForeground"
            | "searchMatchBackground"
            | "searchMatchForeground"
            | "searchMatchActiveBackground"
            | "searchMatchActiveForeground"
            | "sidebar"
            | "sidebarForeground"
            | "sidebarMutedForeground"
            | "sidebarControlSurface"
            | "sidebarRowHover"
            | "sidebarRowActive"
            | "sidebarRowSelected"
            | "sidebarBorder"
            | "terminalBackground"
            | "terminalForeground"
            | "terminalCursor"
            | "terminalSelection"
            | "terminalScrollbar"
            | "terminalScrollbarHover"
    )
}

/// Resolves one of the six built-in theme palettes (`ice-code`, `berry`, `grove`,
/// `ocean`, `ember`, `iris`) for Light or Dark mode, with exact parity to `refrence/t3code`.
pub(crate) fn built_in_palette(theme_id: &str, dark: bool) -> ThemePalette {
    let raw = match (theme_id, dark) {
        ("berry", false) => &BERRY_LIGHT,
        ("berry", true) => &BERRY_DARK,
        ("grove", false) => &GROVE_LIGHT,
        ("grove", true) => &GROVE_DARK,
        ("ocean", false) => &OCEAN_LIGHT,
        ("ocean", true) => &OCEAN_DARK,
        ("ember", false) => &EMBER_LIGHT,
        ("ember", true) => &EMBER_DARK,
        ("iris", false) => &IRIS_LIGHT,
        ("iris", true) => &IRIS_DARK,
        (_, false) => &ICE_CODE_LIGHT,
        (_, true) => &ICE_CODE_DARK,
    };
    raw.decode()
}

// ============================================================================
// Built-in palettes — exact parity with `refrence/t3code`
// ============================================================================

/// Stock light (`Ice Code` Light) — mirrors `index.css` `:root`, `[data-app-sidebar]`,
/// `T3_CODE_LIGHT_THEME_COLORS`, and `STANDARD_WEB_PAINTED_COLORS.light`.
const ICE_CODE_LIGHT: RawPalette = RawPalette {
    dark: false,
    kind: ThemeKind::Standard,
    canvas: "#fcfcfc",
    chrome: "#fcfcfc",
    toolbar: "#fcfcfc",
    toolbar_foreground: "#18181b",
    toolbar_border: "#e4e4e7",
    toolbar_control: "#ffffff",
    toolbar_control_foreground: "#18181b",
    toolbar_control_hover: "#f4f4f5",
    surface: "#ffffff",
    surface_raised: "#fcfcfc",
    surface_overlay: "#ffffff",
    text: "#18181b",
    text_muted: "#71717b",
    border: "#e4e4e7",
    input: "#d4d4d8",
    focus: "oklch(0.488 0.217 264)",
    accent: "oklch(0.488 0.217 264)",
    accent_foreground: "#ffffff",
    secondary: "#fafafa",
    secondary_foreground: "#27272a",
    muted: "#fafafa",
    muted_foreground: "#71717b",
    placeholder: "#71717b",
    secondary_label: "#71717b",
    icon_muted: "#71717b",
    error: "#fb2c36",
    error_foreground: "#c10007",
    error_surface: "#fcebec",
    warning: "#fe9a00",
    warning_foreground: "#bb4d00",
    warning_surface: "#fcf4e8",
    update: "oklch(0.488 0.217 264)",
    update_foreground: "oklch(0.488 0.217 264)",
    update_surface: "#e0e6f7",
    accent_surface: "#f4f4f5",
    accent_surface_foreground: "#18181b",
    message_surface: "#ebebed",
    message_foreground: "#18181b",
    message_action: "oklch(0.488 0.217 264)",
    message_action_foreground: "#ffffff",
    message_action_hover: "#3160db",
    code_background: "#fafafa",
    code_foreground: "#18181b",
    search_match_background: "#ffde8b",
    search_match_foreground: "#21180a",
    search_match_active_background: "#eea52b",
    search_match_active_foreground: "#21180a",
    sidebar: "#fafafa",
    sidebar_foreground: "#18181b",
    sidebar_muted_foreground: "#71717b",
    sidebar_control_surface: "#f4f4f5",
    sidebar_row_hover: "#fcfcfc",
    sidebar_row_active: "#ffffff",
    sidebar_row_selected: "#ffffff",
    sidebar_border: "#e4e4e7",
    terminal_background: "#fcfcfc",
    terminal_foreground: "#18181b",
    terminal_cursor: "#26384e",
    terminal_selection: "#d0d6dd",
    terminal_scrollbar: "#d6d6d6",
    terminal_scrollbar_hover: "#bdbdbd",
};

/// Stock dark (`Ice Code` Dark / `Appearance::Graphite`) — true pure-black OLED canvas & sidebar
/// matching `index.css` `@variant dark`, `[data-app-sidebar] @variant dark`,
/// `T3_CODE_DARK_THEME_COLORS`, and `STANDARD_WEB_PAINTED_COLORS.dark`.
const ICE_CODE_DARK: RawPalette = RawPalette {
    dark: true,
    kind: ThemeKind::Standard,
    canvas: "#000000",
    chrome: "#000000",
    toolbar: "#000000",
    toolbar_foreground: "#f5f5f5",
    toolbar_border: "rgb(255 255 255 / 8%)",
    toolbar_control: "#111111",
    toolbar_control_foreground: "#f5f5f5",
    toolbar_control_hover: "#141414",
    surface: "#111111",
    surface_raised: "#111111",
    surface_overlay: "#111111",
    text: "#f5f5f5",
    text_muted: "#a1a1a1",
    border: "rgb(255 255 255 / 8%)",
    input: "rgb(255 255 255 / 11%)",
    focus: "oklch(0.571 0.21 264)",
    accent: "oklch(0.571 0.21 264)",
    accent_foreground: "#ffffff",
    secondary: "#111111",
    secondary_foreground: "#f5f5f5",
    muted: "#111111",
    muted_foreground: "#a1a1a1",
    placeholder: "#a1a1a1",
    secondary_label: "#8f8f8f",
    icon_muted: "#a1a1a1",
    error: "#fb414a",
    error_foreground: "#ff6467",
    error_surface: "#301214",
    warning: "#fe9a00",
    warning_foreground: "#ffb900",
    warning_surface: "#312108",
    update: "oklch(0.571 0.21 264)",
    update_foreground: "#51a2ff",
    update_surface: "#121b34",
    accent_surface: "#141414",
    accent_surface_foreground: "#f5f5f5",
    message_surface: "#1e1e1e",
    message_foreground: "#f5f5f5",
    message_action: "oklch(0.571 0.21 264)",
    message_action_foreground: "#ffffff",
    message_action_hover: "#3061d9",
    code_background: "#111111",
    code_foreground: "#f5f5f5",
    search_match_background: "#8c6c1f",
    search_match_foreground: "#f5f5f5",
    search_match_active_background: "#eea52b",
    search_match_active_foreground: "#21180a",
    sidebar: "#000000",
    sidebar_foreground: "#f1f3f7",
    sidebar_muted_foreground: "#a3a3a3",
    sidebar_control_surface: "#0a0a0a",
    sidebar_row_hover: "#131313",
    sidebar_row_active: "#1a1b1b",
    sidebar_row_selected: "#111111",
    sidebar_border: "rgb(255 255 255 / 8%)",
    terminal_background: "#000000",
    terminal_foreground: "#f5f5f5",
    terminal_cursor: "#b4cbff",
    terminal_selection: "#343a47",
    terminal_scrollbar: "#222222",
    terminal_scrollbar_hover: "#363636",
};

/// `Berry` Light — exact transcription of `T3_CHAT_THEME.colors`.
const BERRY_LIGHT: RawPalette = RawPalette {
    dark: false,
    kind: ThemeKind::Berry,
    canvas: "oklch(0.982446 0.010114 325.653)",
    chrome: "oklch(0.982446 0.010114 325.653)",
    toolbar: "oklch(0.982446 0.010114 325.653)",
    toolbar_foreground: "oklch(0.325698 0.116116 325.037)",
    toolbar_border: "oklch(0.856784 0.082879 328.911)",
    toolbar_control: "oklch(0.939552 0.024286 321.664)",
    toolbar_control_foreground: "oklch(0.325698 0.116116 325.037)",
    toolbar_control_hover: "oklch(0.884525 0.041658 337.177)",
    surface: "oklch(0.971835 0.012884 321.894)",
    surface_raised: "oklch(0.988235 0.005049 325.615)",
    surface_overlay: "oklch(1 0 0)",
    text: "oklch(0.325698 0.116116 325.037)",
    text_muted: "oklch(0.494754 0.190937 354.544)",
    border: "oklch(0.923531 0.021247 328.096)",
    input: "oklch(0.851713 0.055822 336.6)",
    focus: "oklch(0.591646 0.217985 0.584)",
    accent: "oklch(0.591646 0.217985 0.584)",
    accent_foreground: "oklch(1 0 0)",
    secondary: "oklch(0.869588 0.06751 334.899)",
    secondary_foreground: "oklch(0.444777 0.134061 324.799)",
    muted: "oklch(0.802407 0.090963 345.892)",
    muted_foreground: "oklch(0.428932 0.163929 354.332)",
    placeholder: "oklch(0.549927 0.090215 323.149)",
    secondary_label: "oklch(0.494754 0.190937 354.544)",
    icon_muted: "oklch(0.494754 0.190937 354.544)",
    error: "oklch(0.627117 0.248974 7.734)",
    error_foreground: "oklch(0.458704 0.169677 3.815)",
    error_surface: "oklch(0.942787 0.032076 344.963)",
    warning: "oklch(0.76859 0.164659 70.08)",
    warning_foreground: "oklch(0.54612 0.143036 48.949)",
    warning_surface: "oklch(0.962901 0.015297 48.56)",
    update: "oklch(0.591646 0.217985 0.584)",
    update_foreground: "oklch(0.494754 0.190937 354.544)",
    update_surface: "oklch(0.930264 0.036194 341.45)",
    accent_surface: "oklch(0.939552 0.024286 321.664)",
    accent_surface_foreground: "oklch(0.396296 0.025134 285.196)",
    message_surface: "oklch(0.926746 0.037898 332.6)",
    message_foreground: "oklch(0.354591 0.093575 307.568)",
    message_action: "oklch(0.591646 0.217985 0.584)",
    message_action_foreground: "oklch(1 0 0)",
    message_action_hover: "oklch(0.539042 0.197866 0.305)",
    code_background: "oklch(0.953855 0.019695 315.668)",
    code_foreground: "oklch(0.445128 0.13005 307.026)",
    search_match_background: "oklch(0.915 0.11 85)",
    search_match_foreground: "oklch(0.216164 0.028283 77.423)",
    search_match_active_background: "oklch(0.774202 0.151946 74.331)",
    search_match_active_foreground: "oklch(0.216164 0.028283 77.423)",
    sidebar: "oklch(0.928886 0.031178 322.592)",
    sidebar_foreground: "oklch(0.396296 0.025134 285.196)",
    sidebar_muted_foreground: "oklch(0.494754 0.190937 354.544)",
    sidebar_control_surface: "oklch(0.978851 0.001321 106.424)",
    sidebar_row_hover: "oklch(0.978851 0.001321 106.424)",
    sidebar_row_active: "oklch(0.978851 0.001321 106.424)",
    sidebar_row_selected: "oklch(0.978851 0.001321 106.424)",
    sidebar_border: "oklch(0.938313 0.002552 48.717)",
    terminal_background: "oklch(0.982446 0.010114 325.653)",
    terminal_foreground: "oklch(0.325698 0.116116 325.037)",
    terminal_cursor: "oklch(0.591646 0.217985 0.584)",
    terminal_selection: "oklch(0.869588 0.06751 334.899)",
    terminal_scrollbar: "oklch(0.851713 0.055822 336.6)",
    terminal_scrollbar_hover: "oklch(0.802407 0.090963 345.892)",
};

/// `Berry` Dark — exact transcription of `T3_CHAT_THEME.variants.dark`.
const BERRY_DARK: RawPalette = RawPalette {
    dark: true,
    kind: ThemeKind::Berry,
    canvas: "oklch(0.22813 0.020366 307.469)",
    chrome: "oklch(0.22813 0.020366 307.469)",
    toolbar: "oklch(0.22813 0.020366 307.469)",
    toolbar_foreground: "oklch(0.980735 0.004092 301.426)",
    toolbar_border: "oklch(0.266943 0.015262 302.425)",
    toolbar_control: "oklch(0.313674 0.030572 310.061)",
    toolbar_control_foreground: "oklch(0.848252 0.038248 307.961)",
    toolbar_control_hover: "oklch(0.364912 0.050794 308.491)",
    surface: "oklch(0.267101 0.02016 311.799)",
    surface_raised: "oklch(0.279864 0.021572 309.532)",
    surface_overlay: "oklch(0.154761 0.01316 338.901)",
    text: "oklch(0.980735 0.004092 301.426)",
    text_muted: "oklch(0.880303 0.03077 342.696)",
    border: "oklch(0.266943 0.015262 302.425)",
    input: "oklch(0.266817 0.02897 344.461)",
    focus: "oklch(0.591646 0.217985 0.584)",
    accent: "oklch(0.460685 0.185347 4.099)",
    accent_foreground: "oklch(0.901233 0.057189 343.694)",
    secondary: "oklch(0.313674 0.030572 310.061)",
    secondary_foreground: "oklch(0.848252 0.038248 307.961)",
    muted: "oklch(0.360924 0.021469 316.83)",
    muted_foreground: "oklch(0.880303 0.03077 342.696)",
    placeholder: "oklch(0.657087 0.028226 307.985)",
    secondary_label: "oklch(0.880303 0.03077 342.696)",
    icon_muted: "oklch(0.848252 0.038248 307.961)",
    error: "oklch(0.458704 0.169677 3.815)",
    error_foreground: "oklch(0.901233 0.057189 343.694)",
    error_surface: "oklch(0.259022 0.04799 340.062)",
    warning: "oklch(0.76859 0.164659 70.08)",
    warning_foreground: "oklch(0.836861 0.164422 84.429)",
    warning_surface: "oklch(0.321706 0.036256 60.806)",
    update: "oklch(0.460685 0.185347 4.099)",
    update_foreground: "oklch(0.901233 0.057189 343.694)",
    update_surface: "oklch(0.256077 0.063004 342.914)",
    accent_surface: "oklch(0.364912 0.050794 308.491)",
    accent_surface_foreground: "oklch(0.964695 0.009139 341.803)",
    message_surface: "oklch(0.273791 0.025541 309.079)",
    message_foreground: "oklch(0.949872 0.021269 306.838)",
    message_action: "oklch(0.460685 0.185347 4.099)",
    message_action_foreground: "oklch(0.901233 0.057189 343.694)",
    message_action_hover: "oklch(0.458754 0.184639 3.857)",
    code_background: "oklch(0.22813 0.020366 307.469)",
    code_foreground: "oklch(0.848703 0.064239 306.645)",
    search_match_background: "oklch(0.55 0.1 85)",
    search_match_foreground: "oklch(0.970151 0 0)",
    search_match_active_background: "oklch(0.774202 0.151946 74.331)",
    search_match_active_foreground: "oklch(0.216164 0.028283 77.423)",
    sidebar: "oklch(0.185778 0.019368 322.159)",
    sidebar_foreground: "oklch(0.967434 0.001326 286.375)",
    sidebar_muted_foreground: "oklch(0.880303 0.03077 342.696)",
    sidebar_control_surface: "oklch(0.23366 0.026081 338.196)",
    sidebar_row_hover: "oklch(0.23366 0.026081 338.196)",
    sidebar_row_active: "oklch(0.23366 0.026081 338.196)",
    sidebar_row_selected: "oklch(0.23366 0.026081 338.196)",
    sidebar_border: "oklch(0.269132 0.030766 351.067)",
    terminal_background: "oklch(0.22813 0.020366 307.469)",
    terminal_foreground: "oklch(0.980735 0.004092 301.426)",
    terminal_cursor: "oklch(0.591646 0.217985 0.584)",
    terminal_selection: "oklch(0.313674 0.030572 310.061)",
    terminal_scrollbar: "oklch(0.266817 0.02897 344.461)",
    terminal_scrollbar_hover: "oklch(0.360924 0.021469 316.83)",
};

/// `Grove` Light — exact transcription of `GROVE_THEME.colors`.
const GROVE_LIGHT: RawPalette = RawPalette {
    dark: false,
    kind: ThemeKind::Themed,
    canvas: "oklch(0.972369 0.005497 157.15)",
    chrome: "oklch(0.972369 0.005497 157.15)",
    toolbar: "oklch(0.972369 0.005497 157.15)",
    toolbar_foreground: "oklch(0.222003 0.03479 328.979)",
    toolbar_border: "oklch(0.909438 0.021521 164.612)",
    toolbar_control: "oklch(0.936464 0.014601 163.554)",
    toolbar_control_foreground: "oklch(0.222003 0.03479 328.979)",
    toolbar_control_hover: "oklch(0.909438 0.021521 164.612)",
    surface: "oklch(0.972369 0.005497 157.15)",
    surface_raised: "oklch(0.949276 0.004496 159.002)",
    surface_overlay: "oklch(0.932695 0.003778 160.944)",
    text: "oklch(0.222003 0.03479 328.979)",
    text_muted: "oklch(0.540472 0.014944 326.176)",
    border: "oklch(0.864831 0.01312 167.255)",
    input: "oklch(0.829746 0.016084 168.234)",
    focus: "oklch(0.523295 0.112292 158.089)",
    accent: "oklch(0.523295 0.112292 158.089)",
    accent_foreground: "oklch(0.990339 0.008411 325.64)",
    secondary: "oklch(0.936464 0.014601 163.554)",
    secondary_foreground: "oklch(0.222003 0.03479 328.979)",
    muted: "oklch(0.945455 0.012308 162.879)",
    muted_foreground: "oklch(0.527266 0.012309 320.683)",
    placeholder: "oklch(0.529681 0.01551 326.299)",
    secondary_label: "oklch(0.540472 0.014944 326.176)",
    icon_muted: "oklch(0.540472 0.014944 326.176)",
    error: "oklch(0.637823 0.237287 25.436)",
    error_foreground: "oklch(0.509494 0.208583 28.513)",
    error_surface: "oklch(0.936968 0.014243 26.295)",
    warning: "oklch(0.772406 0.172798 65.367)",
    warning_foreground: "oklch(0.545036 0.155019 45.359)",
    warning_surface: "oklch(0.953175 0.02009 93.379)",
    update: "oklch(0.523295 0.112292 158.089)",
    update_foreground: "oklch(0.388012 0.080082 158.768)",
    update_surface: "oklch(0.900411 0.02384 164.795)",
    accent_surface: "oklch(0.909438 0.021521 164.612)",
    accent_surface_foreground: "oklch(0.222003 0.03479 328.979)",
    message_surface: "oklch(0.891377 0.026164 164.929)",
    message_foreground: "oklch(0.222003 0.03479 328.979)",
    message_action: "oklch(0.535028 0.106403 77.549)",
    message_action_foreground: "oklch(0.990339 0.008411 325.64)",
    message_action_hover: "oklch(0.488753 0.096536 77.829)",
    code_background: "oklch(0.955888 0.004783 158.391)",
    code_foreground: "oklch(0.222003 0.03479 328.979)",
    search_match_background: "oklch(0.915 0.11 85)",
    search_match_foreground: "oklch(0.216164 0.028283 77.423)",
    search_match_active_background: "oklch(0.774202 0.151946 74.331)",
    search_match_active_foreground: "oklch(0.216164 0.028283 77.423)",
    sidebar: "oklch(0.936464 0.014601 163.554)",
    sidebar_foreground: "oklch(0.222003 0.03479 328.979)",
    sidebar_muted_foreground: "oklch(0.515606 0.011938 318.897)",
    sidebar_control_surface: "oklch(0.88585 0.011734 166.331)",
    sidebar_row_hover: "oklch(0.886676 0.027374 164.983)",
    sidebar_row_active: "oklch(0.85335 0.03597 165.158)",
    sidebar_row_selected: "oklch(0.836654 0.040284 165.149)",
    sidebar_border: "oklch(0.860274 0.010287 168.339)",
    terminal_background: "oklch(0.972369 0.005497 157.15)",
    terminal_foreground: "oklch(0.222003 0.03479 328.979)",
    terminal_cursor: "oklch(0.523295 0.112292 158.089)",
    terminal_selection: "oklch(0.891377 0.026164 164.929)",
    terminal_scrollbar: "oklch(0.824752 0.001392 294.641)",
    terminal_scrollbar_hover: "oklch(0.755495 0.004415 318.776)",
};

/// `Grove` Dark (`Appearance::Forest`) — exact transcription of `GROVE_THEME.variants.dark`.
const GROVE_DARK: RawPalette = RawPalette {
    dark: true,
    kind: ThemeKind::Themed,
    canvas: "oklch(0.260865 0.02152 162.75)",
    chrome: "oklch(0.260865 0.02152 162.75)",
    toolbar: "oklch(0.260865 0.02152 162.75)",
    toolbar_foreground: "oklch(0.990339 0.008411 325.64)",
    toolbar_border: "oklch(0.464636 0.066083 158.72)",
    toolbar_control: "oklch(0.380487 0.048313 159.608)",
    toolbar_control_foreground: "oklch(0.990339 0.008411 325.64)",
    toolbar_control_hover: "oklch(0.437021 0.060312 158.962)",
    surface: "oklch(0.260865 0.02152 162.75)",
    surface_raised: "oklch(0.363192 0.016572 165.32)",
    surface_overlay: "oklch(0.411828 0.014378 166.627)",
    text: "oklch(0.990339 0.008411 325.64)",
    text_muted: "oklch(0.666747 0.004239 187.292)",
    border: "oklch(0.457475 0.044046 160.971)",
    input: "oklch(0.519849 0.049896 160.863)",
    focus: "oklch(0.796228 0.133058 157.319)",
    accent: "oklch(0.796228 0.133058 157.319)",
    accent_foreground: "oklch(0.222003 0.03479 328.979)",
    secondary: "oklch(0.380487 0.048313 159.608)",
    secondary_foreground: "oklch(0.990339 0.008411 325.64)",
    muted: "oklch(0.339728 0.039456 160.274)",
    muted_foreground: "oklch(0.715427 0.010896 171.428)",
    placeholder: "oklch(0.739243 0.002222 223.225)",
    secondary_label: "oklch(0.666747 0.004239 187.292)",
    icon_muted: "oklch(0.666747 0.004239 187.292)",
    error: "oklch(0.655108 0.221148 23.473)",
    error_foreground: "oklch(0.704237 0.187511 22.228)",
    error_surface: "oklch(0.312773 0.02923 32.121)",
    warning: "oklch(0.772406 0.172798 65.367)",
    warning_foreground: "oklch(0.829017 0.171221 81.038)",
    warning_surface: "oklch(0.345524 0.046882 99.736)",
    update: "oklch(0.796228 0.133058 157.319)",
    update_foreground: "oklch(0.86276 0.089288 159.704)",
    update_surface: "oklch(0.448116 0.062637 158.86)",
    accent_surface: "oklch(0.437021 0.060312 158.962)",
    accent_surface_foreground: "oklch(0.990339 0.008411 325.64)",
    message_surface: "oklch(0.470111 0.067221 158.676)",
    message_foreground: "oklch(0.990339 0.008411 325.64)",
    message_action: "oklch(0.791603 0.129713 83.299)",
    message_action_foreground: "oklch(0.222003 0.03479 328.979)",
    message_action_hover: "oklch(0.815227 0.117902 84.21)",
    code_background: "oklch(0.312979 0.018942 164.082)",
    code_foreground: "oklch(0.990339 0.008411 325.64)",
    search_match_background: "oklch(0.55 0.1 85)",
    search_match_foreground: "oklch(0.970151 0 0)",
    search_match_active_background: "oklch(0.774202 0.151946 74.331)",
    search_match_active_foreground: "oklch(0.216164 0.028283 77.423)",
    sidebar: "oklch(0.309925 0.032827 160.944)",
    sidebar_foreground: "oklch(0.990339 0.008411 325.64)",
    sidebar_muted_foreground: "oklch(0.711387 0.007643 175.89)",
    sidebar_control_surface: "oklch(0.432727 0.024549 163.654)",
    sidebar_row_hover: "oklch(0.374959 0.047124 159.686)",
    sidebar_row_active: "oklch(0.41688 0.056069 159.165)",
    sidebar_row_selected: "oklch(0.437466 0.060406 158.958)",
    sidebar_border: "oklch(0.569253 0.015933 167.062)",
    terminal_background: "oklch(0.260865 0.02152 162.75)",
    terminal_foreground: "oklch(0.990339 0.008411 325.64)",
    terminal_cursor: "oklch(0.796228 0.133058 157.319)",
    terminal_selection: "oklch(0.464636 0.066083 158.72)",
    terminal_scrollbar: "oklch(0.594692 0.006862 176.022)",
    terminal_scrollbar_hover: "oklch(0.687968 0.00354 193.55)",
};

/// `Ocean` Light — exact transcription of `OCEAN_THEME.colors`.
const OCEAN_LIGHT: RawPalette = RawPalette {
    dark: false,
    kind: ThemeKind::Themed,
    canvas: "oklch(0.974199 0.002856 241.597)",
    chrome: "oklch(0.974199 0.002856 241.597)",
    toolbar: "oklch(0.974199 0.002856 241.597)",
    toolbar_foreground: "oklch(0.222003 0.03479 328.979)",
    toolbar_border: "oklch(0.91295 0.018827 241.836)",
    toolbar_control: "oklch(0.939254 0.01193 241.729)",
    toolbar_control_foreground: "oklch(0.222003 0.03479 328.979)",
    toolbar_control_hover: "oklch(0.91295 0.018827 241.836)",
    surface: "oklch(0.974199 0.002856 241.597)",
    surface_raised: "oklch(0.951058 0.002962 258.339)",
    surface_overlay: "oklch(0.934442 0.003181 269.1)",
    text: "oklch(0.222003 0.03479 328.979)",
    text_muted: "oklch(0.541555 0.017468 323.531)",
    border: "oklch(0.867646 0.013482 252.362)",
    input: "oklch(0.832939 0.017389 252.598)",
    focus: "oklch(0.536684 0.120219 247.01)",
    accent: "oklch(0.536684 0.120219 247.01)",
    accent_foreground: "oklch(0.990339 0.008411 325.64)",
    secondary: "oklch(0.939254 0.01193 241.729)",
    secondary_foreground: "oklch(0.222003 0.03479 328.979)",
    muted: "oklch(0.948004 0.009649 241.695)",
    muted_foreground: "oklch(0.528741 0.01828 313.823)",
    placeholder: "oklch(0.530733 0.01795 323.79)",
    secondary_label: "oklch(0.541555 0.017468 323.531)",
    icon_muted: "oklch(0.541555 0.017468 323.531)",
    error: "oklch(0.637823 0.237287 25.436)",
    error_foreground: "oklch(0.509494 0.208583 28.513)",
    error_surface: "oklch(0.938747 0.016377 7.186)",
    warning: "oklch(0.772406 0.172798 65.367)",
    warning_foreground: "oklch(0.546927 0.155556 45.359)",
    warning_surface: "oklch(0.954846 0.016009 81.731)",
    update: "oklch(0.536684 0.120219 247.01)",
    update_foreground: "oklch(0.397497 0.084999 246.523)",
    update_surface: "oklch(0.904165 0.021144 241.874)",
    accent_surface: "oklch(0.91295 0.018827 241.836)",
    accent_surface_foreground: "oklch(0.222003 0.03479 328.979)",
    message_surface: "oklch(0.895373 0.023469 241.913)",
    message_foreground: "oklch(0.222003 0.03479 328.979)",
    message_action: "oklch(0.493961 0.08175 201.584)",
    message_action_foreground: "oklch(0.990339 0.008411 325.64)",
    message_action_hover: "oklch(0.45151 0.074407 201.516)",
    code_background: "oklch(0.957684 0.002906 253.68)",
    code_foreground: "oklch(0.222003 0.03479 328.979)",
    search_match_background: "oklch(0.915 0.11 85)",
    search_match_foreground: "oklch(0.216164 0.028283 77.423)",
    search_match_active_background: "oklch(0.774202 0.151946 74.331)",
    search_match_active_foreground: "oklch(0.216164 0.028283 77.423)",
    sidebar: "oklch(0.939254 0.01193 241.729)",
    sidebar_foreground: "oklch(0.222003 0.03479 328.979)",
    sidebar_muted_foreground: "oklch(0.517366 0.018944 311.433)",
    sidebar_control_surface: "oklch(0.888479 0.011475 251.638)",
    sidebar_row_hover: "oklch(0.890798 0.024681 241.933)",
    sidebar_row_active: "oklch(0.858363 0.033325 242.089)",
    sidebar_row_selected: "oklch(0.842113 0.037689 242.174)",
    sidebar_border: "oklch(0.862823 0.011384 256.926)",
    terminal_background: "oklch(0.974199 0.002856 241.597)",
    terminal_foreground: "oklch(0.222003 0.03479 328.979)",
    terminal_cursor: "oklch(0.536684 0.120219 247.01)",
    terminal_selection: "oklch(0.895373 0.023469 241.913)",
    terminal_scrollbar: "oklch(0.826271 0.006191 305.456)",
    terminal_scrollbar_hover: "oklch(0.756866 0.008685 313.721)",
};

/// `Ocean` Dark — exact transcription of `OCEAN_THEME.variants.dark`.
const OCEAN_DARK: RawPalette = RawPalette {
    dark: true,
    kind: ThemeKind::Themed,
    canvas: "oklch(0.242641 0.024125 250.573)",
    chrome: "oklch(0.242641 0.024125 250.573)",
    toolbar: "oklch(0.242641 0.024125 250.573)",
    toolbar_foreground: "oklch(0.990339 0.008411 325.64)",
    toolbar_border: "oklch(0.439946 0.0561 243.479)",
    toolbar_control: "oklch(0.358725 0.043145 244.911)",
    toolbar_control_foreground: "oklch(0.990339 0.008411 325.64)",
    toolbar_control_hover: "oklch(0.413315 0.051874 243.855)",
    surface: "oklch(0.242641 0.024125 250.573)",
    surface_raised: "oklch(0.348439 0.019942 253.696)",
    surface_overlay: "oklch(0.398517 0.018232 255.72)",
    text: "oklch(0.990339 0.008411 325.64)",
    text_muted: "oklch(0.652227 0.01149 273.31)",
    border: "oklch(0.438653 0.039496 245.44)",
    input: "oklch(0.500905 0.043574 244.781)",
    focus: "oklch(0.758933 0.105833 241.548)",
    accent: "oklch(0.758933 0.105833 241.548)",
    accent_foreground: "oklch(0.222003 0.03479 328.979)",
    secondary: "oklch(0.358725 0.043145 244.911)",
    secondary_foreground: "oklch(0.990339 0.008411 325.64)",
    muted: "oklch(0.319287 0.036766 246.065)",
    muted_foreground: "oklch(0.691936 0.016294 261.588)",
    placeholder: "oklch(0.721641 0.010192 281.271)",
    secondary_label: "oklch(0.652227 0.01149 273.31)",
    icon_muted: "oklch(0.652227 0.01149 273.31)",
    error: "oklch(0.655108 0.221148 23.473)",
    error_foreground: "oklch(0.702184 0.189226 22.228)",
    error_surface: "oklch(0.298933 0.036443 350.094)",
    warning: "oklch(0.772406 0.172798 65.367)",
    warning_foreground: "oklch(0.829017 0.171221 81.038)",
    warning_surface: "oklch(0.329449 0.028712 84.495)",
    update: "oklch(0.758933 0.105833 241.548)",
    update_foreground: "oklch(0.840844 0.069217 240.151)",
    update_surface: "oklch(0.424017 0.053575 243.695)",
    accent_surface: "oklch(0.413315 0.051874 243.855)",
    accent_surface_foreground: "oklch(0.990339 0.008411 325.64)",
    message_surface: "oklch(0.445224 0.056936 243.413)",
    message_foreground: "oklch(0.990339 0.008411 325.64)",
    message_action: "oklch(0.793363 0.105022 199.893)",
    message_action_foreground: "oklch(0.222003 0.03479 328.979)",
    message_action_hover: "oklch(0.815308 0.096174 199.862)",
    code_background: "oklch(0.29661 0.021883 251.968)",
    code_foreground: "oklch(0.990339 0.008411 325.64)",
    search_match_background: "oklch(0.55 0.1 85)",
    search_match_foreground: "oklch(0.970151 0 0)",
    search_match_active_background: "oklch(0.774202 0.151946 74.331)",
    search_match_active_foreground: "oklch(0.216164 0.028283 77.423)",
    sidebar: "oklch(0.290387 0.032043 247.274)",
    sidebar_foreground: "oklch(0.990339 0.008411 325.64)",
    sidebar_muted_foreground: "oklch(0.69099 0.01395 266.424)",
    sidebar_control_surface: "oklch(0.417822 0.02535 250.162)",
    sidebar_row_hover: "oklch(0.353381 0.042285 245.043)",
    sidebar_row_active: "oklch(0.393878 0.048778 244.179)",
    sidebar_row_selected: "oklch(0.413744 0.051943 243.848)",
    sidebar_border: "oklch(0.55859 0.019001 256.223)",
    terminal_background: "oklch(0.242641 0.024125 250.573)",
    terminal_foreground: "oklch(0.990339 0.008411 325.64)",
    terminal_cursor: "oklch(0.758933 0.105833 241.548)",
    terminal_selection: "oklch(0.439946 0.0561 243.479)",
    terminal_scrollbar: "oklch(0.58613 0.012959 267.22)",
    terminal_scrollbar_hover: "oklch(0.681569 0.010909 276.465)",
};

/// `Ember` Light — exact transcription of `EMBER_THEME.colors`.
const EMBER_LIGHT: RawPalette = RawPalette {
    dark: false,
    kind: ThemeKind::Themed,
    canvas: "oklch(0.976527 0.002685 60.725)",
    chrome: "oklch(0.976527 0.002685 60.725)",
    toolbar: "oklch(0.976527 0.002685 60.725)",
    toolbar_foreground: "oklch(0.222003 0.03479 328.979)",
    toolbar_border: "oklch(0.916502 0.01832 49.597)",
    toolbar_control: "oklch(0.942267 0.01151 50.785)",
    toolbar_control_foreground: "oklch(0.222003 0.03479 328.979)",
    toolbar_control_hover: "oklch(0.916502 0.01832 49.597)",
    surface: "oklch(0.976527 0.002685 60.725)",
    surface_raised: "oklch(0.953321 0.002701 42.266)",
    surface_overlay: "oklch(0.936659 0.002879 29.96)",
    text: "oklch(0.222003 0.03479 328.979)",
    text_muted: "oklch(0.543023 0.017316 331.964)",
    border: "oklch(0.870631 0.013204 39.431)",
    input: "oklch(0.836213 0.017153 38.661)",
    focus: "oklch(0.552831 0.129438 44.656)",
    accent: "oklch(0.552831 0.129438 44.656)",
    accent_foreground: "oklch(0.990339 0.008411 325.64)",
    secondary: "oklch(0.942267 0.01151 50.785)",
    secondary_foreground: "oklch(0.222003 0.03479 328.979)",
    muted: "oklch(0.950842 0.009273 51.528)",
    muted_foreground: "oklch(0.530413 0.018453 341.181)",
    placeholder: "oklch(0.532339 0.017796 331.748)",
    secondary_label: "oklch(0.543023 0.017316 331.964)",
    icon_muted: "oklch(0.543023 0.017316 331.964)",
    error: "oklch(0.637823 0.237287 25.436)",
    error_foreground: "oklch(0.509494 0.208583 28.513)",
    error_surface: "oklch(0.941094 0.019938 19.375)",
    warning: "oklch(0.772406 0.172798 65.367)",
    warning_foreground: "oklch(0.549154 0.156188 45.359)",
    warning_surface: "oklch(0.957148 0.020843 76.702)",
    update: "oklch(0.552831 0.129438 44.656)",
    update_foreground: "oklch(0.408647 0.091207 45.037)",
    update_surface: "oklch(0.907902 0.020621 49.36)",
    accent_surface: "oklch(0.916502 0.01832 49.597)",
    accent_surface_foreground: "oklch(0.222003 0.03479 328.979)",
    message_surface: "oklch(0.899296 0.022939 49.163)",
    message_foreground: "oklch(0.222003 0.03479 328.979)",
    message_action: "oklch(0.516323 0.161628 24.82)",
    message_action_foreground: "oklch(0.990339 0.008411 325.64)",
    message_action_hover: "oklch(0.471223 0.145843 24.688)",
    code_background: "oklch(0.959965 0.002668 47.512)",
    code_foreground: "oklch(0.222003 0.03479 328.979)",
    search_match_background: "oklch(0.915 0.11 85)",
    search_match_foreground: "oklch(0.216164 0.028283 77.423)",
    search_match_active_background: "oklch(0.774202 0.151946 74.331)",
    search_match_active_foreground: "oklch(0.216164 0.028283 77.423)",
    sidebar: "oklch(0.942267 0.01151 50.785)",
    sidebar_foreground: "oklch(0.222003 0.03479 328.979)",
    sidebar_muted_foreground: "oklch(0.519146 0.019214 343.427)",
    sidebar_control_surface: "oklch(0.891332 0.011179 40.596)",
    sidebar_row_hover: "oklch(0.894819 0.024151 49.073)",
    sidebar_row_active: "oklch(0.863104 0.032855 48.586)",
    sidebar_row_selected: "oklch(0.84723 0.037292 48.403)",
    sidebar_border: "oklch(0.865593 0.011154 35.246)",
    terminal_background: "oklch(0.976527 0.002685 60.725)",
    terminal_foreground: "oklch(0.222003 0.03479 328.979)",
    terminal_cursor: "oklch(0.552831 0.129438 44.656)",
    terminal_selection: "oklch(0.899296 0.022939 49.163)",
    terminal_scrollbar: "oklch(0.828185 0.005884 349.533)",
    terminal_scrollbar_hover: "oklch(0.758584 0.008423 341.16)",
};

/// `Ember` Dark — exact transcription of `EMBER_THEME.variants.dark`.
const EMBER_DARK: RawPalette = RawPalette {
    dark: true,
    kind: ThemeKind::Themed,
    canvas: "oklch(0.245899 0.019144 42.044)",
    chrome: "oklch(0.245899 0.019144 42.044)",
    toolbar: "oklch(0.245899 0.019144 42.044)",
    toolbar_foreground: "oklch(0.990339 0.008411 325.64)",
    toolbar_border: "oklch(0.442681 0.0608 50.795)",
    toolbar_control: "oklch(0.361499 0.044052 49.515)",
    toolbar_control_foreground: "oklch(0.990339 0.008411 325.64)",
    toolbar_control_hover: "oklch(0.416048 0.055354 50.484)",
    surface: "oklch(0.245899 0.019144 42.044)",
    surface_raised: "oklch(0.351262 0.01565 37.592)",
    surface_overlay: "oklch(0.401111 0.014308 34.896)",
    text: "oklch(0.990339 0.008411 325.64)",
    text_muted: "oklch(0.654017 0.009505 13.287)",
    border: "oklch(0.44099 0.040202 48.807)",
    input: "oklch(0.503003 0.045721 49.44)",
    focus: "oklch(0.762174 0.124117 52.082)",
    accent: "oklch(0.762174 0.124117 52.082)",
    accent_foreground: "oklch(0.222003 0.03479 328.979)",
    secondary: "oklch(0.361499 0.044052 49.515)",
    secondary_foreground: "oklch(0.990339 0.008411 325.64)",
    muted: "oklch(0.322144 0.03574 48.309)",
    muted_foreground: "oklch(0.692479 0.015227 30.963)",
    placeholder: "oklch(0.723533 0.008741 4.515)",
    secondary_label: "oklch(0.654017 0.009505 13.287)",
    icon_muted: "oklch(0.654017 0.009505 13.287)",
    error: "oklch(0.655108 0.221148 23.473)",
    error_foreground: "oklch(0.702184 0.189226 22.228)",
    error_surface: "oklch(0.310955 0.059624 24.334)",
    warning: "oklch(0.772406 0.172798 65.367)",
    warning_foreground: "oklch(0.829017 0.171221 81.038)",
    warning_surface: "oklch(0.339137 0.055638 66.911)",
    update: "oklch(0.762174 0.124117 52.082)",
    update_foreground: "oklch(0.841456 0.079585 53.521)",
    update_surface: "oklch(0.426749 0.057547 50.618)",
    accent_surface: "oklch(0.416048 0.055354 50.484)",
    accent_surface_foreground: "oklch(0.990339 0.008411 325.64)",
    message_surface: "oklch(0.447961 0.061874 50.849)",
    message_foreground: "oklch(0.990339 0.008411 325.64)",
    message_action: "oklch(0.747955 0.135578 29.432)",
    message_action_foreground: "oklch(0.222003 0.03479 328.979)",
    message_action_hover: "oklch(0.775116 0.117953 29.014)",
    code_background: "oklch(0.299662 0.017229 39.973)",
    code_foreground: "oklch(0.990339 0.008411 325.64)",
    search_match_background: "oklch(0.55 0.1 85)",
    search_match_foreground: "oklch(0.970151 0 0)",
    search_match_active_background: "oklch(0.774202 0.151946 74.331)",
    search_match_active_foreground: "oklch(0.216164 0.028283 77.423)",
    sidebar: "oklch(0.293349 0.029554 46.882)",
    sidebar_foreground: "oklch(0.990339 0.008411 325.64)",
    sidebar_muted_foreground: "oklch(0.691874 0.012538 24.638)",
    sidebar_control_surface: "oklch(0.420227 0.022893 43.226)",
    sidebar_row_hover: "oklch(0.356163 0.042933 49.385)",
    sidebar_row_active: "oklch(0.396617 0.051353 50.201)",
    sidebar_row_selected: "oklch(0.416477 0.055442 50.489)",
    sidebar_border: "oklch(0.560372 0.016998 36.179)",
    terminal_background: "oklch(0.245899 0.019144 42.044)",
    terminal_foreground: "oklch(0.990339 0.008411 325.64)",
    terminal_cursor: "oklch(0.762174 0.124117 52.082)",
    terminal_selection: "oklch(0.442681 0.0608 50.795)",
    terminal_scrollbar: "oklch(0.587861 0.010463 20.444)",
    terminal_scrollbar_hover: "oklch(0.682876 0.009156 9.796)",
};

/// `Iris` Light — exact transcription of `IRIS_THEME.colors`.
const IRIS_LIGHT: RawPalette = RawPalette {
    dark: false,
    kind: ThemeKind::Themed,
    canvas: "oklch(0.976531 0.003855 303.226)",
    chrome: "oklch(0.976531 0.003855 303.226)",
    toolbar: "oklch(0.976531 0.003855 303.226)",
    toolbar_foreground: "oklch(0.222003 0.03479 328.979)",
    toolbar_border: "oklch(0.914882 0.022965 299.986)",
    toolbar_control: "oklch(0.941387 0.014687 300.474)",
    toolbar_control_foreground: "oklch(0.222003 0.03479 328.979)",
    toolbar_control_hover: "oklch(0.914882 0.022965 299.986)",
    surface: "oklch(0.976531 0.003855 303.226)",
    surface_raised: "oklch(0.953326 0.004536 307.676)",
    surface_overlay: "oklch(0.936665 0.005041 310.132)",
    text: "oklch(0.222003 0.03479 328.979)",
    text_muted: "oklch(0.543042 0.018894 325.652)",
    border: "oklch(0.869608 0.018226 303.859)",
    input: "oklch(0.834773 0.023405 303.676)",
    focus: "oklch(0.525348 0.15373 294.176)",
    accent: "oklch(0.525348 0.15373 294.176)",
    accent_foreground: "oklch(0.990339 0.008411 325.64)",
    secondary: "oklch(0.941387 0.014687 300.474)",
    secondary_foreground: "oklch(0.222003 0.03479 328.979)",
    muted: "oklch(0.950194 0.011956 300.733)",
    muted_foreground: "oklch(0.529955 0.022319 321.556)",
    placeholder: "oklch(0.532177 0.019333 325.784)",
    secondary_label: "oklch(0.543042 0.018894 325.652)",
    icon_muted: "oklch(0.543042 0.018894 325.652)",
    error: "oklch(0.637823 0.237287 25.436)",
    error_foreground: "oklch(0.509494 0.208583 28.513)",
    error_surface: "oklch(0.941043 0.019582 4.235)",
    warning: "oklch(0.772406 0.172798 65.367)",
    warning_foreground: "oklch(0.549154 0.156188 45.359)",
    warning_surface: "oklch(0.957054 0.016197 69.932)",
    update: "oklch(0.525348 0.15373 294.176)",
    update_foreground: "oklch(0.389926 0.10825 294.547)",
    update_surface: "oklch(0.90602 0.025754 299.867)",
    accent_surface: "oklch(0.914882 0.022965 299.986)",
    accent_surface_foreground: "oklch(0.222003 0.03479 328.979)",
    message_surface: "oklch(0.897143 0.028558 299.758)",
    message_foreground: "oklch(0.222003 0.03479 328.979)",
    message_action: "oklch(0.516084 0.185229 340.776)",
    message_action_foreground: "oklch(0.990339 0.008411 325.64)",
    message_action_hover: "oklch(0.471003 0.16748 340.687)",
    code_background: "oklch(0.95997 0.004338 306.542)",
    code_foreground: "oklch(0.222003 0.03479 328.979)",
    search_match_background: "oklch(0.915 0.11 85)",
    search_match_foreground: "oklch(0.216164 0.028283 77.423)",
    search_match_active_background: "oklch(0.774202 0.151946 74.331)",
    search_match_active_foreground: "oklch(0.216164 0.028283 77.423)",
    sidebar: "oklch(0.941387 0.014687 300.474)",
    sidebar_foreground: "oklch(0.222003 0.03479 328.979)",
    sidebar_muted_foreground: "oklch(0.518417 0.023683 320.681)",
    sidebar_control_surface: "oklch(0.890512 0.0155 303.803)",
    sidebar_row_hover: "oklch(0.892522 0.030022 299.704)",
    sidebar_row_active: "oklch(0.85971 0.040501 299.36)",
    sidebar_row_selected: "oklch(0.843236 0.045818 299.198)",
    sidebar_border: "oklch(0.864805 0.015938 305.371)",
    terminal_background: "oklch(0.976531 0.003855 303.226)",
    terminal_foreground: "oklch(0.222003 0.03479 328.979)",
    terminal_cursor: "oklch(0.525348 0.15373 294.176)",
    terminal_selection: "oklch(0.897143 0.028558 299.758)",
    terminal_scrollbar: "oklch(0.828195 0.008526 318.858)",
    terminal_scrollbar_hover: "oklch(0.758596 0.010892 321.538)",
};

/// `Iris` Dark — exact transcription of `IRIS_THEME.variants.dark`.
const IRIS_DARK: RawPalette = RawPalette {
    dark: true,
    kind: ThemeKind::Themed,
    canvas: "oklch(0.225975 0.031062 293.741)",
    chrome: "oklch(0.225975 0.031062 293.741)",
    toolbar: "oklch(0.225975 0.031062 293.741)",
    toolbar_foreground: "oklch(0.990339 0.008411 325.64)",
    toolbar_border: "oklch(0.395417 0.085554 294.182)",
    toolbar_control: "oklch(0.325405 0.063614 294.23)",
    toolbar_control_foreground: "oklch(0.990339 0.008411 325.64)",
    toolbar_control_hover: "oklch(0.372436 0.07841 294.204)",
    surface: "oklch(0.225975 0.031062 293.741)",
    surface_raised: "oklch(0.335291 0.026008 296.394)",
    surface_overlay: "oklch(0.386739 0.024023 297.509)",
    text: "oklch(0.990339 0.008411 325.64)",
    text_muted: "oklch(0.640465 0.016197 304.171)",
    border: "oklch(0.40874 0.058536 295.893)",
    input: "oklch(0.46756 0.065775 296.265)",
    focus: "oklch(0.671712 0.169136 293.929)",
    accent: "oklch(0.671712 0.169136 293.929)",
    accent_foreground: "oklch(0.222003 0.03479 328.979)",
    secondary: "oklch(0.325405 0.063614 294.23)",
    secondary_foreground: "oklch(0.990339 0.008411 325.64)",
    muted: "oklch(0.291515 0.05276 294.209)",
    muted_foreground: "oklch(0.663321 0.025932 301.862)",
    placeholder: "oklch(0.706249 0.014508 306.607)",
    secondary_label: "oklch(0.640465 0.016197 304.171)",
    icon_muted: "oklch(0.640465 0.016197 304.171)",
    error: "oklch(0.655108 0.221148 23.473)",
    error_foreground: "oklch(0.702184 0.189226 22.228)",
    error_surface: "oklch(0.291658 0.054707 352.238)",
    warning: "oklch(0.772406 0.172798 65.367)",
    warning_foreground: "oklch(0.829017 0.171221 81.038)",
    warning_surface: "oklch(0.318952 0.033845 51.646)",
    update: "oklch(0.671712 0.169136 293.929)",
    update_foreground: "oklch(0.785032 0.108439 296.344)",
    update_surface: "oklch(0.381668 0.081286 294.195)",
    accent_surface: "oklch(0.372436 0.07841 294.204)",
    accent_surface_foreground: "oklch(0.990339 0.008411 325.64)",
    message_surface: "oklch(0.399975 0.086965 294.177)",
    message_foreground: "oklch(0.990339 0.008411 325.64)",
    message_action: "oklch(0.789904 0.130063 337.621)",
    message_action_foreground: "oklch(0.222003 0.03479 328.979)",
    message_action_hover: "oklch(0.813537 0.114101 337.23)",
    code_background: "oklch(0.281873 0.028308 295.193)",
    code_foreground: "oklch(0.990339 0.008411 325.64)",
    search_match_background: "oklch(0.55 0.1 85)",
    search_match_foreground: "oklch(0.970151 0 0)",
    search_match_active_background: "oklch(0.774202 0.151946 74.331)",
    search_match_active_foreground: "oklch(0.216164 0.028283 77.423)",
    sidebar: "oklch(0.266743 0.044689 294.138)",
    sidebar_foreground: "oklch(0.990339 0.008411 325.64)",
    sidebar_muted_foreground: "oklch(0.668773 0.021522 302.949)",
    sidebar_control_surface: "oklch(0.399977 0.035678 297.031)",
    sidebar_row_hover: "oklch(0.320808 0.062152 294.23)",
    sidebar_row_active: "oklch(0.355677 0.073167 294.217)",
    sidebar_row_selected: "oklch(0.372806 0.078525 294.203)",
    sidebar_border: "oklch(0.545895 0.027522 299.871)",
    terminal_background: "oklch(0.225975 0.031062 293.741)",
    terminal_foreground: "oklch(0.990339 0.008411 325.64)",
    terminal_cursor: "oklch(0.671712 0.169136 293.929)",
    terminal_selection: "oklch(0.395417 0.085554 294.182)",
    terminal_scrollbar: "oklch(0.578663 0.017888 302.229)",
    terminal_scrollbar_hover: "oklch(0.676012 0.015271 305.433)",
};

// ============================================================================
// OKLCH & sRGB color math — 1:1 port of `refrence/t3code/apps/web/src/themePalette.ts`
// ============================================================================

#[derive(Clone, Copy, Debug)]
struct Rgb {
    r: f64,
    g: f64,
    b: f64,
}

#[derive(Clone, Copy, Debug)]
struct Oklch {
    l: f64,
    c: f64,
    h: f64,
}

const THEME_LIGHT_FOREGROUND: Rgb = Rgb {
    r: 255.0,
    g: 250.0,
    b: 255.0,
};
const THEME_DARK_FOREGROUND: Rgb = Rgb {
    r: 36.0,
    g: 21.0,
    b: 35.0,
};
const THEME_WHITE_FOREGROUND: Rgb = Rgb {
    r: 255.0,
    g: 255.0,
    b: 255.0,
};
const THEME_BLACK_FOREGROUND: Rgb = Rgb {
    r: 0.0,
    g: 0.0,
    b: 0.0,
};

const STANDARD_LIGHT_MUTED_CONTRAST: f64 = 4.705;
const STANDARD_DARK_MUTED_CONTRAST: f64 = 5.082;

fn rgb_to_iced(rgb: Rgb, alpha: f64) -> Color {
    Color::from_rgba(
        (rgb.r.clamp(0.0, 255.0) / 255.0) as f32,
        (rgb.g.clamp(0.0, 255.0) / 255.0) as f32,
        (rgb.b.clamp(0.0, 255.0) / 255.0) as f32,
        alpha.clamp(0.0, 1.0) as f32,
    )
}

fn iced_to_rgb(color: Color) -> Rgb {
    Rgb {
        r: (color.r.clamp(0.0, 1.0) as f64) * 255.0,
        g: (color.g.clamp(0.0, 1.0) as f64) * 255.0,
        b: (color.b.clamp(0.0, 1.0) as f64) * 255.0,
    }
}

fn mix_rgb(base: Rgb, overlay: Rgb, amount: f64) -> Rgb {
    Rgb {
        r: base.r + (overlay.r - base.r) * amount,
        g: base.g + (overlay.g - base.g) * amount,
        b: base.b + (overlay.b - base.b) * amount,
    }
}

fn srgb_channel_to_linear(channel: f64) -> f64 {
    let c = (channel / 255.0).clamp(0.0, 1.0);
    if c <= 0.040_45 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_channel_to_srgb(channel: f64, round: bool) -> f64 {
    let c = if channel <= 0.003_130_8 {
        channel * 12.92
    } else {
        1.055 * channel.powf(1.0 / 2.4) - 0.055
    };
    let srgb = c.clamp(0.0, 1.0) * 255.0;
    if round { srgb.round() } else { srgb }
}

fn rgb_relative_luminance(color: Rgb) -> f64 {
    let linearize = |channel: f64| {
        let normalized = (channel / 255.0).clamp(0.0, 1.0);
        if normalized <= 0.039_28 {
            normalized / 12.92
        } else {
            ((normalized + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linearize(color.r) + 0.7152 * linearize(color.g) + 0.0722 * linearize(color.b)
}

fn rgb_contrast_ratio(first: Rgb, second: Rgb) -> f64 {
    let l1 = rgb_relative_luminance(first);
    let l2 = rgb_relative_luminance(second);
    let lighter = l1.max(l2);
    let darker = l1.min(l2);
    (lighter + 0.05) / (darker + 0.05)
}

fn rgb_to_oklch(color: Rgb) -> Oklch {
    let r = srgb_channel_to_linear(color.r);
    let g = srgb_channel_to_linear(color.g);
    let b = srgb_channel_to_linear(color.b);
    let l = (0.412_221_470_8 * r + 0.536_332_536_3 * g + 0.051_445_992_9 * b).cbrt();
    let m = (0.211_903_498_2 * r + 0.680_699_545_1 * g + 0.107_396_956_6 * b).cbrt();
    let s = (0.088_302_461_9 * r + 0.281_718_837_6 * g + 0.629_978_700_5 * b).cbrt();
    let lightness = 0.210_454_255_3 * l + 0.793_617_785 * m - 0.004_072_046_8 * s;
    let a = 1.977_998_495_1 * l - 2.428_592_205 * m + 0.450_593_709_9 * s;
    let bb = 0.025_904_037_1 * l + 0.782_771_766_2 * m - 0.808_675_766 * s;
    Oklch {
        l: lightness,
        c: a.hypot(bb),
        h: bb.atan2(a).to_degrees(),
    }
}

fn oklch_to_linear_rgb_unclamped(color: Oklch) -> (f64, f64, f64) {
    let hr = color.h.to_radians();
    let a = color.c * hr.cos();
    let bb = color.c * hr.sin();
    let l = (color.l + 0.396_337_777_4 * a + 0.215_803_757_3 * bb).powi(3);
    let m = (color.l - 0.105_561_345_8 * a - 0.063_854_172_8 * bb).powi(3);
    let s = (color.l - 0.089_484_177_5 * a - 1.291_485_548 * bb).powi(3);
    (
        4.076_741_662_1 * l - 3.307_711_591_3 * m + 0.230_969_929_2 * s,
        -1.268_438_004_6 * l + 2.609_757_401_1 * m - 0.341_319_396_5 * s,
        -0.004_196_086_3 * l - 0.703_418_614_7 * m + 1.707_614_701 * s,
    )
}

fn map_oklch_to_srgb_gamut(color: Oklch) -> Oklch {
    let is_in_gamut = |c: f64| {
        let (r, g, b) = oklch_to_linear_rgb_unclamped(Oklch { c, ..color });
        [r, g, b]
            .into_iter()
            .all(|channel| (-0.0001..=1.0001).contains(&channel))
    };
    if is_in_gamut(color.c) {
        return color;
    }
    let mut low = 0.0_f64;
    let mut high = color.c;
    let resolution = 0.000_001_f64;
    let steps = ((color.c.max(resolution).log2() - resolution.log2()).ceil() as usize).max(1);
    for _ in 0..steps {
        let mid = (low + high) * 0.5;
        if is_in_gamut(mid) {
            low = mid;
        } else {
            high = mid;
        }
    }
    Oklch { c: low, ..color }
}

fn oklch_to_rgb(color: Oklch, round: bool) -> Rgb {
    let (r, g, b) = oklch_to_linear_rgb_unclamped(map_oklch_to_srgb_gamut(color));
    Rgb {
        r: linear_channel_to_srgb(r, round),
        g: linear_channel_to_srgb(g, round),
        b: linear_channel_to_srgb(b, round),
    }
}

fn oklch_to_iced(color: Oklch, alpha: f64) -> Color {
    rgb_to_iced(oklch_to_rgb(color, false), alpha)
}

fn solve_oklch_lightness(base: Oklch, against: &[Rgb], min_contrast: f64, lighter: bool) -> Oklch {
    let contrast_of = |candidate: Oklch| {
        let rgb = oklch_to_rgb(candidate, true);
        against
            .iter()
            .map(|surface| rgb_contrast_ratio(rgb, *surface))
            .fold(f64::INFINITY, f64::min)
    };
    if contrast_of(base) >= min_contrast {
        return base;
    }
    let mut low = if lighter { base.l } else { 0.0 };
    let mut high = if lighter { 1.0 } else { base.l };
    for _ in 0..18 {
        let mid = (low + high) * 0.5;
        let candidate = Oklch { l: mid, ..base };
        if contrast_of(candidate) >= min_contrast {
            if lighter {
                high = mid;
            } else {
                low = mid;
            }
        } else if lighter {
            low = mid;
        } else {
            high = mid;
        }
    }
    Oklch {
        l: if lighter { high } else { low },
        ..base
    }
}

fn readable_theme_foreground(background: Rgb) -> Rgb {
    let light_contrast = rgb_contrast_ratio(background, THEME_LIGHT_FOREGROUND);
    let dark_contrast = rgb_contrast_ratio(background, THEME_DARK_FOREGROUND);
    if light_contrast.max(dark_contrast) >= 4.5 {
        return if light_contrast >= dark_contrast {
            THEME_LIGHT_FOREGROUND
        } else {
            THEME_DARK_FOREGROUND
        };
    }
    if rgb_contrast_ratio(background, THEME_WHITE_FOREGROUND)
        >= rgb_contrast_ratio(background, THEME_BLACK_FOREGROUND)
    {
        THEME_WHITE_FOREGROUND
    } else {
        THEME_BLACK_FOREGROUND
    }
}

fn readable_theme_text(background: Rgb, foreground: Rgb, amount: f64, min_ratio: f64) -> Rgb {
    let softened = mix_rgb(foreground, background, amount);
    if rgb_contrast_ratio(softened, background) >= min_ratio {
        return softened;
    }
    let mut readable = foreground;
    let mut lower = 0.0_f64;
    let mut upper = amount;
    for _ in 0..12 {
        let candidate_amount = (lower + upper) * 0.5;
        let candidate = mix_rgb(foreground, background, candidate_amount);
        if rgb_contrast_ratio(candidate, background) >= min_ratio {
            readable = candidate;
            lower = candidate_amount;
        } else {
            upper = candidate_amount;
        }
    }
    readable
}

fn standard_muted_theme_text(background: Rgb, foreground: Rgb) -> Rgb {
    let target = if rgb_relative_luminance(background) < 0.179 {
        STANDARD_DARK_MUTED_CONTRAST
    } else {
        STANDARD_LIGHT_MUTED_CONTRAST
    };
    readable_theme_text(background, foreground, 1.0, target)
}

/// Generates a complete 56-role theme palette from a seed `canvas` and `accent` color,
/// matching `createVividThemeColors` in `refrence/t3code/apps/web/src/themePalette.ts`.
pub(crate) fn create_vivid_theme_palette(
    dark_hint: bool,
    canvas_color: Color,
    accent_color: Color,
) -> ThemePalette {
    let canvas_rgb = iced_to_rgb(canvas_color);
    let accent_rgb = iced_to_rgb(accent_color);
    let canvas = rgb_to_oklch(canvas_rgb);
    let accent = rgb_to_oklch(accent_rgb);
    let dark = rgb_relative_luminance(canvas_rgb) < 0.179;
    let hue = if accent.c < 0.02 { canvas.h } else { accent.h };
    let tint_c = (accent.c * 0.22).clamp(0.008, 0.045);
    let step = if dark { 1.0 } else { -1.0 };

    let surface_at = |delta_l: f64, chroma: f64| Oklch {
        l: (canvas.l + step * delta_l).clamp(0.05, 0.98),
        c: chroma,
        h: hue,
    };

    let text_base = Oklch {
        l: if dark { 0.95 } else { 0.2 },
        c: (accent.c * 0.25).min(0.035),
        h: hue,
    };
    let text = solve_oklch_lightness(text_base, &[canvas_rgb], 7.0, dark);
    let text_rgb = oklch_to_rgb(text, true);
    let text_muted_rgb = standard_muted_theme_text(canvas_rgb, text_rgb);

    let action = Oklch {
        l: (accent.l + if dark { 0.06 } else { -0.02 }).clamp(0.35, 0.85),
        c: (accent.c * 0.9).max(0.06),
        h: (hue + 50.0).rem_euclid(360.0),
    };
    let action_rgb = oklch_to_rgb(action, true);
    let action_fg = readable_theme_foreground(action_rgb);
    let accent_fg = readable_theme_foreground(accent_rgb);

    let sidebar = surface_at(0.045, tint_c * 1.4);
    let sidebar_rgb = oklch_to_rgb(sidebar, true);
    let surface = surface_at(0.015, tint_c);
    let surface_raised = surface_at(0.05, tint_c);
    let surface_raised_rgb = oklch_to_rgb(surface_raised, true);
    let surface_overlay = surface_at(0.075, tint_c);
    let border = surface_at(if dark { 0.16 } else { 0.12 }, (accent.c * 0.35).min(0.07));
    let input = surface_at(if dark { 0.21 } else { 0.16 }, (accent.c * 0.4).min(0.08));
    let secondary = surface_at(if dark { 0.1 } else { 0.06 }, (accent.c * 0.5).min(0.09));
    let secondary_rgb = oklch_to_rgb(secondary, true);
    let muted = surface_at(if dark { 0.06 } else { 0.04 }, (accent.c * 0.35).min(0.06));
    let muted_rgb = oklch_to_rgb(muted, true);
    let accent_surface = surface_at(if dark { 0.13 } else { 0.08 }, (accent.c * 0.55).min(0.11));
    let accent_surface_rgb = oklch_to_rgb(accent_surface, true);
    let message_surface = surface_at(if dark { 0.16 } else { 0.1 }, (accent.c * 0.6).min(0.13));
    let message_surface_rgb = oklch_to_rgb(message_surface, true);
    let code_background = surface_at(0.035, tint_c * 0.8);
    let update_surface = surface_at(if dark { 0.14 } else { 0.09 }, (accent.c * 0.55).min(0.12));

    let foreground_on = |surface_rgb: Rgb| {
        oklch_to_iced(
            solve_oklch_lightness(text_base, &[surface_rgb], 4.6, dark),
            1.0,
        )
    };
    let muted_foreground = rgb_to_iced(readable_theme_text(muted_rgb, text_rgb, 1.0, 4.6), 1.0);
    let placeholder = rgb_to_iced(
        readable_theme_text(surface_raised_rgb, text_rgb, 1.0, 4.6),
        1.0,
    );

    let search_match = oklch_to_rgb(surface_at(0.22, accent.c.min(0.12)), true);
    let search_match_active = oklch_to_rgb(surface_at(0.4, accent.c.min(0.18)), true);
    let action_hover = Oklch {
        l: (action.l + if dark { 0.06 } else { -0.06 }).clamp(0.0, 1.0),
        ..action
    };

    // Standard status colors adapted to `canvas_rgb`.
    let (std_error, std_error_fg, std_warning, std_warning_fg) = if dark {
        ("#fb414a", "#ff6467", "#fe9a00", "#ffb900")
    } else {
        ("#fb2c36", "#c10007", "#fe9a00", "#bb4d00")
    };
    let status_mix = if dark { 0.16 } else { 0.08 };
    let error_color = parse_color(std_error).unwrap_or(Color::BLACK);
    let warning_color = parse_color(std_warning).unwrap_or(Color::BLACK);
    let error_surface_rgb = mix_rgb(canvas_rgb, iced_to_rgb(error_color), status_mix);
    let warning_surface_rgb = mix_rgb(canvas_rgb, iced_to_rgb(warning_color), status_mix);
    let readable_status = |raw: &str, surface_rgb: Rgb| {
        let parsed = parse_color(raw).unwrap_or(error_color);
        oklch_to_iced(
            solve_oklch_lightness(rgb_to_oklch(iced_to_rgb(parsed)), &[surface_rgb], 4.6, dark),
            1.0,
        )
    };

    let canvas_iced = rgb_to_iced(canvas_rgb, 1.0);
    let text_iced = rgb_to_iced(text_rgb, 1.0);
    let text_muted_iced = rgb_to_iced(text_muted_rgb, 1.0);
    let accent_iced = rgb_to_iced(accent_rgb, 1.0);

    let _ = dark_hint;
    ThemePalette {
        dark,
        kind: ThemeKind::Themed,
        canvas: canvas_iced,
        chrome: canvas_iced,
        toolbar: canvas_iced,
        toolbar_foreground: text_iced,
        toolbar_border: oklch_to_iced(
            surface_at(if dark { 0.14 } else { 0.1 }, (accent.c * 0.4).min(0.08)),
            1.0,
        ),
        toolbar_control: oklch_to_iced(
            surface_at(if dark { 0.09 } else { 0.05 }, tint_c * 1.3),
            1.0,
        ),
        toolbar_control_foreground: text_iced,
        toolbar_control_hover: oklch_to_iced(
            surface_at(if dark { 0.14 } else { 0.09 }, tint_c * 1.6),
            1.0,
        ),
        surface: oklch_to_iced(surface, 1.0),
        surface_raised: oklch_to_iced(surface_raised, 1.0),
        surface_overlay: oklch_to_iced(surface_overlay, 1.0),
        text: text_iced,
        text_muted: text_muted_iced,
        border: oklch_to_iced(border, 1.0),
        input: oklch_to_iced(input, 1.0),
        focus: accent_iced,
        accent: accent_iced,
        accent_foreground: rgb_to_iced(accent_fg, 1.0),
        secondary: oklch_to_iced(secondary, 1.0),
        secondary_foreground: foreground_on(secondary_rgb),
        muted: oklch_to_iced(muted, 1.0),
        muted_foreground,
        placeholder,
        secondary_label: text_muted_iced,
        icon_muted: text_muted_iced,
        error: error_color,
        error_foreground: readable_status(std_error_fg, error_surface_rgb),
        error_surface: rgb_to_iced(error_surface_rgb, 1.0),
        warning: warning_color,
        warning_foreground: readable_status(std_warning_fg, warning_surface_rgb),
        warning_surface: rgb_to_iced(warning_surface_rgb, 1.0),
        update: accent_iced,
        update_foreground: foreground_on(oklch_to_rgb(update_surface, true)),
        update_surface: oklch_to_iced(update_surface, 1.0),
        accent_surface: oklch_to_iced(accent_surface, 1.0),
        accent_surface_foreground: foreground_on(accent_surface_rgb),
        message_surface: oklch_to_iced(message_surface, 1.0),
        message_foreground: foreground_on(message_surface_rgb),
        message_action: rgb_to_iced(action_rgb, 1.0),
        message_action_foreground: rgb_to_iced(action_fg, 1.0),
        message_action_hover: oklch_to_iced(action_hover, 1.0),
        code_background: oklch_to_iced(code_background, 1.0),
        code_foreground: text_iced,
        search_match_background: rgb_to_iced(search_match, 1.0),
        search_match_foreground: rgb_to_iced(readable_theme_foreground(search_match), 1.0),
        search_match_active_background: rgb_to_iced(search_match_active, 1.0),
        search_match_active_foreground: rgb_to_iced(
            readable_theme_foreground(search_match_active),
            1.0,
        ),
        sidebar: oklch_to_iced(sidebar, 1.0),
        sidebar_foreground: foreground_on(sidebar_rgb),
        sidebar_muted_foreground: rgb_to_iced(
            standard_muted_theme_text(sidebar_rgb, text_rgb),
            1.0,
        ),
        sidebar_control_surface: oklch_to_iced(
            surface_at(if dark { 0.1 } else { 0.07 }, tint_c * 1.5),
            1.0,
        ),
        sidebar_row_hover: oklch_to_iced(
            surface_at(if dark { 0.08 } else { 0.06 }, (accent.c * 0.45).min(0.08)),
            1.0,
        ),
        sidebar_row_active: oklch_to_iced(
            surface_at(if dark { 0.12 } else { 0.09 }, (accent.c * 0.55).min(0.1)),
            1.0,
        ),
        sidebar_row_selected: oklch_to_iced(
            surface_at(if dark { 0.14 } else { 0.1 }, (accent.c * 0.6).min(0.11)),
            1.0,
        ),
        sidebar_border: oklch_to_iced(
            surface_at(if dark { 0.17 } else { 0.12 }, (accent.c * 0.4).min(0.08)),
            1.0,
        ),
        terminal_background: canvas_iced,
        terminal_foreground: text_iced,
        terminal_cursor: accent_iced,
        terminal_selection: oklch_to_iced(
            surface_at(if dark { 0.18 } else { 0.12 }, (accent.c * 0.55).min(0.12)),
            1.0,
        ),
        terminal_scrollbar: oklch_to_iced(surface_at(if dark { 0.22 } else { 0.16 }, tint_c), 1.0),
        terminal_scrollbar_hover: oklch_to_iced(
            surface_at(if dark { 0.3 } else { 0.22 }, tint_c),
            1.0,
        ),
    }
}

/// Parses CSS hex (`#rgb`, `#rgba`, `#rrggbb`, `#rrggbbaa`), `rgb(...)` / `rgba(...)`,
/// and `oklch(...)` (with exact sRGB gamut mapping matching `refrence/t3code`).
pub fn parse_color(value: &str) -> Option<Color> {
    let value = value.trim();
    parse_hex(value.strip_prefix('#').unwrap_or(value))
        .or_else(|| parse_rgb_fn(value))
        .or_else(|| parse_oklch_fn(value))
}

fn parse_hex(hex: &str) -> Option<Color> {
    let bytes = hex.as_bytes();
    let nibble = |b: u8| -> Option<u8> {
        match b {
            b'0'..=b'9' => Some(b - b'0'),
            b'a'..=b'f' => Some(b - b'a' + 10),
            b'A'..=b'F' => Some(b - b'A' + 10),
            _ => None,
        }
    };
    let pair = |hi: u8, lo: u8| Some((nibble(hi)? << 4) | nibble(lo)?);
    let dup = |b: u8| {
        let v = nibble(b)?;
        Some((v << 4) | v)
    };
    match bytes.len() {
        3 => Some(Color::from_rgb8(
            dup(bytes[0])?,
            dup(bytes[1])?,
            dup(bytes[2])?,
        )),
        4 => Some(Color::from_rgba8(
            dup(bytes[0])?,
            dup(bytes[1])?,
            dup(bytes[2])?,
            f32::from(dup(bytes[3])?) / 255.0,
        )),
        6 => Some(Color::from_rgb8(
            pair(bytes[0], bytes[1])?,
            pair(bytes[2], bytes[3])?,
            pair(bytes[4], bytes[5])?,
        )),
        8 => Some(Color::from_rgba8(
            pair(bytes[0], bytes[1])?,
            pair(bytes[2], bytes[3])?,
            pair(bytes[4], bytes[5])?,
            f32::from(pair(bytes[6], bytes[7])?) / 255.0,
        )),
        _ => None,
    }
}

fn parse_rgb_fn(value: &str) -> Option<Color> {
    let inner = value
        .strip_prefix("rgba(")
        .or_else(|| value.strip_prefix("rgb("))?
        .strip_suffix(')')?
        .trim();
    let (channels, alpha_part) = match inner.split_once('/') {
        Some((left, right)) => (left.trim(), Some(right.trim())),
        None => (inner, None),
    };
    let parts: Vec<&str> = channels
        .split(|ch: char| ch.is_whitespace() || ch == ',')
        .filter(|part| !part.is_empty())
        .collect();
    let (r, g, b, alpha) = match (parts.as_slice(), alpha_part) {
        ([r, g, b], alpha_opt) => {
            let alpha = match alpha_opt {
                Some(raw) => parse_unit_or_percent(raw)?.clamp(0.0, 1.0),
                None => 1.0,
            };
            (
                parse_rgb_channel(r)?,
                parse_rgb_channel(g)?,
                parse_rgb_channel(b)?,
                alpha,
            )
        }
        ([r, g, b, a], None) => (
            parse_rgb_channel(r)?,
            parse_rgb_channel(g)?,
            parse_rgb_channel(b)?,
            parse_unit_or_percent(a)?.clamp(0.0, 1.0),
        ),
        _ => return None,
    };
    if ![r, g, b, alpha].into_iter().all(f64::is_finite) {
        return None;
    }
    Some(rgb_to_iced(Rgb { r, g, b }, alpha))
}

fn parse_rgb_channel(token: &str) -> Option<f64> {
    if let Some(percent) = token.strip_suffix('%') {
        percent
            .parse::<f64>()
            .ok()
            .map(|value| (value / 100.0) * 255.0)
    } else {
        token.parse::<f64>().ok()
    }
}

fn parse_oklch_fn(value: &str) -> Option<Color> {
    let inner = value.strip_prefix("oklch(")?.strip_suffix(')')?.trim();
    let (channels, alpha_part) = match inner.split_once('/') {
        Some((left, right)) => (left.trim(), Some(right.trim())),
        None => (inner, None),
    };
    let mut parts = channels.split_whitespace();
    let lightness = parse_unit_or_percent(parts.next()?)?;
    let chroma = parse_unit_or_percent(parts.next()?)?;
    let hue_token = parts.next()?;
    let hue: f64 = hue_token
        .strip_suffix("deg")
        .unwrap_or(hue_token)
        .parse()
        .ok()?;
    if parts.next().is_some() {
        return None;
    }
    let alpha = match alpha_part {
        Some(raw) => parse_unit_or_percent(raw)?.clamp(0.0, 1.0),
        None => 1.0,
    };
    if ![lightness, chroma, hue, alpha]
        .into_iter()
        .all(f64::is_finite)
    {
        return None;
    }
    let oklch = Oklch {
        l: lightness.clamp(0.0, 1.0),
        c: chroma.max(0.0),
        h: hue,
    };
    Some(oklch_to_iced(oklch, alpha))
}

fn parse_unit_or_percent(token: &str) -> Option<f64> {
    if let Some(percent) = token.strip_suffix('%') {
        percent.parse::<f64>().ok().map(|value| value / 100.0)
    } else {
        token.parse::<f64>().ok()
    }
}

#[cfg(test)]
mod tests {
    use super::{Color, parse_color};

    #[test]
    fn theme_color_input_handles_partial_and_non_ascii_hex() {
        for value in ["蓝", "#蓝色", "#a蓝", "12蓝a", "#+1aabb"] {
            assert_eq!(parse_color(value), None, "{value}");
        }
        for value in ["abc", "#abc", "AaBbCc", "#aabbcc"] {
            assert_eq!(parse_color(value), Some(Color::from_rgb8(170, 187, 204)));
        }
    }
}
