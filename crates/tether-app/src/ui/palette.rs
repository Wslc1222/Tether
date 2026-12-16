use std::sync::{Arc, LazyLock};

use gpui_kit::{
    base::apply_system_reduce_motion,
    component::{ActiveTheme, Theme},
    px, rgb, App, FontFeatures, Hsla, Pixels, Styled, Window,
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
    pub(super) rail_bg: Hsla,
    pub(super) sidebar_bg: Hsla,
    pub(super) canvas_bg: Hsla,
    pub(super) surface_bg: Hsla,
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

pub(crate) fn sync(window: &mut Window, cx: &mut App) {
    Theme::sync_system_appearance(Some(window), cx);
    apply_system_reduce_motion(cx);
    Palette::current(cx).apply(cx);
}

impl Palette {
    pub(crate) fn new(dark: bool) -> Self {
        let color = |light, night| Hsla::from(rgb(if dark { night } else { light }));
        let text_primary = color(0x1A1A19, 0xEFEFED);
        let accent = color(0x235A96, 0x73AFE8);
        Self {
            rail_bg: color(0xEFEFED, 0x191919),
            sidebar_bg: color(0xF5F5F3, 0x1B1B1B),
            canvas_bg: color(0xFAF9F7, 0x141414),
            surface_bg: color(0xFFFFFF, 0x222222),
            soft_bg: color(0xF1F1EE, 0x282828),
            inset_bg: color(0xE8E8E4, 0x303030),
            hairline: color(0xE5E5E0, 0x2D2D2D),
            control_border: color(0xD4D4CE, 0x3D3D3D),
            text_primary,
            text_secondary: color(0x63635E, 0xA0A09B),
            text_body: color(0x242422, 0xE3E3E0),
            md_heading: text_primary,
            md_table_head: text_primary,
            md_strong: text_primary,
            md_code: color(0x464643, 0xCBCBC5),
            md_code_bg: color(0xEEEEEB, 0x2C2C2C),
            md_link: accent,
            tool_verb: color(0x1F5579, 0xA7C4DA),
            syntax_keyword: accent,
            syntax_string: color(0x375D49, 0x9DBEAB),
            syntax_function: color(0x1F5579, 0xA7C4DA),
            syntax_constant: color(0x745328, 0xCDB68D),
            syntax_comment: color(0x60605B, 0xA0A09B),
            accent,
            accent_foreground: color(0xFFFFFF, 0x141414),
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
        Self {
            reduce_motion: cx.reduce_motion(),
            ..Self::new(cx.theme().is_dark())
        }
    }

    #[cfg(any(target_os = "macos", test))]
    pub(crate) fn widget_theme(self) -> (&'static str, String) {
        let mode = if self.is_dark { "dark" } else { "light" };
        let purple = Hsla::from(rgb(if self.is_dark { 0xC2A7D5 } else { 0x69537B }));
        let mut css = format!(":root {{color-scheme: {mode};");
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
            ("accent", self.inset_bg),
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
            use std::fmt::Write;
            let color = gpui_kit::Rgba::from(color);
            let byte = |channel: f32| (channel * 255.).round() as u8;
            write!(
                css,
                "--{name}:#{:02x}{:02x}{:02x};",
                byte(color.r),
                byte(color.g),
                byte(color.b)
            )
            .expect("写入 CSS 字符串");
        }
        css.push_str(&web_motion_tokens(self.reduce_motion));
        css.push('}');
        css.push_str(CRISP_WEB_CSS);
        css.push_str(concat!(
            "html,body{margin:0;background:transparent}",
            "body{display:flow-root;color:var(--foreground);font:14px system-ui,sans-serif}",
            "a{color:var(--link)}",
            "::placeholder{color:var(--placeholder)}",
            ":focus-visible{outline-color:var(--primary)}"
        ));
        (mode, css)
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
        rgb(if self.is_dark { 0x20354B } else { 0xEAF1F9 }).into()
    }

    pub(super) fn selection(self) -> Hsla {
        self.text_primary.opacity(0.065)
    }

    pub(super) fn hover(self) -> Hsla {
        self.text_secondary.opacity(0.06)
    }

    pub(super) fn segmented_track<T: Styled>(self, track: T) -> T {
        track
            .p(px(2.))
            .rounded(px(8.))
            .bg(self.inset_bg)
            .border_1()
            .border_color(self.hairline)
    }

    pub(super) fn segment_border(self) -> Hsla {
        self.surface_bg.blend(self.text_secondary.opacity(0.8))
    }

    pub(super) fn apply(self, cx: &mut App) {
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
            theme.link = self.accent;
            theme.link_hover = theme.primary_hover;
            theme.link_active = theme.primary_active;
            theme.tab_bar = self.inset_bg;
            theme.tab_bar_segmented = self.inset_bg;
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

#[cfg(any(target_os = "macos", test))]
fn web_motion_tokens(reduced: bool) -> String {
    use gpui_kit::base::motion::Easing;
    use std::fmt::Write;

    let tokens = gpui_kit::component::theme::MotionTokens::default();
    let mut css = String::new();
    for (name, duration) in [
        ("fast", tokens.duration_fast),
        ("normal", tokens.duration_normal),
        ("slow", tokens.duration_slow),
    ] {
        let ms = if reduced { 0 } else { duration.as_millis() };
        write!(css, "--tether-duration-{name}:{ms}ms;").unwrap();
    }
    for (name, easing) in [
        ("enter", tokens.easing_enter),
        ("exit", tokens.easing_exit),
        ("move", tokens.easing_move),
    ] {
        if let Easing::CubicBezier { x1, y1, x2, y2 } = easing {
            write!(
                css,
                "--tether-ease-{name}:cubic-bezier({x1},{y1},{x2},{y2});"
            )
            .unwrap();
        }
    }
    css
}

#[cfg(test)]
mod tests {
    use gpui_kit::{base, component::ThemeMode, Rgba, TestAppContext};

    use super::*;

    #[test]
    fn widget_css_uses_palette_colors_and_includes_all_theme_variables() {
        for (dark, expected_mode, background, foreground, error) in [
            (false, "light", "#faf9f7", "#1a1a19", "#a8262d"),
            (true, "dark", "#141414", "#efefed", "#ff8082"),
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
            for (mode, expected) in [
                (
                    ThemeMode::Light,
                    [
                        0xEFEFED, 0xF5F5F3, 0xFAF9F7, 0xFFFFFF, 0xF1F1EE, 0xE8E8E4, 0xE5E5E0,
                        0xD4D4CE, 0x1A1A19, 0x63635E, 0x235A96,
                    ],
                ),
                (
                    ThemeMode::Dark,
                    [
                        0x191919, 0x1B1B1B, 0x141414, 0x222222, 0x282828, 0x303030, 0x2D2D2D,
                        0x3D3D3D, 0xEFEFED, 0xA0A09B, 0x73AFE8,
                    ],
                ),
            ] {
                Theme::change(mode, None, cx);
                let palette = Palette::current(cx);
                assert_eq!(
                    [
                        palette.rail_bg,
                        palette.sidebar_bg,
                        palette.canvas_bg,
                        palette.surface_bg,
                        palette.soft_bg,
                        palette.inset_bg,
                        palette.hairline,
                        palette.control_border,
                        palette.text_primary,
                        palette.text_secondary,
                        palette.accent,
                    ],
                    expected.map(|hex| rgb(hex).into())
                );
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
                assert_eq!(theme.tab_bar_segmented, palette.inset_bg);
                assert_eq!(theme.tab_active, palette.surface_bg);
                assert_eq!(theme.danger, palette.status_error);
                let base = base::Theme::global(cx);
                assert_eq!(base.tokens.colors.selection, theme.selection);
                assert_eq!(base.tokens.colors.foreground, palette.text_primary);

                let luminance = |color: Hsla| {
                    let Rgba { r, g, b, .. } = color.into();
                    let linear = |value: f32| {
                        if value <= 0.04045 {
                            value / 12.92
                        } else {
                            ((value + 0.055) / 1.055).powf(2.4)
                        }
                    };
                    0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b)
                };
                let contrast = |first, second| {
                    let (first, second) = (luminance(first), luminance(second));
                    (first.max(second) + 0.05) / (first.min(second) + 0.05)
                };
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
