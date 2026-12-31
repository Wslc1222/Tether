use super::{layout::layout, parser::*};

const WINDOW_FLOWCHART: &str = include_str!("fixtures/window-flowchart.mmd");

fn text(line: &[Span]) -> String {
    line.iter().map(|span| span.text.as_str()).collect()
}

fn measure(line: &[Span]) -> f32 {
    line.iter()
        .flat_map(|span| span.text.chars())
        .map(|ch| if ch.is_ascii() { 8. } else { 14. })
        .sum()
}

#[test]
fn window_flowchart_preserves_rich_labels_and_invisible_layout_chain() {
    let Diagram::Graph(kind, graph) = parse(WINDOW_FLOWCHART).unwrap() else {
        panic!("应解析为分层图");
    };
    assert_eq!(kind, Kind::Flow);
    assert_eq!(graph.direction, Direction::LeftRight);
    assert_eq!(graph.nodes.len(), 4);
    assert_eq!(graph.nodes[0].text.len(), 3);
    assert_eq!(text(&graph.nodes[0].text[0]), "最左图标栏");
    assert_eq!(
        graph.nodes[0].text[1],
        [Span {
            text: "left_rail".into(),
            bold: true,
            code: false
        }]
    );
    assert_eq!(graph.nodes[2].text.len(), 6);
    assert!(graph.nodes[2].text[1].is_empty());
    assert!(graph.nodes[2].text[3]
        .iter()
        .any(|span| span.bold && span.text == "status_bar"));
    assert_eq!(
        graph
            .edges
            .iter()
            .map(|edge| (edge.from, edge.to, edge.stroke.line))
            .collect::<Vec<_>>(),
        [
            (0, 1, Line::Hidden),
            (1, 2, Line::Hidden),
            (2, 3, Line::Hidden)
        ]
    );
    let scene = layout(Diagram::Graph(kind, graph), measure);
    assert!(scene.connectors.is_empty());
    for pair in scene.nodes.windows(2) {
        let (left, right) = (pair[0].rect, pair[1].rect);
        assert!(right.x > left.right());
        assert!((20.0..=24.0).contains(&(right.x - left.right())));
        assert_eq!(left.y + left.h / 2., right.y + right.h / 2.);
    }
    assert!(scene.nodes[2].text.lines[1].is_empty());
    assert!(scene.nodes[2].rect.h > scene.nodes[1].rect.h);
    assert!(scene.width <= 720.);
    assert!(scene.nodes[2].text.lines.iter().any(|line| {
        line.iter()
            .any(|span| span.bold && span.text == "status_bar")
            && line
                .iter()
                .any(|span| !span.bold && span.text.contains("显示"))
    }));
}

#[test]
fn layered_graph_keeps_arrow_directions_and_nested_group_boundaries() {
    let source = r#"flowchart TD
        %% 布局不使用 Mermaid 样式声明
        classDef node fill:#fff
        class A node
        style B fill:#ddd
        linkStyle 0 stroke:#000
        click A "https://example.com"
        subgraph parent["处理"]
            subgraph child["校验"]
                A(["开始"]) -->|通过| B{有效}
                A & B --> C[(存储)]
            end
        end
        subgraph sibling["反馈"]
            C -- 继续 --> D[[处理]]
            D -. 重试 .-> A
            D == 完成 ==> E((结束))
        end
        E <--> A
        D --> D
        B -.- F{{复核}}
        F --- G(确认)
    "#;
    let Diagram::Graph(kind, graph) = parse(source).unwrap() else {
        panic!("流程图应可解析")
    };
    assert_eq!(
        graph
            .nodes
            .iter()
            .map(|node| node.shape)
            .collect::<Vec<_>>(),
        [
            Shape::Pill,
            Shape::Diamond,
            Shape::Cylinder,
            Shape::Subroutine,
            Shape::Circle,
            Shape::Hexagon,
            Shape::Rounded
        ]
    );
    assert_eq!(graph.groups.len(), 3);
    assert_eq!(graph.groups[1].parent, Some(0));
    assert_eq!(graph.edges.len(), 10);
    assert_eq!(text(&graph.edges[0].text.as_ref().unwrap()[0]), "通过");
    assert_eq!(
        graph.edges[3]
            .text
            .as_ref()
            .map(|label| text(&label[0]))
            .as_deref(),
        Some("继续")
    );
    assert_eq!(graph.edges[4].stroke.line, Line::Dashed);
    assert_eq!(graph.edges[5].stroke.line, Line::Thick);
    assert_eq!(graph.edges[6].stroke.start, Marker::Arrow);
    let scene = layout(Diagram::Graph(kind, graph), measure);
    assert_eq!(scene.frames.len(), 3);
    let (parent, child, sibling) = (
        scene.frames[0].rect,
        scene.frames[1].rect,
        scene.frames[2].rect,
    );
    assert!(parent.x < child.x && parent.y < child.y);
    assert!(parent.right() > child.right() && parent.bottom() > child.bottom());
    assert!(parent.right() < sibling.x);
    assert!(scene.nodes[0].rect.bottom() < scene.nodes[1].rect.y);
    assert!(scene.nodes[2].rect.bottom() < scene.nodes[3].rect.y);
    let feedback = &scene.connectors[4];
    assert!(feedback.points[0].y > feedback.points.last().unwrap().y);
    assert_eq!(feedback.stroke.end, Marker::Arrow);
    assert_eq!(scene.captions.len(), 4);
}

#[test]
fn rich_labels_strip_tags_decode_entities_and_wrap_without_losing_runs() {
    let Diagram::Graph(kind, graph) = parse(r#"graph RL; A[甲<br>乙<br />丙\n<strong>粗<code>码</code></strong><span title="a]>b">&lt;&gt;&amp;&quot;</span> (尾)] --> B[终];"#).unwrap()
    else { panic!("应解析为流程图") };
    let lines = &graph.nodes[0].text;
    assert_eq!(
        lines.iter().map(|line| text(line)).collect::<Vec<_>>(),
        ["甲", "乙", "丙", "粗码<>&\" (尾)"]
    );
    assert_eq!(
        lines[3][1],
        Span {
            text: "码".into(),
            bold: true,
            code: true
        }
    );
    let scene = layout(Diagram::Graph(kind, graph), measure);
    assert!(scene.nodes[0].rect.x > scene.nodes[1].rect.right());
    let scene = layout(parse("graph BT\nA --> B").unwrap(), measure);
    assert!(scene.nodes[0].rect.y > scene.nodes[1].rect.bottom());
    let scene = layout(parse("graph TB\nA --> B").unwrap(), measure);
    assert!(scene.nodes[0].rect.bottom() < scene.nodes[1].rect.y);
}

#[test]
fn sequence_preserves_participant_order_notes_groups_and_self_messages() {
    let source = r#"sequenceDiagram
        actor U as 用户
        participant S as "服务"
        U->>S: 请求
        Note left of U: 客户端
        alt 请求有效
            S-->>U: 返回
            Note over U,S: 读取<br/>缓存
        else 请求失败
            S-xU: 中断
        end
        par 通知
            S--)N: 消息
        and 更新
            S-)S: 自调用
        end
        opt 存储
            N-->S: 落盘
            Note right of N: 后台
        end
        loop 确认
            N->S: 结果
            N--xS: 取消
        end
    "#;
    let Diagram::Sequence(sequence) = parse(source).unwrap() else {
        panic!("应解析为时序图")
    };
    assert_eq!(
        sequence
            .participants
            .iter()
            .map(|name| text(&name[0]))
            .collect::<Vec<_>>(),
        ["用户", "服务", "N"]
    );
    assert_eq!(
        sequence
            .events
            .iter()
            .filter(|event| matches!(event, Event::Note { .. }))
            .count(),
        3
    );
    let scene = layout(Diagram::Sequence(sequence), measure);
    assert_eq!(scene.frames.len(), 4);
    assert_eq!(scene.nodes.len(), 6);
    assert!(scene.nodes[0].rect.right() < scene.nodes[1].rect.x);
    for vertical in &scene.connectors[..3] {
        assert_eq!(vertical.stroke.line, Line::Dashed);
        assert_eq!(vertical.points[0].x, vertical.points[1].x);
    }
    assert!(scene
        .connectors
        .iter()
        .any(|edge| edge.stroke.end == Marker::Open && edge.points.len() == 4));
    assert!(scene
        .connectors
        .iter()
        .any(|edge| edge.stroke.end == Marker::Cross));
}

#[test]
fn state_class_and_entity_diagrams_keep_labels_and_relationships() {
    let Diagram::Graph(Kind::State, state) = parse(
        r#"stateDiagram-v2
        [*] --> s1
        state "等待处理" as s1
        s1 --> s2 : 继续
        s2 --> [*]
    "#,
    )
    .unwrap() else {
        panic!("应解析为状态图")
    };
    assert_eq!(state.nodes[0].shape, Shape::Start);
    assert_eq!(state.nodes[3].shape, Shape::End);
    assert_eq!(text(&state.nodes[1].text[0]), "等待处理");
    assert_eq!(text(&state.edges[1].text.as_ref().unwrap()[0]), "继续");
    let scene = layout(Diagram::Graph(Kind::State, state), measure);
    assert_eq!(scene.nodes[0].rect.w, scene.nodes[0].rect.h);
    assert!(scene.nodes[3].rect.y > scene.nodes[1].rect.bottom());

    let class = layout(
        parse("classDiagram\nclass Parent {\n+String name\n+run()\n}\nParent <|-- Child : 继承")
            .unwrap(),
        measure,
    );
    assert_eq!(class.nodes.len(), 2);
    assert!(class.nodes[0].text.lines[0][0].bold);
    assert_eq!(class.nodes[0].text.lines.len(), 3);
    assert_eq!(class.connectors[0].stroke.start, Marker::Triangle);
    let er = layout(
        parse("erDiagram\nCUSTOMER ||--o{ ORDER : 下单\nORDER {\nint id PK\nstring name\n}")
            .unwrap(),
        measure,
    );
    assert_eq!(er.nodes.len(), 2);
    assert_eq!(text(&er.nodes[1].text.lines[1]), "int id PK");
    assert_eq!(
        er.connectors[0].stroke.end,
        Marker::Cardinality {
            many: true,
            optional: true
        }
    );
}

#[test]
fn incomplete_and_unsupported_diagrams_fail_without_a_partial_scene() {
    for source in [
        "",
        "pie\n\"项目\": 1",
        "flowchart XX\nA --> B",
        "flowchart LR",
        "flowchart LR\nA[未闭合",
        "flowchart LR\nA -->",
        "flowchart LR\nA -->|未闭合",
        "flowchart LR\nsubgraph g\nA --> B",
        "flowchart LR\nA --> B\n# 无效",
        "sequenceDiagram",
        "sequenceDiagram\nA-->>B",
        "sequenceDiagram\nloop 重试\nA->>B: 请求",
        "stateDiagram\nA -->",
        "classDiagram\nclass A {",
        "erDiagram\nA ||--o{",
    ] {
        assert!(parse(source).is_none(), "{source}");
    }
}

#[test]
fn measured_wide_text_wraps_inside_the_node_with_its_style_intact() {
    let content = "W".repeat(55);
    let scene = layout(
        parse(&format!(
            "graph LR\nA[\"<strong><code>{content}</code></strong>\"]"
        ))
        .unwrap(),
        |line| line.iter().map(|span| span.text.len() as f32 * 13.).sum(),
    );
    let node = &scene.nodes[0];
    assert!(node.rect.w <= 270.);
    assert!(node.text.lines.len() > 2);
    let spans = node.text.lines.iter().flatten().collect::<Vec<_>>();
    assert!(spans.iter().all(|span| span.bold && span.code));
    assert_eq!(
        spans
            .iter()
            .map(|span| span.text.as_str())
            .collect::<String>(),
        content
    );
}

#[test]
fn scene_cache_reuses_layout_and_invalidates_on_theme_font_and_scale() {
    use super::{
        cached_scene, estimate_diagram_bytes, estimate_scene_bytes, f32_bits, hsla_bits, layout,
        SceneFontKey, ScenePaletteKey,
    };
    use std::{cell::Cell, sync::Arc};

    let code = "flowchart LR\nA[起点] --> B[终点]";
    let diagram = parse(code).unwrap();
    let base_font = SceneFontKey {
        body: gpui_kit::font("Helvetica"),
        mono: gpui_kit::font("Menlo"),
        font_size_bits: f32_bits(layout::FONT_SIZE),
        scale_bits: f32_bits(2.0),
    };
    let make_palette = |is_dark: bool, accent_l: f32| ScenePaletteKey {
        is_dark,
        colors: [hsla_bits(gpui_kit::hsla(0.5, 0.5, accent_l, 1.0)); 10],
    };
    let light_palette = make_palette(false, 0.4);
    let calls = Cell::new(0usize);
    let counting_measure = |line: &[Span]| {
        calls.set(calls.get() + 1);
        measure(line)
    };

    let first = cached_scene(code, &diagram, base_font.clone(), light_palette, counting_measure);
    let calls_after_first = calls.get();
    assert!(calls_after_first > 0);

    // 相同代码、字体、缩放与配色必须命中缓存，不重复调用 measure。
    let second = cached_scene(code, &diagram, base_font.clone(), light_palette, counting_measure);
    assert!(Arc::ptr_eq(&first, &second));
    assert_eq!(calls.get(), calls_after_first);

    // 主题明暗或关键配色变化必须失效重建。
    let dark_palette = make_palette(true, 0.4);
    let third = cached_scene(code, &diagram, base_font.clone(), dark_palette, counting_measure);
    assert!(!Arc::ptr_eq(&first, &third));
    assert!(calls.get() > calls_after_first);
    let calls_after_dark = calls.get();

    let tinted_palette = make_palette(false, 0.7);
    let fourth = cached_scene(code, &diagram, base_font.clone(), tinted_palette, counting_measure);
    assert!(!Arc::ptr_eq(&first, &fourth));
    assert!(calls.get() > calls_after_dark);
    let calls_after_tint = calls.get();

    // 正文字体、等宽字体、字号或缩放变化均须失效重建。
    let mut alt_body = base_font.clone();
    alt_body.body = gpui_kit::font("Georgia");
    let by_body = cached_scene(code, &diagram, alt_body, light_palette, counting_measure);
    assert!(!Arc::ptr_eq(&first, &by_body));
    let calls_after_body = calls.get();
    assert!(calls_after_body > calls_after_tint);

    let mut alt_mono = base_font.clone();
    alt_mono.mono = gpui_kit::font("Courier");
    let by_mono = cached_scene(code, &diagram, alt_mono, light_palette, counting_measure);
    assert!(!Arc::ptr_eq(&first, &by_mono));
    let calls_after_mono = calls.get();
    assert!(calls_after_mono > calls_after_body);

    let mut alt_size = base_font.clone();
    alt_size.font_size_bits = f32_bits(layout::FONT_SIZE + 1.0);
    let by_size = cached_scene(code, &diagram, alt_size, light_palette, counting_measure);
    assert!(!Arc::ptr_eq(&first, &by_size));
    let calls_after_size = calls.get();
    assert!(calls_after_size > calls_after_mono);

    let mut alt_scale = base_font.clone();
    alt_scale.scale_bits = f32_bits(1.0);
    let by_scale = cached_scene(code, &diagram, alt_scale, light_palette, counting_measure);
    assert!(!Arc::ptr_eq(&first, &by_scale));
    assert!(calls.get() > calls_after_size);

    // 字节估算应显著高于源码字面长度并随图表复杂度增长。
    let small_diagram_bytes = estimate_diagram_bytes(&diagram);
    let small_scene_bytes = estimate_scene_bytes(&first);
    assert!(small_diagram_bytes > code.len());
    assert!(small_scene_bytes > code.len());

    let large_code = "flowchart LR\nA[长节点一] -->|标签| B[长节点二]\nB --> C[长节点三]\nC --> D[长节点四]";
    let large_diagram = parse(large_code).unwrap();
    let large_scene = cached_scene(
        large_code,
        &large_diagram,
        base_font,
        light_palette,
        counting_measure,
    );
    assert!(estimate_diagram_bytes(&large_diagram) > small_diagram_bytes);
    assert!(estimate_scene_bytes(&large_scene) > small_scene_bytes);
}

#[test]
fn scene_palette_key_tracks_every_rendered_color() {
    use super::ScenePaletteKey;
    use crate::ui::palette::Palette;

    let base = Palette::with_accent(true, 0x2563EB);
    let base_key = ScenePaletteKey::from_palette(base);
    let mut modified = base;
    modified.md_code = gpui_kit::hsla(0.1, 0.8, 0.6, 1.0);
    assert_ne!(base_key, ScenePaletteKey::from_palette(modified));
    let mut modified = base;
    modified.hairline = gpui_kit::hsla(0.2, 0.7, 0.5, 1.0);
    assert_ne!(base_key, ScenePaletteKey::from_palette(modified));
    let mut modified = base;
    modified.inset_bg = gpui_kit::hsla(0.3, 0.6, 0.4, 1.0);
    assert_ne!(base_key, ScenePaletteKey::from_palette(modified));
    let mut modified = base;
    modified.accent = gpui_kit::hsla(0.4, 0.5, 0.3, 1.0);
    assert_ne!(base_key, ScenePaletteKey::from_palette(modified));
    let mut modified = base;
    modified.canvas_bg = gpui_kit::hsla(0.5, 0.4, 0.2, 1.0);
    assert_ne!(base_key, ScenePaletteKey::from_palette(modified));
}
