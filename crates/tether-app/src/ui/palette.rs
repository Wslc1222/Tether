use std::{
    collections::BTreeMap,
    sync::{Arc, LazyLock},
};
use tether_plugins::{
    PluginAppearance, PluginMotionMode, PluginTheme, ReadingWidth, ThemePreference,
};

use gpui_kit::{
    black,
    component::{ActiveTheme, Theme, ThemeMode},
    px, rgb, white, App, BoxShadow, FontFeatures, Global, Hsla, Pixels, Styled, Window,
};
use tether_core::RunnerBrand;

#[cfg(any(target_os = "macos", test))]
pub(crate) const CRISP_WEB_CSS: &str = concat!(
    "html[data-motion=crisp],html[data-motion=crisp]::before,html[data-motion=crisp]::after,",
    "html[data-motion=crisp] *,html[data-motion=crisp] *::before,html[data-motion=crisp] *::after",
    "{animation:none!important;transition:none!important;scroll-behavior:auto!important}"
);

pub(super) const RADIUS_MICRO: Pixels = px(4.);
pub(super) const RADIUS_CONTROL: Pixels = px(6.);
pub(super) const RADIUS_CARD: Pixels = px(10.);
pub(super) const RADIUS_DIALOG: Pixels = px(14.);

pub(super) fn tabular_numbers() -> FontFeatures {
    static FEATURES: LazyLock<FontFeatures> =
        LazyLock::new(|| FontFeatures(Arc::new(vec![("tnum".into(), 1)])));
    FEATURES.clone()
}

#[derive(Clone, Copy)]
pub(crate) struct Palette {
    pub(super) raw_accent: u32,
    pub(super) preference: ThemePreference,
    pub(super) reading_width: ReadingWidth,
    pub(super) island_bg: Hsla,
    pub(super) island_border: Hsla,
    pub(super) highlight_border: Hsla,
    pub(super) accent_text: Hsla,
    selected_bg: Hsla,
    pub(super) rail_bg: Hsla,
    pub(super) sidebar_bg: Hsla,
    pub(super) canvas_bg: Hsla,
    pub(super) surface_bg: Hsla,
    pub(super) tray_bg: Hsla,
    pub(super) soft_bg: Hsla,
    pub(crate) inset_bg: Hsla,
    pub(super) hairline: Hsla,
    pub(super) control_border: Hsla,
    pub(super) text_primary: Hsla,
    pub(super) text_secondary: Hsla,
    pub(super) text_body: Hsla,
    pub(super) md_heading: Hsla,
    pub(super) md_table_head: Hsla,
    pub(super) md_strong: Hsla,
    pub(super) md_code: Hsla,
    pub(super) md_code_bg: Hsla,
    pub(super) md_link: Hsla,
    pub(super) tool_verb: Hsla,
    pub(super) syntax_keyword: Hsla,
    pub(super) syntax_string: Hsla,
    pub(super) syntax_function: Hsla,
    pub(super) syntax_constant: Hsla,
    pub(super) syntax_comment: Hsla,
    pub(super) accent: Hsla,
    pub(super) accent_foreground: Hsla,
    pub(super) bot_accent: Hsla,
    pub(super) unread_dot: Hsla,
    pub(super) status_ok: Hsla,
    pub(super) status_warning: Hsla,
    pub(super) status_error: Hsla,
    pub(crate) is_dark: bool,
    pub(crate) reduce_motion: bool,
}

pub(super) const ACCENTS: [(&str, u32); 8] = [
    ("墨黑（默认）", 0x111111),
    ("翡翠青", 0x0D9488),
    ("钴海蓝", 0x2563EB),
    ("鸢尾紫", 0x6366F1),
    ("赤陶琥珀", 0xD97706),
    ("珊瑚玫瑰", 0xE11D48),
    ("森苔绿", 0x16A34A),
    ("深空蓝", 0x0284C7),
];
pub(super) const DEFAULT_ACCENT: u32 = ACCENTS[0].1;

pub(super) fn parse_hex(input: &str) -> Option<u32> {
    let digits = input.strip_prefix('#')?;
    if digits.len() != 6 || !digits.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(digits, 16).ok()
}

pub(super) fn hex_value(color: Hsla) -> u32 {
    let c = color.to_rgb();
    let byte = |channel: f32| (channel * 255.).round() as u32;
    byte(c.r) << 16 | byte(c.g) << 8 | byte(c.b)
}

pub(super) fn luminance(color: Hsla) -> f32 {
    let c = color.to_rgb();
    let linear = |v: f32| {
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(c.r) + 0.7152 * linear(c.g) + 0.0722 * linear(c.b)
}

#[derive(Clone, Copy)]
pub(super) enum Elevation {
    None,
    Card,
    Raised,
    Floating,
}

impl Elevation {
    fn layers(self, dark: bool) -> impl Iterator<Item = (f32, f32, f32)> {
        let (y, blur, opacity) = match self {
            Self::None => (0., 0., 0.),
            Self::Card => (2., 8., 0.06),
            Self::Raised => (4., 14., 0.10),
            Self::Floating => (8., 24., 0.18),
        };
        let alpha = if dark { opacity * 1.8 } else { opacity };
        [(1., 3., alpha * 0.5), (y, blur, alpha)]
            .into_iter()
            .filter(|&(_, _, alpha)| alpha > 0.)
    }

    pub(super) fn shadows(self, dark: bool) -> Vec<BoxShadow> {
        self.layers(dark)
            .map(|(y, blur, alpha)| {
                BoxShadow::new(px(0.), px(y), black().opacity(alpha)).blur_radius(px(blur))
            })
            .collect()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct AppearanceKey {
    dark: bool,
    accent: u32,
    reduced: bool,
    preference: ThemePreference,
    reading_width: ReadingWidth,
}

#[cfg(target_os = "macos")]
fn defaults(cx: &App) -> Option<objc2::rc::Retained<objc2_foundation::NSUserDefaults>> {
    if cfg!(test)
        || cx
            .background_executor()
            .scheduler_executor()
            .scheduler()
            .as_test()
            .is_some()
        || std::env::var("TETHER_PREFS_ISOLATED").as_deref() == Ok("1")
    {
        return None;
    }
    Some(objc2_foundation::NSUserDefaults::standardUserDefaults())
}

pub(super) fn read_pref(key: &str, cx: &App) -> Option<String> {
    #[cfg(target_os = "macos")]
    return defaults(cx)?
        .stringForKey(&objc2_foundation::NSString::from_str(key))
        .map(|s| s.to_string());
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (key, cx);
        None
    }
}

pub(super) fn save_pref(key: &str, value: &str, cx: &App) {
    #[cfg(target_os = "macos")]
    if let Some(defaults) = defaults(cx) {
        use objc2_foundation::NSString;
        // SAFETY: NSString 是有效的属性列表值。
        unsafe {
            defaults.setObject_forKey(Some(&NSString::from_str(value)), &NSString::from_str(key));
        }
    }
    #[cfg(not(target_os = "macos"))]
    let _ = (key, value, cx);
}

impl Global for Palette {}

pub(crate) fn sync(window: &mut Window, cx: &mut App) {
    if let Some(palette) = cx.try_global::<Palette>() {
        if palette.preference == ThemePreference::System {
            change_theme(palette.preference, palette.raw_accent, window, cx);
        }
        return;
    }
    let mode = match read_pref("ThemePreference", cx).as_deref() {
        Some("light") => ThemePreference::Light,
        Some("dark") => ThemePreference::Dark,
        _ => ThemePreference::System,
    };
    let accent = read_pref("AccentHex", cx)
        .as_deref()
        .and_then(parse_hex)
        .unwrap_or(DEFAULT_ACCENT);
    change_theme(mode, accent, window, cx);
}

pub(super) fn set_reading_width(mode: ReadingWidth, cx: &mut App) {
    let mut palette = Palette::current(cx);
    if palette.reading_width != mode {
        palette.reading_width = mode;
        save_pref(
            "ReadingWidth",
            match mode {
                ReadingWidth::Standard => "standard",
                ReadingWidth::Wide => "wide",
            },
            cx,
        );
        cx.set_global(palette);
        cx.refresh_windows();
    }
}

pub(super) fn set_theme(mode: ThemePreference, window: &mut Window, cx: &mut App) {
    let value = match mode {
        ThemePreference::System => "system",
        ThemePreference::Light => "light",
        ThemePreference::Dark => "dark",
    };
    save_pref("ThemePreference", value, cx);
    change_theme(mode, Palette::current(cx).raw_accent, window, cx);
}

fn change_theme(mode: ThemePreference, accent: u32, window: &mut Window, cx: &mut App) {
    match mode {
        ThemePreference::System => Theme::sync_system_appearance(Some(window), cx),
        ThemePreference::Light => Theme::change(ThemeMode::Light, Some(window), cx),
        ThemePreference::Dark => Theme::change(ThemeMode::Dark, Some(window), cx),
    }
    let mut palette = Palette::with_accent(cx.theme().is_dark(), accent);
    palette.preference = mode;
    palette.reading_width = cx.try_global::<Palette>().map_or_else(
        || match read_pref("ReadingWidth", cx).as_deref() {
            Some("wide") => ReadingWidth::Wide,
            _ => ReadingWidth::Standard,
        },
        |current| current.reading_width,
    );
    palette.apply(cx);
}

impl Palette {
    pub(crate) fn new(dark: bool) -> Self {
        Self::with_accent(dark, DEFAULT_ACCENT)
    }

    pub(crate) fn with_accent(dark: bool, raw_accent: u32) -> Self {
        let color = |light, night| Hsla::from(rgb(if dark { night } else { light }));
        let text_primary = color(0x1A1A19, 0xEFEFED);
        // 极暗中性色在深色模式下用浅银显示，原始值仍供色板、偏好与协议使用。
        let raw = rgb(raw_accent);
        let max = raw.r.max(raw.g).max(raw.b);
        let neutral = max - raw.r.min(raw.g).min(raw.b) <= 4. / 255.;
        let ink = max <= 48. / 255. && neutral;
        let seed = if dark && ink {
            rgb(0xEEEEEE).into()
        } else {
            Hsla::from(raw)
        };
        let tint = |light, night, strength| {
            let base = color(light, night);
            if neutral {
                return base;
            }
            let mixed = base.blend(seed.opacity(strength));
            Hsla::from(rgb(hex_value(mixed)))
        };
        let canvas_bg = tint(0xEFEFEF, 0x0D0D0D, 0.032);
        let rail_bg = tint(0xF7F7F7, 0x161616, 0.022);
        let sidebar_bg = tint(0xF9F9F9, 0x181818, 0.022);
        let island_bg = tint(0xFFFFFF, 0x1C1C1C, 0.012);
        let surface_bg = tint(0xFFFFFF, 0x252525, 0.008);
        let soft_bg = tint(0xF2F2F2, 0x2A2A2A, 0.020);
        let inset_bg = tint(0xE8E8E8, 0x212121, 0.014);
        let selected_bg = if neutral {
            color(0xE6E6E6, 0x343434)
        } else {
            tint(0xF7F7F7, 0x2A2A2A, if dark { 0.13 } else { 0.10 })
        };
        let accent_foreground = color(0xFFFFFF, 0x141414);
        let text_secondary = color(0x5D5D58, 0xABABA7);
        // 使用最不利的合成底色求解同一强调色，兼容同时用于填充与文字的旧调用。
        let worst = if dark { f32::max } else { f32::min };
        let limit = [
            rail_bg,
            sidebar_bg,
            canvas_bg,
            island_bg,
            surface_bg,
            soft_bg,
            inset_bg,
            selected_bg,
            accent_foreground,
            sidebar_bg.blend(text_primary.opacity(0.065)),
            inset_bg.blend(text_secondary.opacity(0.06)),
            selected_bg.blend(text_secondary.opacity(0.06)),
        ]
        .into_iter()
        .map(luminance)
        .reduce(worst)
        .unwrap();
        let toward = color(0x000000, 0xFFFFFF);
        // 重点色也会以 14% 透明度叠在表面上。每次校正都用候选色重新合成，
        // 在 8 位 sRGB 色阶上二分查找满足 AA 的最小偏移，留少量像素取整余量。
        let candidate = |step: u16| {
            Hsla::from(rgb(hex_value(
                seed.blend(toward.opacity(f32::from(step) / 255.)),
            )))
        };
        let (mut low, mut high) = (0, 255);
        while low < high {
            let step = (low + high) / 2;
            let accent = candidate(step);
            let tint = accent.opacity(0.14);
            let bg = worst(
                limit,
                worst(
                    luminance(soft_bg.blend(tint)),
                    luminance(inset_bg.blend(tint)),
                ),
            );
            let l = luminance(accent);
            let ratio = if dark {
                (l + 0.05) / (bg + 0.05)
            } else {
                (bg + 0.05) / (l + 0.05)
            };
            if ratio >= 4.55 {
                high = step;
            } else {
                low = step + 1;
            }
        }
        let accent = candidate(low);
        Self {
            raw_accent,
            preference: ThemePreference::System,
            reading_width: ReadingWidth::Standard,
            rail_bg,
            sidebar_bg,
            canvas_bg,
            island_bg,
            surface_bg,
            tray_bg: tint(0xF4F4F4, 0x171717, 0.018),
            soft_bg,
            inset_bg,
            selected_bg,
            island_border: if dark {
                white().opacity(0.12)
            } else {
                black().opacity(0.07)
            },
            highlight_border: white().opacity(if dark { 0.06 } else { 0.75 }),
            accent_text: accent,
            hairline: color(0xE4E4E4, 0x424242),
            control_border: color(0xD4D4D4, 0x545454),
            text_primary,
            text_secondary,
            text_body: color(0x242422, 0xE3E3E0),
            md_heading: text_primary,
            md_table_head: text_primary,
            md_strong: text_primary,
            md_code: color(0x464643, 0xCBCBC5),
            md_code_bg: color(0xEEEEEB, 0x1B1B1B),
            md_link: accent,
            tool_verb: color(0x1F5579, 0xA7C4DA),
            syntax_keyword: accent,
            syntax_string: color(0x375D49, 0x9DBEAB),
            syntax_function: color(0x1F5579, 0xA7C4DA),
            syntax_constant: color(0x745328, 0xCDB68D),
            syntax_comment: color(0x60605B, 0xA0A09B),
            accent,
            accent_foreground,
            bot_accent: color(0x8A561D, 0xD8AA77),
            unread_dot: color(0xA8262D, 0xFF8082),
            status_ok: color(0x24734C, 0x7AC8A0),
            status_warning: color(0x805409, 0xE7B35C),
            status_error: color(0xA8262D, 0xFF8082),
            is_dark: dark,
            reduce_motion: false,
        }
    }

    pub(super) fn current(cx: &App) -> Self {
        static LIGHT: LazyLock<Palette> = LazyLock::new(|| Palette::new(false));
        static DARK: LazyLock<Palette> = LazyLock::new(|| Palette::new(true));
        let dark = cx.theme().is_dark();
        let mut palette =
            cx.try_global::<Self>()
                .copied()
                .unwrap_or_else(|| if dark { *DARK } else { *LIGHT });
        if palette.is_dark != dark {
            palette = Self {
                preference: palette.preference,
                reading_width: palette.reading_width,
                ..Self::with_accent(dark, palette.raw_accent)
            };
        }
        palette.reduce_motion = cx.reduce_motion();
        palette
    }

    pub(crate) fn key(self) -> AppearanceKey {
        AppearanceKey {
            dark: self.is_dark,
            accent: self.raw_accent,
            reduced: self.reduce_motion,
            preference: self.preference,
            reading_width: self.reading_width,
        }
    }

    pub(crate) fn appearance(self) -> PluginAppearance {
        let mut tokens = BTreeMap::new();
        let purple = Hsla::from(rgb(if self.is_dark { 0xC2A7D5 } else { 0x69537B }));
        for (name, color) in [
            ("background", self.canvas_bg),
            ("content", self.canvas_bg),
            ("card", self.surface_bg),
            ("card-foreground", self.text_primary),
            ("sidebar", self.sidebar_bg),
            ("card-border", self.hairline),
            ("border", self.control_border),
            ("foreground", self.text_primary),
            ("popover", self.surface_bg),
            ("popover-foreground", self.text_primary),
            ("muted", self.soft_bg),
            ("muted-foreground", self.text_secondary),
            ("placeholder", self.text_secondary),
            ("code-foreground", self.md_code),
            ("primary", self.accent),
            ("primary-foreground", self.accent_foreground),
            ("secondary", self.inset_bg),
            ("secondary-foreground", self.text_primary),
            ("accent", self.accent),
            ("accent-fg", self.accent_foreground),
            ("accent-text", self.accent_text),
            ("tint-canvas", self.canvas_bg),
            ("tint-island", self.island_bg),
            ("tint-soft", self.soft_bg),
            ("tint-selected", self.selected_bg),
            ("border-highlight", self.highlight_border),
            ("accent-foreground", self.text_primary),
            ("destructive", self.status_error),
            ("input", self.control_border),
            ("ring", self.accent),
            ("link", self.md_link),
            ("success", self.status_ok),
            ("warning", self.status_warning),
            ("error", self.status_error),
            ("blue", self.md_link),
            ("orange", self.bot_accent),
            ("green", self.status_ok),
            ("red", self.status_error),
            ("purple", purple),
            ("yellow", self.syntax_constant),
            ("chart-1", self.md_link),
            ("chart-2", self.status_ok),
            ("chart-3", self.bot_accent),
            ("chart-4", self.status_error),
            ("chart-5", purple),
            ("chart-6", self.text_secondary),
            ("viz-series-1", self.md_link),
            ("viz-series-2", self.status_ok),
            ("viz-series-3", self.bot_accent),
            ("viz-series-4", self.status_error),
            ("viz-series-5", purple),
            ("viz-series-6", self.text_secondary),
        ] {
            let mut css = format!("#{:06x}", hex_value(color));
            if color.a < 1. {
                css.push_str(&format!("{:02x}", (color.a * 255.).round() as u8));
            }
            tokens.insert(format!("--tether-{name}"), css);
        }
        for (name, level) in [
            ("card", Elevation::Card),
            ("raised", Elevation::Raised),
            ("floating", Elevation::Floating),
        ] {
            let shadows = level
                .layers(self.is_dark)
                .map(|(y, blur, alpha)| format!("0 {y}px {blur}px rgba(0,0,0,{alpha:.3})"))
                .collect::<Vec<_>>();
            tokens.insert(format!("--tether-shadow-{name}"), shadows.join(", "));
        }
        web_motion_tokens(self.reduce_motion, &mut tokens);
        PluginAppearance {
            theme_preference: self.preference,
            reading_width: self.reading_width,
            theme: if self.is_dark {
                PluginTheme::Dark
            } else {
                PluginTheme::Light
            },
            accent_hex: format!("#{:06X}", self.raw_accent),
            motion_mode: PluginMotionMode::from_reduced(self.reduce_motion),
            reduce_motion: self.reduce_motion,
            tokens,
        }
    }

    #[cfg(any(target_os = "macos", test))]
    pub(crate) fn web_css(self, appearance: &PluginAppearance, embedded: bool) -> String {
        use std::fmt::Write;
        let mode = if self.is_dark { "dark" } else { "light" };
        let mut css = format!(":root {{color-scheme: {mode};");
        for (key, value) in &appearance.tokens {
            write!(css, "{key}:{value};").unwrap();
            if embedded {
                let name = key.trim_start_matches("--tether-");
                if name == "accent" {
                    write!(css, "--accent:#{:06x};", hex_value(self.inset_bg)).unwrap();
                } else {
                    write!(css, "--{name}:{value};").unwrap();
                }
            }
        }
        css.push('}');
        css.push_str(CRISP_WEB_CSS);
        if !embedded {
            return css;
        }
        css.push_str(concat!(
            "html,body{margin:0;background:transparent}",
            "body{display:flow-root;color:var(--foreground);font:14px system-ui,sans-serif}",
            "a{color:var(--link)}",
            "::placeholder{color:var(--placeholder)}",
            ":focus-visible{outline-color:var(--primary)}"
        ));
        css
    }

    #[cfg(any(target_os = "macos", test))]
    pub(crate) fn widget_theme(self) -> (&'static str, String) {
        (
            if self.is_dark { "dark" } else { "light" },
            self.web_css(&self.appearance(), true),
        )
    }

    pub(super) fn runner_brand_color(&self, brand: &RunnerBrand) -> Hsla {
        rgb(if self.is_dark {
            brand.accent_dark
        } else {
            brand.accent_light
        })
        .into()
    }

    pub(super) fn selected_bg(self) -> Hsla {
        self.selected_bg
    }

    pub(super) fn selection(self) -> Hsla {
        self.text_primary.opacity(0.065)
    }

    pub(super) fn hover(self) -> Hsla {
        self.text_secondary.opacity(0.06)
    }

    fn segmented_bg(self) -> Hsla {
        if self.is_dark {
            self.rail_bg
        } else {
            self.inset_bg
        }
    }

    pub(super) fn segmented_track<T: Styled>(self, track: T) -> T {
        track
            .p(px(2.))
            .rounded(px(8.))
            .bg(self.segmented_bg())
            .border_1()
            .border_color(self.hairline)
    }

    pub(super) fn segment_border(self) -> Hsla {
        self.surface_bg.blend(self.text_secondary.opacity(0.8))
    }

    pub(super) fn apply(self, cx: &mut App) {
        cx.set_global(self);
        Theme::update(cx, |theme| {
            theme.radius = RADIUS_CONTROL;
            theme.background = self.canvas_bg;
            theme.foreground = self.text_primary;
            theme.title_bar = self.canvas_bg;
            theme.title_bar_border = self.hairline;
            theme.sidebar = self.sidebar_bg;
            theme.sidebar_foreground = self.text_primary;
            theme.sidebar_border = self.hairline;
            theme.sidebar_accent = self.selection();
            theme.sidebar_accent_foreground = self.accent;
            theme.sidebar_primary = self.accent;
            theme.sidebar_primary_foreground = self.accent_foreground;
            theme.popover = self.surface_bg;
            theme.popover_foreground = self.text_primary;
            theme.border = self.hairline;
            theme.input = self.control_border;
            theme.ring = self.accent;
            theme.caret = self.accent;
            theme.muted = self.soft_bg;
            theme.muted_foreground = self.text_secondary;
            theme.accent = self.inset_bg;
            theme.accent_foreground = self.text_primary;
            theme.selection = self.text_primary.opacity(0.15);
            theme.primary = self.accent;
            theme.primary_foreground = self.accent_foreground;
            theme.primary_hover = self.accent.blend(self.text_primary.opacity(0.10));
            theme.primary_active = self.accent.blend(self.text_primary.opacity(0.18));
            theme.secondary = self.inset_bg;
            theme.secondary_foreground = self.text_primary;
            theme.secondary_hover = self.inset_bg.blend(self.hover());
            theme.secondary_active = self.inset_bg.blend(self.selection());
            theme.button = self.surface_bg;
            theme.button_foreground = self.text_primary;
            theme.button_hover = self.surface_bg.blend(self.hover());
            theme.button_active = self.surface_bg.blend(self.selection());
            theme.button_primary = theme.primary;
            theme.button_primary_foreground = theme.primary_foreground;
            theme.button_primary_hover = theme.primary_hover;
            theme.button_primary_active = theme.primary_active;
            theme.button_secondary = theme.secondary;
            theme.button_secondary_foreground = theme.secondary_foreground;
            theme.button_secondary_hover = theme.secondary_hover;
            theme.button_secondary_active = theme.secondary_active;
            theme.link = self.accent_text;
            theme.link_hover = theme.primary_hover;
            theme.link_active = theme.primary_active;
            theme.tab_bar = self.inset_bg;
            theme.tab_bar_segmented = self.segmented_bg();
            theme.tab = self.soft_bg;
            theme.tab_foreground = self.text_secondary;
            theme.tab_active = self.surface_bg;
            theme.tab_active_foreground = self.text_primary;
            theme.success = self.status_ok;
            theme.success_foreground = self.accent_foreground;
            theme.warning = self.status_warning;
            theme.danger = self.status_error;
            theme.info = self.accent;
            theme.colors.list = self.surface_bg;
            theme.list_even = self.surface_bg;
            theme.list_head = self.soft_bg;
            theme.list_hover = self.hover();
            theme.list_active = self.selection();
            theme.list_active_border = self.accent;
            theme.list_highlight_foreground = self.accent;
            theme.table = self.canvas_bg;
            theme.table_even = self.canvas_bg;
            theme.table_head = self.soft_bg;
            theme.table_head_foreground = self.text_secondary;
            theme.table_row_border = self.hairline;
            theme.table_hover = self.hover();
            theme.scrollbar_thumb = self.text_secondary.opacity(0.27);
            theme.scrollbar_thumb_hover = self.text_secondary.opacity(0.5);
        });
    }
}

fn web_motion_tokens(reduced: bool, css: &mut BTreeMap<String, String>) {
    use gpui_kit::base::motion::Easing;

    let tokens = gpui_kit::component::theme::MotionTokens::default();

    for (name, duration) in [
        ("fast", tokens.duration_fast),
        ("normal", tokens.duration_normal),
        ("slow", tokens.duration_slow),
    ] {
        let ms = if reduced { 0 } else { duration.as_millis() };
        css.insert(format!("--tether-duration-{name}"), format!("{ms}ms"));
    }
    for (name, easing) in [
        ("enter", tokens.easing_enter),
        ("exit", tokens.easing_exit),
        ("move", tokens.easing_move),
    ] {
        if let Easing::CubicBezier { x1, y1, x2, y2 } = easing {
            css.insert(
                format!("--tether-ease-{name}"),
                format!("cubic-bezier({x1},{y1},{x2},{y2})"),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{base, component::ThemeMode, TestAppContext};

    use super::*;

    fn contrast(first: Hsla, second: Hsla) -> f32 {
        let (first, second) = (luminance(first), luminance(second));
        (first.max(second) + 0.05) / (first.min(second) + 0.05)
    }

    #[test]
    fn ink_keeps_light_surfaces_clean_and_inverts_in_dark_mode() {
        let light = Palette::new(false);
        assert_eq!(hex_value(light.accent), 0x111111);
        assert_eq!(hex_value(light.surface_bg), 0xFFFFFF);
        assert_eq!(hex_value(light.canvas_bg), 0xEFEFEF);
        for hex in [0, 0x111111, 0x171819, 0x303030] {
            let dark = Palette::with_accent(true, hex);
            let snapshot = dark.appearance();
            assert_eq!(snapshot.accent_hex, format!("#{hex:06X}"));
            assert_eq!(snapshot.tokens["--tether-accent"], "#eeeeee");
            assert_eq!(snapshot.tokens["--tether-accent-text"], "#eeeeee");
            assert_eq!(snapshot.tokens["--tether-ring"], "#eeeeee");
            assert_eq!(snapshot.tokens["--tether-accent-fg"], "#141414");
            assert!(contrast(dark.accent, dark.accent_foreground) >= 4.5);
            assert!(contrast(dark.accent_text, dark.selected_bg()) >= 4.5);
        }
    }

    #[test]
    fn neutral_accents_use_achromatic_surfaces_and_borders() {
        for dark in [false, true] {
            for hex in [0x000000, 0x111111, 0x808080, 0xFFFFFF] {
                let p = Palette::with_accent(dark, hex);
                for (name, c) in [
                    ("canvas_bg", p.canvas_bg),
                    ("rail_bg", p.rail_bg),
                    ("sidebar_bg", p.sidebar_bg),
                    ("island_bg", p.island_bg),
                    ("surface_bg", p.surface_bg),
                    ("tray_bg", p.tray_bg),
                    ("soft_bg", p.soft_bg),
                    ("inset_bg", p.inset_bg),
                    ("selected_bg", p.selected_bg),
                    ("hairline", p.hairline),
                    ("control_border", p.control_border),
                ] {
                    let value = hex_value(c);
                    let (r, g, b) = ((value >> 16) & 0xFF, (value >> 8) & 0xFF, value & 0xFF);
                    assert!(
                        r == g && g == b,
                        "{name} for #{hex:06X} dark={dark} is not neutral gray: #{value:06X}"
                    );
                }
            }

            let red = Palette::with_accent(dark, 0xD94B43);
            let canvas = hex_value(red.canvas_bg);
            assert!(
                ((canvas >> 16) & 0xFF) > (canvas & 0xFF),
                "chromatic red accent should tint canvas_bg toward red (dark={dark}): #{canvas:06X}"
            );
            let selected = hex_value(red.selected_bg);
            assert!(
                ((selected >> 16) & 0xFF) > (selected & 0xFF),
                "chromatic red accent should tint selected_bg toward red (dark={dark}): #{selected:06X}"
            );
        }
    }

    #[test]
    fn accent_contrast_on_tinted_and_composited_surfaces_meets_aa() {
        for dark in [false, true] {
            for hex in ACCENTS
                .map(|(_, hex)| hex)
                .into_iter()
                .chain([0, 0x010101, 0xFFFFFF, 0xFFFF00, 0xFFFFFE, 0x0000FF])
            {
                let p = Palette::with_accent(dark, hex);
                let levels = [p.canvas_bg, p.rail_bg, p.sidebar_bg, p.island_bg].map(luminance);
                assert!(
                    levels.windows(2).all(|pair| pair[0] < pair[1]),
                    "{hex:06X} dark={dark}"
                );
                if dark {
                    assert!(luminance(p.surface_bg) > luminance(p.island_bg));
                } else {
                    assert!(luminance(p.surface_bg) >= luminance(p.island_bg));
                }
                assert!(
                    contrast(p.accent_foreground, p.accent) >= 4.5,
                    "{hex:06X} dark={dark}"
                );
                for bg in [
                    p.canvas_bg,
                    p.rail_bg,
                    p.island_bg,
                    p.sidebar_bg,
                    p.surface_bg,
                    p.soft_bg,
                    p.inset_bg,
                    p.selected_bg(),
                    p.sidebar_bg.blend(p.selection()),
                    p.selected_bg().blend(p.hover()),
                    p.inset_bg.blend(p.hover()),
                    p.soft_bg.blend(p.accent.opacity(0.14)),
                    p.inset_bg.blend(p.accent.opacity(0.14)),
                ] {
                    let ratio = contrast(p.accent_text, bg);
                    assert!(
                        ratio >= 4.5,
                        "{hex:06X} dark={dark} {bg:?} contrast={ratio}"
                    );
                }
            }
        }
    }

    #[test]
    fn widget_css_uses_palette_colors_and_includes_all_theme_variables() {
        for (dark, expected_mode, background, foreground, error) in [
            (false, "light", "#efefef", "#1a1a19", "#a8262d"),
            (true, "dark", "#0d0d0d", "#efefed", "#ff8082"),
        ] {
            let (mode, css) = Palette::new(dark).widget_theme();
            let mut crisp = Palette::new(dark);
            crisp.reduce_motion = true;
            let (_, crisp_css) = crisp.widget_theme();
            for (name, duration) in [("fast", 120), ("normal", 180), ("slow", 280)] {
                assert!(css.contains(&format!("--tether-duration-{name}:{duration}ms;")));
                assert!(crisp_css.contains(&format!("--tether-duration-{name}:0ms;")));
            }
            for name in ["enter", "exit", "move"] {
                assert!(css.contains(&format!("--tether-ease-{name}:cubic-bezier(")));
            }
            assert_eq!(mode, expected_mode);
            assert!(css.contains(&format!("color-scheme: {mode};")));
            assert!(css.contains(&format!("--background:{background};")));
            let highlight = if dark { "#ffffff0f" } else { "#ffffffbf" };
            assert!(css.contains(&format!("--tether-border-highlight:{highlight};")));
            assert!(css.contains(&format!("--foreground:{foreground};")));
            for name in ["destructive", "error", "red"] {
                assert!(css.contains(&format!("--{name}:{error};")));
            }
            for name in [
                "content",
                "card",
                "card-foreground",
                "sidebar",
                "card-border",
                "border",
                "popover",
                "popover-foreground",
                "muted",
                "muted-foreground",
                "placeholder",
                "code-foreground",
                "primary",
                "primary-foreground",
                "secondary",
                "secondary-foreground",
                "accent",
                "accent-foreground",
                "input",
                "ring",
                "link",
                "success",
                "warning",
                "blue",
                "orange",
                "green",
                "purple",
                "yellow",
                "chart-1",
                "chart-2",
                "chart-3",
                "chart-4",
                "chart-5",
                "chart-6",
                "viz-series-1",
                "viz-series-2",
                "viz-series-3",
                "viz-series-4",
                "viz-series-5",
                "viz-series-6",
            ] {
                assert!(css.contains(&format!("--{name}:#")), "{name}");
            }
        }
    }

    #[gpui_kit::test]
    fn palette_and_component_tokens_follow_both_appearances(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            for mode in [ThemeMode::Light, ThemeMode::Dark] {
                Theme::change(mode, None, cx);
                let palette = Palette::current(cx);
                assert_eq!(palette.raw_accent, DEFAULT_ACCENT);
                assert_eq!(palette.is_dark, mode.is_dark());
                assert_eq!(
                    [palette.md_heading, palette.md_table_head, palette.md_strong,],
                    [palette.text_primary; 3],
                );
                palette.apply(cx);
                let theme = cx.theme();
                assert_eq!(theme.ring, palette.accent);
                assert_eq!(theme.button_primary, palette.accent);
                assert_eq!(theme.tokens.button_primary, palette.accent.into());
                assert_eq!(theme.table_head, palette.soft_bg);
                assert_eq!(theme.tab_bar_segmented, palette.segmented_bg());
                assert_eq!(theme.tab_active, palette.surface_bg);
                assert_eq!(theme.danger, palette.status_error);
                let base = base::Theme::global(cx);
                assert_eq!(base.tokens.colors.selection, theme.selection);
                assert_eq!(base.tokens.colors.foreground, palette.text_primary);

                let surfaces = [
                    palette.rail_bg,
                    palette.sidebar_bg,
                    palette.canvas_bg,
                    palette.surface_bg,
                    palette.soft_bg,
                    palette.inset_bg,
                    palette.selected_bg(),
                ];
                for (index, background) in surfaces.into_iter().enumerate() {
                    assert!(
                        !surfaces[..index].contains(&background),
                        "{mode:?}: 表面层级"
                    );
                    for text in [
                        palette.text_primary,
                        palette.text_secondary,
                        palette.text_body,
                        palette.md_link,
                        palette.tool_verb,
                        palette.bot_accent,
                        palette.status_ok,
                        palette.status_warning,
                        palette.status_error,
                    ] {
                        let ratio = contrast(text, background);
                        assert!(
                            ratio >= 4.5,
                            "{mode:?}: {text:?} / {background:?} = {ratio}"
                        );
                    }
                }
                for text in [
                    palette.md_code,
                    palette.syntax_keyword,
                    palette.syntax_string,
                    palette.syntax_function,
                    palette.syntax_constant,
                    palette.syntax_comment,
                ] {
                    let ratio = contrast(text, palette.md_code_bg);
                    assert!(ratio >= 4.5, "{mode:?}: 代码对比度 {ratio}");
                }
                for (text, background) in [
                    (
                        palette.accent,
                        palette.sidebar_bg.blend(palette.selection()),
                    ),
                    (palette.accent, palette.selected_bg()),
                    (theme.muted_foreground, palette.selected_bg()),
                    (palette.accent_foreground, palette.accent),
                    (palette.accent_foreground, palette.unread_dot),
                    (theme.tab_active_foreground, theme.tab_active),
                    (
                        theme.tab_foreground,
                        theme.tab_bar_segmented.blend(palette.hover()),
                    ),
                ] {
                    let ratio = contrast(text, background);
                    assert!(ratio >= 4.5, "{mode:?}: {ratio}");
                }
                if mode.is_dark() {
                    let cb_on_code = contrast(palette.control_border, palette.md_code_bg);
                    let cb_on_surface = contrast(palette.control_border, palette.surface_bg);
                    let hair_on_surface = contrast(palette.hairline, palette.surface_bg);
                    assert!(
                        cb_on_code >= 2.0,
                        "暗黑 control_border / md_code_bg 对比度过低: {cb_on_code}"
                    );
                    assert!(
                        cb_on_surface >= 1.8,
                        "暗黑 control_border / surface_bg 对比度过低: {cb_on_surface}"
                    );
                    assert!(
                        hair_on_surface >= 1.4,
                        "暗黑 hairline / surface_bg 对比度过低: {hair_on_surface}"
                    );
                }
                let track = theme.tab_bar_segmented;
                assert!(
                    contrast(palette.segment_border(), track) >= 3.,
                    "{mode:?}: 分段选中态描边"
                );
                assert!(contrast(theme.tab_active, track) >= 1.1);
            }
        });
    }
}
