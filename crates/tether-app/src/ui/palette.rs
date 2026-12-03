use gpui_kit::{
    base::apply_system_reduce_motion,
    component::{ActiveTheme, Theme},
    px, rgb, App, Hsla, Window,
};
use tether_core::RunnerBrand;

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
    pub(super) brain_accent: Hsla,
    pub(super) unread_dot: Hsla,
    pub(super) status_ok: Hsla,
    pub(super) status_warning: Hsla,
    pub(super) status_error: Hsla,
    pub(crate) is_dark: bool,
}

pub(crate) fn sync(window: &mut Window, cx: &mut App) {
    Theme::sync_system_appearance(Some(window), cx);
    apply_system_reduce_motion(cx);
    Palette::current(cx).apply(cx);
}

impl Palette {
    pub(crate) fn new(dark: bool) -> Self {
        let color = |light, night| Hsla::from(rgb(if dark { night } else { light }));
        Self {
            rail_bg: color(0xEDF0F3, 0x1C1D22),
            sidebar_bg: color(0xF4F5F7, 0x202126),
            canvas_bg: color(0xFFFFFF, 0x16171B),
            surface_bg: color(0xFFFFFF, 0x21232A),
            soft_bg: color(0xF4F5F7, 0x21232A),
            inset_bg: color(0xEDF0F3, 0x292C34),
            hairline: color(0xE3E6EC, 0x2D3038),
            control_border: color(0xD4DAE5, 0x3A3E49),
            text_primary: color(0x212631, 0xECEEF3),
            text_secondary: color(0x5D687A, 0x9EA6B5),
            text_body: color(0x212631, 0xE4E7EE),
            md_heading: color(0x8A6218, 0xE8D4A2),
            md_table_head: color(0x7A5614, 0xD8C596),
            md_strong: color(0xB8434A, 0xE9A08E),
            md_code: color(0x1B7A54, 0x7AD1A8),
            md_code_bg: color(0xEFF5F2, 0x212529),
            md_link: color(0x3B5BDB, 0x8FA8FF),
            tool_verb: color(0x2563A8, 0x7DB7F0),
            syntax_keyword: color(0x4A5DB5, 0xA8B4FF),
            syntax_string: color(0x1B7A54, 0x7AD1A8),
            syntax_function: color(0x2563A8, 0x7DB7F0),
            syntax_constant: color(0x9A5B13, 0xE5B583),
            syntax_comment: color(0x6E7787, 0x7B8498),
            accent: color(0x4A5DB5, 0xA3AFF2),
            accent_foreground: color(0xFFFFFF, 0x16171B),
            brain_accent: color(0xD4790A, 0xF5AE52),
            unread_dot: color(0xE5484D, 0xFF5C5C),
            status_ok: color(0x24734C, 0x7AC8A0),
            status_warning: color(0xD48806, 0xF5B942),
            status_error: color(0xE5484D, 0xFF5C5C),
            is_dark: dark,
        }
    }

    pub(super) fn current(cx: &App) -> Self {
        Self::new(cx.theme().is_dark())
    }

    #[cfg(any(target_os = "macos", test))]
    pub(crate) fn widget_theme(self) -> (&'static str, String) {
        let mode = if self.is_dark { "dark" } else { "light" };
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
            ("destructive", self.md_strong),
            ("input", self.control_border),
            ("ring", self.accent),
            ("link", self.md_link),
            ("success", self.status_ok),
            ("warning", self.syntax_constant),
            ("error", self.md_strong),
            ("blue", self.md_link),
            ("orange", self.brain_accent),
            ("green", self.status_ok),
            ("red", self.md_strong),
            ("purple", self.accent),
            ("yellow", self.syntax_constant),
            ("chart-1", self.md_link),
            ("chart-2", self.status_ok),
            ("chart-3", self.brain_accent),
            ("chart-4", self.md_strong),
            ("chart-5", self.accent),
            ("chart-6", self.tool_verb),
            ("viz-series-1", self.md_link),
            ("viz-series-2", self.status_ok),
            ("viz-series-3", self.brain_accent),
            ("viz-series-4", self.md_strong),
            ("viz-series-5", self.accent),
            ("viz-series-6", self.tool_verb),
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
        css.push_str(concat!(
            "}",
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

    pub(super) fn selection(self) -> Hsla {
        self.accent.opacity(0.12)
    }

    pub(super) fn hover(self) -> Hsla {
        self.text_secondary.opacity(0.10)
    }

    pub(super) fn apply(self, cx: &mut App) {
        Theme::update(cx, |theme| {
            theme.radius = px(8.);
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
            theme.selection = self.accent.opacity(0.24);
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
            theme.tab_bar = if self.is_dark {
                self.sidebar_bg
            } else {
                self.inset_bg
            };
            theme.tab_bar_segmented = if self.is_dark {
                self.canvas_bg
            } else {
                self.inset_bg
            };
            theme.tab = self.soft_bg;
            theme.tab_foreground = self.text_secondary;
            theme.tab_active = if self.is_dark {
                rgb(0x424957).into()
            } else {
                self.surface_bg
            };
            theme.tab_active_foreground = self.text_primary;
            theme.success = self.status_ok;
            theme.success_foreground = self.accent_foreground;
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

#[cfg(test)]
mod tests {
    use gpui_kit::{base, component::ThemeMode, Rgba, TestAppContext};

    use super::*;

    #[test]
    fn widget_css_uses_palette_colors_and_includes_all_theme_variables() {
        for (dark, expected_mode, background, foreground) in [
            (false, "light", "#ffffff", "#212631"),
            (true, "dark", "#16171b", "#eceef3"),
        ] {
            let (mode, css) = Palette::new(dark).widget_theme();
            assert_eq!(mode, expected_mode);
            assert!(css.contains(&format!("color-scheme: {mode};")));
            assert!(css.contains(&format!("--background:{background};")));
            assert!(css.contains(&format!("--foreground:{foreground};")));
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
                "destructive",
                "input",
                "ring",
                "link",
                "success",
                "warning",
                "error",
                "blue",
                "orange",
                "green",
                "red",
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
    fn penpot_colors_and_component_tokens_follow_both_appearances(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            for (mode, expected, semantic) in [
                (
                    ThemeMode::Light,
                    [
                        0xEDF0F3, 0xF4F5F7, 0xFFFFFF, 0xFFFFFF, 0xE3E6EC, 0x212631, 0x5D687A,
                        0x4A5DB5, 0x24734C,
                    ],
                    [
                        0x212631, 0x8A6218, 0x7A5614, 0xB8434A, 0x1B7A54, 0xEFF5F2, 0x3B5BDB,
                        0x2563A8, 0x4A5DB5, 0x1B7A54, 0x2563A8, 0x9A5B13, 0x6E7787,
                    ],
                ),
                (
                    ThemeMode::Dark,
                    [
                        0x1C1D22, 0x202126, 0x16171B, 0x21232A, 0x2D3038, 0xECEEF3, 0x9EA6B5,
                        0xA3AFF2, 0x7AC8A0,
                    ],
                    [
                        0xE4E7EE, 0xE8D4A2, 0xD8C596, 0xE9A08E, 0x7AD1A8, 0x212529, 0x8FA8FF,
                        0x7DB7F0, 0xA8B4FF, 0x7AD1A8, 0x7DB7F0, 0xE5B583, 0x7B8498,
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
                        palette.hairline,
                        palette.text_primary,
                        palette.text_secondary,
                        palette.accent,
                        palette.status_ok,
                    ],
                    expected.map(|hex| rgb(hex).into())
                );
                assert_eq!(
                    [
                        palette.text_body,
                        palette.md_heading,
                        palette.md_table_head,
                        palette.md_strong,
                        palette.md_code,
                        palette.md_code_bg,
                        palette.md_link,
                        palette.tool_verb,
                        palette.syntax_keyword,
                        palette.syntax_string,
                        palette.syntax_function,
                        palette.syntax_constant,
                        palette.syntax_comment,
                    ],
                    semantic.map(|hex| rgb(hex).into()),
                );
                palette.apply(cx);
                let theme = cx.theme();
                assert_eq!(theme.ring, palette.accent);
                assert_eq!(theme.button_primary, palette.accent);
                assert_eq!(theme.tokens.button_primary, palette.accent.into());
                assert_eq!(theme.table_head, palette.soft_bg);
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
                for (text, background) in [
                    (palette.text_primary, palette.canvas_bg),
                    (palette.text_secondary, palette.surface_bg),
                    (palette.text_secondary, palette.sidebar_bg),
                    (palette.accent, palette.canvas_bg),
                    (palette.accent_foreground, palette.accent),
                    (theme.tab_foreground, theme.tab),
                    (theme.tab_foreground, theme.tab_bar),
                    (theme.tab_foreground, theme.tab_bar_segmented),
                    (theme.tab_active_foreground, theme.tab_active),
                    (
                        theme.tab_active_foreground,
                        theme.tab_bar_segmented.blend(palette.hover()),
                    ),
                ] {
                    let ratio = contrast(text, background);
                    assert!(ratio >= 4.5, "{mode:?}: {ratio}");
                }
                let track = theme.tab_bar_segmented;
                let indicator = theme.tab_active;
                let edge = indicator.blend(theme.tab_foreground.opacity(0.8));
                assert!(luminance(indicator) > luminance(track));
                assert!(contrast(edge, track) >= 3., "{mode:?}: 分段选中态描边");
                assert!(contrast(theme.tab_active, theme.tab_bar) >= 1.1);
            }
        });
    }
}
