use std::{cell::RefCell, rc::Rc};

use gpui_kit::{component::ActiveTheme, App, SharedString, Window};

use crate::ui::markdown::{
    rich_block::{RichBlockInput, RichBlockRender, RichBlockRenderer},
    RenderCache,
};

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

        let diagram = parsed_diagram(input.code)?;
        let label = match diagram.as_ref() {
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
        let scene = layout::layout(diagram.clone_for_layout(), |line| {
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

fn parsed_diagram(code: &str) -> Option<Rc<parser::Diagram>> {
    thread_local! {
        static CACHE: RefCell<RenderCache<SharedString, Option<Rc<parser::Diagram>>>> =
            RefCell::new(RenderCache::new(64, 2 * 1024 * 1024));
    }
    CACHE.with_borrow_mut(|cache| {
        if let Some(diagram) = cache.get_mut(code) {
            return diagram.clone();
        }
        let diagram = parser::parse(code).map(Rc::new);
        cache.insert(code.into(), diagram.clone(), code.len());
        diagram
    })
}

// 布局消耗输入。只复制布局使用的数据，解析器用于按名称查找节点的索引留在缓存中。
impl parser::Diagram {
    fn clone_for_layout(&self) -> Self {
        use parser::{Diagram, Edge, Event, Graph, Group, Node, NoteSide, Sequence};

        let edge = |edge: &Edge| Edge {
            from: edge.from,
            to: edge.to,
            stroke: edge.stroke,
            text: edge.text.clone(),
        };
        match self {
            Diagram::Graph(kind, graph) => {
                let mut copy = Graph::default();
                copy.direction = graph.direction;
                copy.nodes = graph
                    .nodes
                    .iter()
                    .map(|node| Node {
                        text: node.text.clone(),
                        shape: node.shape,
                        group: node.group,
                    })
                    .collect();
                copy.edges = graph.edges.iter().map(edge).collect();
                copy.groups = graph
                    .groups
                    .iter()
                    .map(|group| Group {
                        text: group.text.clone(),
                        parent: group.parent,
                    })
                    .collect();
                Diagram::Graph(*kind, copy)
            }
            Diagram::Sequence(sequence) => {
                let mut copy = Sequence::default();
                copy.participants = sequence.participants.clone();
                copy.events = sequence
                    .events
                    .iter()
                    .map(|event| match event {
                        Event::Message(message) => Event::Message(edge(message)),
                        Event::Note {
                            from,
                            to,
                            side,
                            text,
                        } => Event::Note {
                            from: *from,
                            to: *to,
                            side: match side {
                                NoteSide::Left => NoteSide::Left,
                                NoteSide::Right => NoteSide::Right,
                                NoteSide::Over => NoteSide::Over,
                            },
                            text: text.clone(),
                        },
                        Event::Open(label) => Event::Open(label.clone()),
                        Event::Branch(label) => Event::Branch(label.clone()),
                        Event::End => Event::End,
                    })
                    .collect();
                Diagram::Sequence(copy)
            }
        }
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
#[test]
fn mermaid_cache_reuses_parsing_across_blocks() {
    let code = "flowchart TD\nA --> B";
    let first = parsed_diagram(code).unwrap();
    assert!(Rc::ptr_eq(&first, &parsed_diagram(code).unwrap()));
    assert!(!Rc::ptr_eq(
        &first,
        &parsed_diagram("flowchart TD\nB --> C").unwrap()
    ));
}
