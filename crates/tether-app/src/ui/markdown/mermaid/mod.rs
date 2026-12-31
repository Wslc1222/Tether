use std::{
    cell::RefCell,
    hash::{DefaultHasher, Hash, Hasher},
    rc::Rc,
    sync::Arc,
};

use gpui_kit::{component::ActiveTheme, App, SharedString, Window};

use crate::ui::{
    markdown::{
        rich_block::{RichBlockInput, RichBlockRender, RichBlockRenderer},
        RenderCache,
    },
    palette::Palette,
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
        let font_key = SceneFontKey {
            body: fonts.body.clone(),
            mono: fonts.mono.clone(),
            font_size_bits: f32_bits(layout::FONT_SIZE),
            scale_bits: f32_bits(window.scale_factor()),
        };
        let palette_key = ScenePaletteKey::from_palette(input.palette);
        let text_system = window.text_system();
        let scene = cached_scene(input.code, &diagram, font_key, palette_key, |line| {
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
            body: view::render(&scene, fonts, input.palette, input.block_key),
            extra_actions: vec![],
            source_override: None,
        })
    }
}

const DIAGRAM_CACHE_CAPACITY: usize = 64;
const DIAGRAM_CACHE_BYTES: usize = 2 * 1024 * 1024;
const SCENE_CACHE_CAPACITY: usize = 64;
const SCENE_CACHE_BYTES: usize = 8 * 1024 * 1024;

#[derive(Clone, Debug, Eq, PartialEq, Hash)]
struct SceneFontKey {
    body: gpui_kit::Font,
    mono: gpui_kit::Font,
    font_size_bits: u32,
    scale_bits: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
struct ScenePaletteKey {
    is_dark: bool,
    colors: [[u32; 4]; 10],
}

fn f32_bits(value: f32) -> u32 {
    if value == 0.0 {
        0
    } else {
        value.to_bits()
    }
}

fn hsla_bits(color: gpui_kit::Hsla) -> [u32; 4] {
    [
        f32_bits(color.h),
        f32_bits(color.s),
        f32_bits(color.l),
        f32_bits(color.a),
    ]
}

impl ScenePaletteKey {
    fn from_palette(palette: Palette) -> Self {
        Self {
            is_dark: palette.is_dark,
            colors: [
                hsla_bits(palette.md_code),
                hsla_bits(palette.text_primary),
                hsla_bits(palette.text_body),
                hsla_bits(palette.text_secondary),
                hsla_bits(palette.hairline),
                hsla_bits(palette.inset_bg),
                hsla_bits(palette.control_border),
                hsla_bits(palette.soft_bg),
                hsla_bits(palette.accent),
                hsla_bits(palette.canvas_bg),
            ],
        }
    }
}

struct CachedScene {
    code_hash: u64,
    code: SharedString,
    font_key: SceneFontKey,
    palette_key: ScenePaletteKey,
    scene: Arc<layout::Scene>,
}

fn hash_code(code: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    code.hash(&mut hasher);
    hasher.finish()
}

fn scene_cache_key(
    code_hash: u64,
    font_key: &SceneFontKey,
    palette_key: &ScenePaletteKey,
) -> u64 {
    let mut hasher = DefaultHasher::new();
    code_hash.hash(&mut hasher);
    font_key.hash(&mut hasher);
    palette_key.hash(&mut hasher);
    hasher.finish()
}

fn estimate_label_bytes(label: &parser::Label) -> usize {
    label
        .iter()
        .map(|line| {
            std::mem::size_of::<Vec<parser::Span>>()
                + line
                    .iter()
                    .map(|span| std::mem::size_of::<parser::Span>() + span.text.len())
                    .sum::<usize>()
        })
        .sum()
}

fn estimate_diagram_bytes(diagram: &parser::Diagram) -> usize {
    use parser::{Diagram, Event};

    std::mem::size_of::<Diagram>()
        + match diagram {
            Diagram::Graph(_, graph) => {
                graph
                    .nodes
                    .iter()
                    .map(|node| {
                        std::mem::size_of::<parser::Node>() + estimate_label_bytes(&node.text)
                    })
                    .sum::<usize>()
                    + graph
                        .edges
                        .iter()
                        .map(|edge| {
                            std::mem::size_of::<parser::Edge>()
                                + edge.text.as_ref().map_or(0, estimate_label_bytes)
                        })
                        .sum::<usize>()
                    + graph
                        .groups
                        .iter()
                        .map(|group| {
                            std::mem::size_of::<parser::Group>() + estimate_label_bytes(&group.text)
                        })
                        .sum::<usize>()
                    + graph.ids_bytes()
            }
            Diagram::Sequence(sequence) => {
                sequence
                    .participants
                    .iter()
                    .map(|name| std::mem::size_of::<parser::Label>() + estimate_label_bytes(name))
                    .sum::<usize>()
                    + sequence
                        .events
                        .iter()
                        .map(|event| {
                            std::mem::size_of::<Event>()
                                + match event {
                                    Event::Message(edge) => {
                                        edge.text.as_ref().map_or(0, estimate_label_bytes)
                                    }
                                    Event::Note { text, .. }
                                    | Event::Open(text)
                                    | Event::Branch(text) => estimate_label_bytes(text),
                                    Event::End => 0,
                                }
                        })
                        .sum::<usize>()
                    + sequence.ids_bytes()
            }
        }
}

fn estimate_scene_bytes(scene: &layout::Scene) -> usize {
    std::mem::size_of::<layout::Scene>()
        + scene
            .frames
            .iter()
            .map(|frame| {
                std::mem::size_of::<layout::Frame>() + estimate_label_bytes(&frame.title.lines)
            })
            .sum::<usize>()
        + scene
            .nodes
            .iter()
            .map(|node| {
                std::mem::size_of::<layout::BoxNode>() + estimate_label_bytes(&node.text.lines)
            })
            .sum::<usize>()
        + scene
            .connectors
            .iter()
            .map(|connector| {
                std::mem::size_of::<layout::Connector>()
                    + connector.points.len() * std::mem::size_of::<layout::Point>()
            })
            .sum::<usize>()
        + scene
            .captions
            .iter()
            .map(|caption| {
                std::mem::size_of::<layout::Caption>() + estimate_label_bytes(&caption.text.lines)
            })
            .sum::<usize>()
}

fn cached_scene(
    code: &str,
    diagram: &parser::Diagram,
    font_key: SceneFontKey,
    palette_key: ScenePaletteKey,
    measure: impl Fn(&[parser::Span]) -> f32,
) -> Arc<layout::Scene> {
    thread_local! {
        static CACHE: RefCell<RenderCache<u64, CachedScene>> =
            RefCell::new(RenderCache::new(SCENE_CACHE_CAPACITY, SCENE_CACHE_BYTES));
    }
    let code_hash = hash_code(code);
    let key = scene_cache_key(code_hash, &font_key, &palette_key);
    CACHE.with_borrow_mut(|cache| {
        if let Some(entry) = cache.get_mut(&key) {
            if entry.code_hash == code_hash
                && entry.code.as_ref() == code
                && entry.font_key == font_key
                && entry.palette_key == palette_key
            {
                return Arc::clone(&entry.scene);
            }
        }
        let scene = Arc::new(layout::layout(diagram.clone_for_layout(), measure));
        let bytes = std::mem::size_of::<CachedScene>() + code.len() + estimate_scene_bytes(&scene);
        cache.insert(
            key,
            CachedScene {
                code_hash,
                code: code.into(),
                font_key,
                palette_key,
                scene: Arc::clone(&scene),
            },
            bytes,
        );
        scene
    })
}

fn parsed_diagram(code: &str) -> Option<Rc<parser::Diagram>> {
    thread_local! {
        static CACHE: RefCell<RenderCache<SharedString, Option<Rc<parser::Diagram>>>> =
            RefCell::new(RenderCache::new(DIAGRAM_CACHE_CAPACITY, DIAGRAM_CACHE_BYTES));
    }
    CACHE.with_borrow_mut(|cache| {
        if let Some(diagram) = cache.get_mut(code) {
            return diagram.clone();
        }
        let diagram = parser::parse(code).map(Rc::new);
        let bytes = code.len() + diagram.as_deref().map_or(0, estimate_diagram_bytes);
        cache.insert(code.into(), diagram.clone(), bytes);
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
