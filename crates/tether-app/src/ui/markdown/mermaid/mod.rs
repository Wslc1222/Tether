use gpui_kit::{component::ActiveTheme, App, Window};

use crate::ui::markdown::rich_block::{RichBlockInput, RichBlockRender, RichBlockRenderer};

mod layout;
mod parser;
mod view;

pub(super) struct MermaidRenderer;

impl RichBlockRenderer for MermaidRenderer {
    fn matches(&self, language: &str) -> bool {
        language.trim().eq_ignore_ascii_case("mermaid")
    }

    fn render(
        &self,
        input: &RichBlockInput<'_>,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<RichBlockRender> {
        use parser::{Diagram, Kind};

        let diagram = parser::parse(input.code)?;
        let label = match &diagram {
            Diagram::Graph(Kind::Flow, _) => "Mermaid · 流程图",
            Diagram::Graph(Kind::State, _) => "Mermaid · 状态图",
            Diagram::Graph(Kind::Class, _) => "Mermaid · 类图",
            Diagram::Graph(Kind::Er, _) => "Mermaid · 实体关系图",
            Diagram::Sequence(_) => "Mermaid · 时序图",
        };
        let fonts = view::Fonts {
            body: window.text_style().font(),
            mono: gpui_kit::font(cx.theme().mono_font_family.clone()),
        };
        let text_system = window.text_system();
        let scene = layout::layout(diagram, |line| {
            let (text, runs) = fonts.line(line, input.palette);
            if runs.is_empty() {
                return 0.;
            }
            f32::from(
                text_system
                    .shape_line(text, gpui_kit::px(layout::FONT_SIZE), &runs, None)
                    .width(),
            )
        });
        Some(RichBlockRender {
            label: label.into(),
            body: view::render(scene, fonts, input.palette, input.block_key),
            extra_actions: vec![],
            source_override: None,
        })
    }
}

#[cfg(test)]
mod tests;
