use std::{
    fs,
    sync::{Arc, Mutex},
};

use gpui_kit::{
    base::{
        test_support::{begin_frame, texts},
        text::{MarkdownExtensions, TextView},
    },
    component::{Theme, ThemeMode},
    div, px, size, AppContext, Context, Entity, ParentElement, Render, TestAppContext,
    VisualTestContext, Window,
};

use super::{
    changed_file_target, link_target, normalize_embeds, parse_code_block, CodeBlock, LinkTarget,
};

struct MarkdownSample(Arc<Mutex<Vec<(String, String)>>>);

impl Render for MarkdownSample {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl gpui_kit::IntoElement {
        let blocks = self.0.clone();
        TextView::markdown(
            "sample",
            "# 一级\n\n## 二级\n\n### 三级\n\n#### 四级\n\n**Rust + GPUI** 和 *斜体*。\n\n| 模块 | 职责 |\n| --- | --- |\n| `core` | [架构][doc] |\n\n> ~~~bash extra\n> printf '你好'\n> ~~~\n\n- 无序\n\n1. 有序\n\n[doc]: https://example.com\n\n````rust\nlet fence = \"```\";",
        )
        .markdown_extensions(MarkdownExtensions::default()
            .block_parser(parse_code_block)
            .block_renderer("code-card", move |node, _, _| {
                let block = node.data::<CodeBlock>().unwrap();
                blocks.lock().unwrap().push((block.language.to_string(), block.code.to_string()));
                div().child(block.code.clone())
            }))
        .table_actions(|table, _, _| {
            assert_eq!(table.headers[0].as_str(), "模块");
            assert_eq!(table.rows[0].iter().map(|cell| cell.as_str()).collect::<Vec<_>>(), ["core", "架构"]);
            div()
        })
    }
}

#[gpui_kit::test]
fn native_markdown_parses_gfm_and_hands_fenced_blocks_to_code_cards(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let blocks = Arc::new(Mutex::new(Vec::new()));
    cx.open_window(size(px(720.), px(540.)), |_, _| {
        MarkdownSample(blocks.clone())
    });
    cx.run_until_parked();
    let blocks = blocks.lock().unwrap();
    assert!(blocks
        .iter()
        .any(|block| block.0 == "bash" && block.1 == "printf '你好'"));
    assert!(blocks
        .iter()
        .any(|block| block.0 == "rust" && block.1.contains("let fence = \"```\";")));
}

struct TableSample {
    view: Entity<super::TetherWindow>,
    source: String,
}

impl Render for TableSample {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl gpui_kit::IntoElement {
        self.view.update(cx, |_, cx| {
            super::TetherWindow::markdown(
                "table-sample",
                &self.source,
                None,
                &super::FileSource::Focus,
                cx,
            )
        })
    }
}

#[gpui_kit::test]
fn markdown_tables_wrap_long_chinese_and_inline_code_and_scroll_to_the_last_column(
    cx: &mut TestAppContext,
) {
    use gpui_kit::{point, ScrollDelta, ScrollEvent};

    let chinese = "中文内容，完整保留。".repeat(9);
    let code = "long_module::".repeat(17) + "final_symbol";
    let headers = (0..12)
        .map(|i| match i {
            0 => "[字段 00](https://example.com/start)".into(),
            11 => "[字段 11][doc]".into(),
            _ => format!("字段 {i:02}"),
        })
        .collect::<Vec<_>>()
        .join(" | ");
    let delimiter = ["---"; 12].join(" | ");
    let width = px(520.);
    let height = px(520.);
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(width, height), |window, cx| TableSample {
        view: cx.new(|cx| super::TetherWindow::loading(window, cx, super::super::View::Command, false)),
        source: format!(
            "| 说明 |\n| --- |\n| **{chinese}** |\n\n| 代码 |\n| --- |\n| `{code}` |\n\n| {headers} |\n| {delimiter} |\n\n[doc]: https://example.com/docs"
        ),
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    let draw = |visual: &mut VisualTestContext| {
        visual.update(|window, cx| {
            begin_frame(window);
            window.draw(cx).clear(cx);
            texts(window)
        })
    };
    let mut scroll_at = None;
    for mode in [ThemeMode::Light, ThemeMode::Dark] {
        visual.update(|_, cx| Theme::change(mode, None, cx));
        let drawn = draw(&mut visual);
        let description = drawn
            .iter()
            .find(|text| text.text() == chinese && text.visible())
            .unwrap();
        assert!(description.bounds().size.height > px(20.));
        assert!(description.bounds().right() <= width);
        let code_lines: Vec<_> = drawn
            .iter()
            .filter(|text| {
                text.text().contains("long_module") || text.text().ends_with("final_symbol")
            })
            .collect();
        assert!(code_lines.len() > 1);
        assert!(
            code_lines
                .iter()
                .all(|line| line.visible() && line.bounds().right() <= width),
            "{code_lines:?}"
        );
        assert_eq!(
            code_lines
                .iter()
                .map(|line| line.text())
                .collect::<String>(),
            code
        );
        assert!(!drawn
            .iter()
            .any(|text| text.text() == "字段 11" && text.visible()));
        let first = drawn
            .iter()
            .find(|text| text.text() == "字段 00" && text.visible())
            .unwrap();
        let at = point(first.bounds().left() + px(12.), first.bounds().center().y);
        visual.simulate_click(at, Default::default());
        assert_eq!(
            cx.opened_url().as_deref(),
            Some("https://example.com/start")
        );
        scroll_at = Some(first.bounds().center());
    }
    visual.simulate_event(ScrollEvent {
        position: scroll_at.unwrap(),
        delta: ScrollDelta::Pixels(point(px(-1200.), px(0.))),
        ..Default::default()
    });
    let drawn = draw(&mut visual);
    let last = drawn
        .iter()
        .find(|text| text.text() == "字段 11" && text.visible())
        .unwrap();
    assert!(last.bounds().right() <= width);
    visual.simulate_click(
        point(last.bounds().left() + px(12.), last.bounds().center().y),
        Default::default(),
    );
    assert_eq!(cx.opened_url().as_deref(), Some("https://example.com/docs"));
    let copy = visual.debug_bounds("copy-table").unwrap();
    visual.simulate_click(copy.center(), Default::default());
    let copied = visual.read_from_clipboard().unwrap().text().unwrap();
    assert!(copied.contains("字段 11") && copied.contains("[doc]: <https://example.com/docs>"));
}

#[gpui_kit::test]
fn markdown_three_column_report_fits_the_reading_width(cx: &mut TestAppContext) {
    let width = px(520.);
    let code = "国际订单号：334563579492（非本单）；国内订单号：daw260808195228174";
    let right = concat!(
        "保留备注原文和解析结果。需要回溯时可核对证据，且不丢失用于外部对账的原始信息。",
        "这一列还记录跨系统追溯时应核对的时间、上下游单号以及原始字段的出处。",
        "核对人可以按实际订单逐项复查，确认重复单号来自其他分支并保留结论和记录。",
    );
    let source = format!(
        "| 方案 | 做法 | 优点 |\n| --- | --- | --- |\n\
         | **推荐** | `{code}` 分开保存在 `备注原文` 和 `识别订单号`。 | **{right}** |\n\
         | 另一方案 | 取 `EvidenceRecord.text`，另查 `EvidenceRecord.metadata`。对当前订单逐项回看备注发生变更时和日志同步完成时对应的原始记录，保留关联证据。 | 既能排查来源，也能完整关闭这条关联核对记录。 |"
    );
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(width, px(500.)), |window, cx| TableSample {
        view: cx
            .new(|cx| super::TetherWindow::loading(window, cx, super::super::View::Command, false)),
        source,
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    for mode in [ThemeMode::Light, ThemeMode::Dark] {
        visual.update(|window, cx| {
            Theme::change(mode, None, cx);
            begin_frame(window);
            window.draw(cx).clear(cx);
            let drawn = texts(window);
            for text in ["方案", "做法", "优点", "EvidenceRecord.metadata", right] {
                let draw = drawn
                    .iter()
                    .find(|draw| draw.text() == text)
                    .unwrap_or_else(|| panic!("找不到 {text:?}，实际绘制内容为 {drawn:?}"));
                assert!(draw.visible() && draw.bounds().right() <= width, "{draw:?}");
                if text == right {
                    assert!(draw.bounds().size.height > px(20.), "{draw:?}");
                }
            }
            let code_lines: Vec<_> = drawn
                .iter()
                .filter(|draw| code.contains(draw.text()))
                .collect();
            assert!(code_lines.len() > 1);
            assert_eq!(
                code_lines
                    .iter()
                    .map(|draw| draw.text())
                    .collect::<String>(),
                code
            );
            assert!(code_lines
                .iter()
                .all(|draw| draw.visible() && draw.bounds().right() <= width));
        });
    }
}

#[test]
fn markdown_routes_external_links_and_resolves_existing_local_files_and_directories() {
    let temp = tempfile::tempdir().unwrap();
    let workspace = temp.path().join("workspace");
    fs::create_dir(&workspace).unwrap();
    fs::write(workspace.join("设计 说明.md"), "").unwrap();
    fs::write(temp.path().join("outside.md"), "").unwrap();
    let inside = workspace.join("设计 说明.md");
    let outside = temp.path().join("outside.md");
    let file_url = url::Url::from_file_path(&outside).unwrap();
    for (href, base, expected, anchor) in [
        (
            "%E8%AE%BE%E8%AE%A1%20%E8%AF%B4%E6%98%8E.md#L10-L20".to_owned(),
            Some(workspace.as_path()),
            &inside,
            Some("L10-L20"),
        ),
        (
            "设计 说明.md:12:8".to_owned(),
            Some(workspace.as_path()),
            &inside,
            Some("L12C8"),
        ),
        (format!("{file_url}#L5C3"), None, &outside, Some("L5C3")),
        (
            "../outside.md".to_owned(),
            Some(workspace.as_path()),
            &outside,
            None,
        ),
        (
            "outside.md:13".to_owned(),
            Some(temp.path()),
            &outside,
            Some("L13"),
        ),
        (workspace.display().to_string(), None, &workspace, None),
    ] {
        assert_eq!(
            link_target(&href, base),
            Some(LinkTarget::Local(
                expected.clone(),
                anchor.map(str::to_owned)
            )),
            "{href}"
        );
    }
    for href in [
        "javascript:void(0)",
        "missing.md",
        "#L10",
        "file://remote/example",
    ] {
        assert!(link_target(href, Some(&workspace)).is_none(), "{href}");
    }
    for href in [
        "https://example.com",
        "http://example.com",
        "mailto:team@example.com",
    ] {
        assert!(matches!(
            link_target(href, None),
            Some(LinkTarget::External(_))
        ));
    }
    let literal = workspace.join("改动?#.rs");
    fs::write(&literal, "").unwrap();
    assert_eq!(
        changed_file_target("改动?#.rs", Some(&workspace)),
        Some(literal)
    );
    assert_eq!(changed_file_target("missing.md", Some(&workspace)), None);
}

#[test]
fn embed_tags_become_closed_code_blocks_outside_code_literals() {
    for (source, expected_src) in [
        (
            r#"<agent-embed src="file:///a.html"></agent-embed>"#,
            "file:///a.html",
        ),
        (
            r#"<agent-embed variant="small" src="file:///b.html" />"#,
            "file:///b.html",
        ),
        (
            r#"前文 <agent-embed src="file:///c.html"></agent-embed> 后文"#,
            "file:///c.html",
        ),
        (r#"<AGENT-EMBED src="file:///d.html">"#, "file:///d.html"),
    ] {
        let expanded = normalize_embeds(source);
        let root = markdown::to_mdast(&expanded, &markdown::ParseOptions::gfm()).unwrap();
        let blocks: Vec<_> = root
            .children()
            .unwrap()
            .iter()
            .filter_map(|node| match node {
                markdown::mdast::Node::Code(block) => Some(block),
                _ => None,
            })
            .collect();
        let [block] = blocks.as_slice() else {
            panic!("{expanded}");
        };
        assert_eq!(block.lang.as_deref(), Some("agent-embed"));
        assert_eq!(block.value, expected_src);
        assert!(expanded[..block.position.as_ref().unwrap().end.offset].ends_with("~~~"));
        if source.starts_with("前文") {
            assert!(expanded.starts_with("前文"));
            assert!(expanded.ends_with("后文"));
        }
    }
    let tag = r#"<agent-embed src="file:///literal.html"></agent-embed>"#;
    for source in [
        format!("~~~html\n{tag}\n~~~"),
        format!("> ```markdown\n> {tag}\n> ```"),
        format!("```html\n{tag}"),
        format!("例子 `{tag}`"),
        format!("<!-- {tag} -->"),
        r#"<agent-embed data-src="file:///a.html"></agent-embed>"#.into(),
    ] {
        assert_eq!(normalize_embeds(&source), source, "{source}");
    }
}

#[test]
fn visualize_directives_become_agent_embeds_in_lines_and_paragraphs() {
    use markdown::mdast::Node;
    use serde_json::json;

    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("窗口 # 布局.HTM");
    let url = url::Url::from_file_path(&path).unwrap();
    let payload = json!({"path": path, "mode": "wide"});
    let directive = format!("\u{e200}visualize\u{e202}{payload}\u{e201}");
    let title = "窗口 *布局* <b>示例</b> 与 `卡片`";
    let titled = json!({"path": path, "mode": "wide", "title": title});
    let titled_directive = format!("\u{e200}visualize\u{e202}{titled}\u{e201}");
    for (source, expected) in [
        (format!("{directive}\n"), None),
        (format!("前文{directive}后文"), None),
        (format!("前文{titled_directive}后文"), Some(title)),
    ] {
        let expanded = normalize_embeds(&source);
        assert!(!expanded.contains('\u{e200}'), "{expanded}");
        if source.starts_with("前文") {
            assert!(expanded.starts_with("前文") && expanded.ends_with("后文"));
        }
        let root = markdown::to_mdast(&expanded, &markdown::ParseOptions::gfm()).unwrap();
        let blocks: Vec<_> = root
            .children()
            .unwrap()
            .iter()
            .filter_map(|node| match node {
                Node::Code(block) => Some(block),
                _ => None,
            })
            .collect();
        let [block] = blocks.as_slice() else {
            panic!("{expanded}");
        };
        assert_eq!(block.lang.as_deref(), Some("agent-embed"));
        assert!(expanded[..block.position.as_ref().unwrap().end.offset].ends_with("~~~"));
        if let Some(title) = expected {
            let reference: super::EmbedReference = serde_json::from_str(&block.value).unwrap();
            assert_eq!(reference.src, url.as_str());
            assert_eq!(reference.title.as_deref(), Some(title));
        } else {
            assert_eq!(block.value, url.as_str());
        }
    }
}

#[test]
fn visualize_directives_leave_code_literals_and_invalid_payloads_untouched() {
    let wrap = |json: &str| format!("\u{e200}visualize\u{e202}{json}\u{e201}");
    let literal = wrap(r#"{"path":"/tmp/view.html","mode":"wide"}"#);
    for source in [
        format!("~~~html\n{literal}\n~~~"),
        format!("> ~~~markdown\n> {literal}\n> ~~~"),
        format!("结尾\n\n```markdown\n{literal}"),
        format!("例子 `{literal}`"),
        wrap(r#"{"path":"/tmp/view.html",}"#),
        wrap(r#"{"path":"/tmp/view.txt","mode":"wide"}"#),
        wrap(r#"{"path":"relative.html"}"#),
        wrap(r#"{"path":"https://example.test/view.html"}"#),
        wrap(r#"{"title":"缺少路径"}"#),
        wrap(r#"["/tmp/view.html","数组"]"#),
        wrap(r#"{"path":"/tmp/view.html"} extra"#),
        literal.trim_end_matches('\u{e201}').to_owned(),
    ] {
        assert_eq!(normalize_embeds(&source), source, "{source}");
    }
}

struct RichMarkdown {
    text: String,
    registry: &'static super::RichBlockRegistry,
}

impl Render for RichMarkdown {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl gpui_kit::IntoElement {
        use gpui_kit::Styled;

        div().w_full().text_size(px(14.)).child(
            TextView::markdown(
                "rich-markdown",
                super::normalize_embeds(&self.text).into_owned(),
            )
            .markdown_extensions(
                super::code_cards(self.registry, "rich-markdown".into(), None, |_| {})
                    .raw_html(false),
            ),
        )
    }
}

#[gpui_kit::test]
fn saved_visualize_directive_renders_a_card_and_copies_the_html_fragment(cx: &mut TestAppContext) {
    use crate::{
        state::ConsoleState,
        ui::{TetherWindow, View},
    };
    use gpui_kit::{
        base::test_support::snapshots, point, AppContext, Bounds, VisualTestContext, WindowBounds,
        WindowOptions,
    };
    use tether_core::{
        AccessMode, Session, SessionEvent, SessionEventKind, SessionOrigin, SessionStatus,
        SqliteStore, TetherRuntime, Workspace,
    };

    let directory = tempfile::tempdir().unwrap();
    let file = directory.path().join("交互组件.html");
    let html = "<section><h2>卡片测试</h2><button>更新</button></section>\n";
    fs::write(&file, html).unwrap();
    let payload = serde_json::json!({"path": file, "mode": "wide"});
    let store = SqliteStore::open_in_memory().unwrap();
    store
        .create_workspace(&Workspace {
            id: "work".into(),
            name: "工作区".into(),
            path: directory.path().into(),
            access_mode: AccessMode::ReadOnly,
            default_runner: None,
            group_id: None,
            sort_order: 0,
        })
        .unwrap();
    let session = Session {
        id: "embed-session".into(),
        title: "交互组件".into(),
        workspace_id: "work".into(),
        runner_id: "test-runner".into(),
        title_customized: false,
        has_bot_prompt: false,
        owner_plugin: None,
        origin: SessionOrigin::Local,
        status: SessionStatus::Completed,
        external_session_id: None,
        model: None,
        thinking_level: None,
        service_tier: None,
        permission_mode: None,
        unread: false,
        created_at_ms: 0,
        updated_at_ms: 0,
        last_attention_at_ms: None,
    };
    store.create_session(&session).unwrap();
    store.append_event(&SessionEvent {
        id: "embed-message".into(),
        session_id: session.id.clone(),
        request_id: None,
        timestamp_ms: 0,
        kind: SessionEventKind::AssistantDelta {
            text: format!("\u{e200}visualize\u{e202}{payload}\u{e201}\n\n```html\n<div>普通示例</div>\n```"),
        },
    }).unwrap();
    let runtime = Arc::new(TetherRuntime::new(store).unwrap());
    let opening = cx.update(|cx| {
        gpui_kit::init(cx);
        gpui_kit::open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                    point(px(0.), px(0.)),
                    size(px(960.), px(680.)),
                ))),
                ..Default::default()
            },
            cx,
            move |window, cx| {
                cx.new(|cx| {
                    let mut view = TetherWindow::loading(window, cx, View::Command, false);
                    view.state = ConsoleState::load(&runtime).unwrap();
                    view.runtime = Some(runtime);
                    view.draft(&session.id, window, cx);
                    view
                })
            },
        )
    });
    let (handle, _) = cx.foreground_executor().block_test(opening).unwrap();
    cx.run_until_parked();
    let mut visual = VisualTestContext::from_window(handle, cx);
    let draw = |visual: &mut VisualTestContext| {
        visual.update(|window, cx| window.draw(cx).clear(cx));
    };
    let click = |visual: &mut VisualTestContext, label| {
        let position = visual.update(|window, _| {
            snapshots(window)
                .into_iter()
                .filter(|element| element.visible() && element.label() == Some(label))
                .min_by_key(|element| element.bounds().top())
                .unwrap_or_else(|| panic!("找不到按钮 {label}"))
                .bounds()
                .center()
        });
        visual.simulate_click(position, Default::default());
    };
    draw(&mut visual);
    assert!(visual.debug_bounds("卡片测试").is_some());
    assert!(visual.debug_bounds("html").is_some());
    #[cfg(target_os = "macos")]
    assert_eq!(
        visual
            .debug_bounds("html-widget-preview")
            .unwrap()
            .size
            .height,
        px(280.)
    );
    click(&mut visual, "复制代码");
    assert_eq!(
        visual.read_from_clipboard().unwrap().text().as_deref(),
        Some(html)
    );
    click(&mut visual, "源码");
    draw(&mut visual);
    assert!(visual.debug_bounds("预览").is_some());
    assert!(visual.debug_bounds("code-text").is_some());
    assert!(visual.debug_bounds("html-widget-preview").is_none());
    click(&mut visual, "预览");
    draw(&mut visual);
    assert!(visual.debug_bounds("源码").is_some());
    assert!(visual.debug_bounds("预览").is_none());
}

#[gpui_kit::test]
fn mermaid_preview_scrolls_and_switches_to_copyable_source(cx: &mut TestAppContext) {
    use gpui_kit::{
        base::test_support::snapshots, point, ScrollDelta, ScrollEvent, VisualTestContext,
    };

    const FLOW: &str = include_str!("mermaid/fixtures/window-flowchart.mmd");
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(440.), px(510.)), |_, _| RichMarkdown {
        text: format!("```MeRmAiD\n{FLOW}```"),
        registry: super::RichBlockRegistry::default_registry(),
    });
    cx.run_until_parked();
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    let draw = |visual: &mut VisualTestContext| {
        visual.update(|window, cx| window.draw(cx).clear(cx));
    };
    let control = |visual: &mut VisualTestContext, label| {
        visual.update(|window, _| {
            snapshots(window)
                .into_iter()
                .find(|element| element.visible() && element.label() == Some(label))
                .unwrap_or_else(|| panic!("找不到按钮 {label}"))
                .bounds()
                .center()
        })
    };
    draw(&mut visual);
    assert!(visual.debug_bounds("Mermaid · 流程图").is_some());
    assert!(visual.debug_bounds("code-text").is_none());
    let canvas = visual.debug_bounds("diagram-canvas").unwrap();
    assert!(canvas.size.width > px(440.));
    assert!(canvas.left() >= px(0.));
    let scroll_at = point(px(220.), canvas.center().y);
    visual.simulate_event(ScrollEvent {
        position: scroll_at,
        delta: ScrollDelta::Pixels(point(px(-162.), px(0.))),
        ..Default::default()
    });
    draw(&mut visual);
    assert!(visual.debug_bounds("diagram-canvas").unwrap().origin.x < canvas.origin.x);

    let copy = control(&mut visual, "复制代码");
    visual.simulate_click(copy, Default::default());
    assert_eq!(
        visual.read_from_clipboard().unwrap().text().as_deref(),
        Some(FLOW.trim_end())
    );

    let source = control(&mut visual, "源码");
    visual.simulate_click(source, Default::default());
    draw(&mut visual);
    assert!(visual.debug_bounds("Mermaid · 流程图").is_some());
    assert!(visual.debug_bounds("diagram-canvas").is_none());
    assert!(visual.debug_bounds("code-text").is_some());
    let preview = control(&mut visual, "预览");
    visual.simulate_click(preview, Default::default());
    draw(&mut visual);
    assert!(visual.debug_bounds("diagram-canvas").is_some());
    assert!(visual.debug_bounds("code-text").is_none());

    let wide = cx.open_window(size(px(760.), px(510.)), |_, _| RichMarkdown {
        text: format!("```mermaid\n{FLOW}```"),
        registry: super::RichBlockRegistry::default_registry(),
    });
    let mut visual = VisualTestContext::from_window(wide.into(), cx);
    draw(&mut visual);
    let canvas = visual.debug_bounds("diagram-canvas").unwrap();
    assert!(canvas.size.width < px(760.));
    assert!((canvas.center().x - px(380.)).abs() <= px(1.));
}

#[gpui_kit::test]
fn registered_rich_blocks_keep_independent_state_and_fall_back_to_source(cx: &mut TestAppContext) {
    use std::sync::LazyLock;

    use gpui_kit::{App, InteractiveElement, IntoElement, VisualTestContext};

    use super::rich_block::{
        RichBlockInput, RichBlockRegistry, RichBlockRender, RichBlockRenderer,
    };

    struct Custom;

    impl RichBlockRenderer for Custom {
        fn matches(&self, language: &str) -> bool {
            language.eq_ignore_ascii_case("custom-demo")
        }

        fn render(
            &self,
            input: &RichBlockInput<'_>,
            _: &mut Window,
            _: &mut App,
        ) -> Option<RichBlockRender> {
            (input.code != "fallback").then(|| RichBlockRender {
                label: format!("测试预览 {}", input.code).into(),
                body: div()
                    .debug_selector(|| format!("内容 {}", input.code))
                    .child(input.code.to_owned())
                    .into_any_element(),
                extra_actions: vec![],
                source_override: None,
            })
        }
    }

    static REGISTRY: LazyLock<RichBlockRegistry> = LazyLock::new(|| {
        let mut registry = RichBlockRegistry::new();
        registry.register(Custom);
        registry
    });
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(420.), px(520.)), |_, _| RichMarkdown {
        text: [
            "> ```Custom-Demo\n> first\n> ```",
            "```custom-demo\nsecond\n```",
            "```custom-demo\nfallback\n```",
            "```custom-demo\nstreaming",
        ]
        .join("\n\n"),
        registry: &REGISTRY,
    });
    cx.run_until_parked();
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    let draw = |visual: &mut VisualTestContext| {
        visual.update(|window, cx| window.draw(cx).clear(cx));
    };
    draw(&mut visual);
    assert!(visual.debug_bounds("测试预览 first").is_some());
    assert!(visual.debug_bounds("测试预览 second").is_some());
    assert!(visual.debug_bounds("测试预览 fallback").is_none());
    assert!(visual.debug_bounds("测试预览 streaming").is_none());
    assert!(visual.debug_bounds("custom-demo").is_some());
    assert!(visual.debug_bounds("code-text").is_some());
    let source = visual.debug_bounds("源码").unwrap().center();
    visual.simulate_click(source, Default::default());
    draw(&mut visual);
    assert!(visual.debug_bounds("源码").is_some());
    assert!(visual.debug_bounds("预览").is_some());
    assert_ne!(
        visual.debug_bounds("内容 first").is_some(),
        visual.debug_bounds("内容 second").is_some(),
    );
}

#[gpui_kit::test]
fn code_block_isolates_scroll_and_bubbles_only_at_vertical_bounds(cx: &mut TestAppContext) {
    use super::{code_body, CodeScrollState, Palette};
    use gpui_kit::{
        base::v_flex, point, px, size, Context, InteractiveElement, IntoElement, Modifiers,
        ParentElement, Render, ScrollDelta, ScrollEvent, ScrollHandle, SharedString,
        StatefulInteractiveElement, Styled, TouchPhase, Window,
    };

    struct ScrollHarness {
        outer: ScrollHandle,
        state: CodeScrollState,
        code: SharedString,
    }
    impl Render for ScrollHarness {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let palette = Palette::current(cx);
            v_flex()
                .id("outer-scroll")
                .w(px(360.))
                .h(px(340.))
                .overflow_y_scroll()
                .track_scroll(&self.outer)
                .child(code_body("txt", &self.code, palette, &self.state, 42, cx))
                .child(div().h(px(600.)).flex_shrink_0())
        }
    }

    let long_line = "这是一段用于触发横向滚动的长文本_0123456789_ABCDEFGHIJKLMNOPQRSTUVWXYZ_abcdefghijklmnopqrstuvwxyz_".repeat(3);
    let code: SharedString = (1..=30)
        .map(|i| format!("{i:02}: {long_line}"))
        .collect::<Vec<_>>()
        .join("\n")
        .into();
    let outer = ScrollHandle::new();
    let state = CodeScrollState::default();
    let code_scroll = state.handle.clone();
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_reduce_motion(true);
    });
    let handle = cx.open_window(size(px(400.), px(380.)), |_, _| ScrollHarness {
        outer: outer.clone(),
        state,
        code,
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    let draw = |visual: &mut VisualTestContext| {
        visual.update(|window, cx| window.draw(cx).clear(cx));
    };
    draw(&mut visual);
    draw(&mut visual);
    let code_bounds = visual.debug_bounds("code-text").unwrap();
    let h_gutter = visual.debug_bounds("code-hscroll-gutter").unwrap();
    let v_gutter = visual.debug_bounds("code-vscroll-gutter").unwrap();
    // 滑条槽道必须严格位于文字可视区之外，且双轴槽道互不重叠。
    assert!(h_gutter.top() >= code_bounds.bottom());
    assert!(v_gutter.left() >= code_bounds.right());
    assert!(h_gutter.right() <= v_gutter.left());
    assert!(v_gutter.bottom() <= h_gutter.top());
    let center = code_bounds.center();
    let max_code = code_scroll.max_offset();
    assert!(max_code.x > px(0.));
    assert!(max_code.y > px(0.));
    assert!(outer.max_offset().y > px(0.));

    // 1. 纵向未到底前，只滚代码块，外层保持不动。
    visual.simulate_event(ScrollEvent {
        position: center,
        delta: ScrollDelta::Pixels(point(px(0.), px(-80.))),
        modifiers: Modifiers::default(),
        touch_phase: TouchPhase::Moved,
        source: Default::default(),
    });
    draw(&mut visual);
    assert!(code_scroll.offset().y < px(0.));
    assert_eq!(outer.offset().y, px(0.));

    // 2. 横向为主（带微小纵向分量，模拟触摸板斜滑），只横滚代码块，外层保持不动。
    let prev_y = code_scroll.offset().y;
    visual.simulate_event(ScrollEvent {
        position: center,
        delta: ScrollDelta::Pixels(point(px(-90.), px(-10.))),
        modifiers: Modifiers::default(),
        touch_phase: TouchPhase::Moved,
        source: Default::default(),
    });
    draw(&mut visual);
    assert!(code_scroll.offset().x < px(0.));
    assert_eq!(code_scroll.offset().y, prev_y);
    assert_eq!(outer.offset().y, px(0.));

    // 3. Shift + 滚轮横向滚动，不带跑外层。
    let prev_x = code_scroll.offset().x;
    visual.simulate_event(ScrollEvent {
        position: center,
        delta: ScrollDelta::Pixels(point(px(0.), px(-60.))),
        modifiers: Modifiers {
            shift: true,
            ..Modifiers::default()
        },
        touch_phase: TouchPhase::Moved,
        source: Default::default(),
    });
    draw(&mut visual);
    assert!(code_scroll.offset().x < prev_x);
    assert_eq!(outer.offset().y, px(0.));

    // 4. 横向到达右边界后继续横滑，仍严禁冒泡给外层纵向容器。
    code_scroll.set_offset(point(-max_code.x, prev_y));
    draw(&mut visual);
    visual.simulate_event(ScrollEvent {
        position: center,
        delta: ScrollDelta::Pixels(point(px(-80.), px(-8.))),
        modifiers: Modifiers::default(),
        touch_phase: TouchPhase::Moved,
        source: Default::default(),
    });
    draw(&mut visual);
    assert_eq!(outer.offset().y, px(0.));

    // 5. 纵向到达底部后继续向下滚，放行冒泡给外层。
    code_scroll.set_offset(point(px(0.), -max_code.y));
    draw(&mut visual);
    visual.simulate_event(ScrollEvent {
        position: center,
        delta: ScrollDelta::Pixels(point(px(0.), px(-60.))),
        modifiers: Modifiers::default(),
        touch_phase: TouchPhase::Moved,
        source: Default::default(),
    });
    draw(&mut visual);
    assert!(outer.offset().y < px(0.));

    // 6. 校验双轴滑块真实绘制位置严格落在各自槽道内，并验证纵槽道中心拖动生效。
    let outer_y_before = outer.offset().y;
    code_scroll.set_offset(point(px(0.), px(0.)));
    draw(&mut visual);
    let thumbs = visual.update(|window, cx| {
        use gpui_kit::component::ActiveTheme;
        window.draw(cx).clear(cx);
        let scale = window.scale_factor();
        let thumb = cx.theme().scrollbar_thumb;
        let hover = cx.theme().scrollbar_thumb_hover;
        window
            .painted_quads()
            .iter()
            .filter(|quad| quad.background == thumb.into() || quad.background == hover.into())
            .map(|quad| gpui_kit::Bounds {
                origin: point(
                    px(quad.bounds.origin.x.0 / scale),
                    px(quad.bounds.origin.y.0 / scale),
                ),
                size: size(
                    px(quad.bounds.size.width.0 / scale),
                    px(quad.bounds.size.height.0 / scale),
                ),
            })
            .collect::<Vec<_>>()
    });
    let h_thumb = thumbs
        .iter()
        .find(|b| b.size.width > b.size.height)
        .expect("应绘制横向滑块");
    let v_thumb = thumbs
        .iter()
        .find(|b| b.size.height > b.size.width)
        .expect("应绘制纵向滑块");
    let code_bounds = visual.debug_bounds("code-text").unwrap();
    let h_gutter = visual.debug_bounds("code-hscroll-gutter").unwrap();
    let v_gutter = visual.debug_bounds("code-vscroll-gutter").unwrap();
    assert!(h_thumb.top() >= code_bounds.bottom());
    assert!(h_thumb.right() <= v_gutter.left());
    assert!(v_thumb.left() >= code_bounds.right());
    assert!(v_thumb.bottom() <= h_gutter.top());
    // 拖动纵槽道中心向下，code_scroll.offset().y 应变负且外层不变。
    let v_start = point(v_gutter.center().x, v_thumb.center().y);
    let v_end = point(v_gutter.center().x, v_thumb.center().y + px(80.));
    visual.simulate_event(gpui_kit::MouseDownEvent {
        button: gpui_kit::MouseButton::Left,
        position: v_start,
        modifiers: Modifiers::default(),
        click_count: 1,
        first_mouse: false,
    });
    visual.simulate_event(gpui_kit::MouseMoveEvent {
        position: v_end,
        pressed_button: Some(gpui_kit::MouseButton::Left),
        modifiers: Modifiers::default(),
    });
    visual.simulate_event(gpui_kit::MouseUpEvent {
        button: gpui_kit::MouseButton::Left,
        position: v_end,
        modifiers: Modifiers::default(),
        click_count: 1,
    });
    draw(&mut visual);
    assert!(code_scroll.offset().y < px(0.));
    assert_eq!(outer.offset().y, outer_y_before);
}

#[gpui_kit::test]
fn code_block_shows_horizontal_scrollbar_only_when_overflowing_and_supports_drag(
    cx: &mut TestAppContext,
) {
    use super::{code_body, CodeScrollState, Palette};
    use gpui_kit::{
        component::ActiveTheme, point, px, size, Context, IntoElement, Modifiers, MouseButton,
        MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Render, SharedString, Styled,
        Window,
    };

    struct BarHarness {
        code: SharedString,
        state: CodeScrollState,
        key: u64,
    }
    impl Render for BarHarness {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let palette = Palette::current(cx);
            div()
                .w(px(320.))
                .child(code_body("txt", &self.code, palette, &self.state, self.key, cx))
        }
    }

    let thumb_quads = |visual: &mut VisualTestContext| {
        visual.update(|window, cx| {
            window.draw(cx).clear(cx);
            let scale = window.scale_factor();
            let thumb = cx.theme().scrollbar_thumb;
            let hover = cx.theme().scrollbar_thumb_hover;
            window
                .painted_quads()
                .iter()
                .filter(|quad| quad.background == thumb.into() || quad.background == hover.into())
                .map(|quad| gpui_kit::Bounds {
                    origin: point(
                        px(quad.bounds.origin.x.0 / scale),
                        px(quad.bounds.origin.y.0 / scale),
                    ),
                    size: size(
                        px(quad.bounds.size.width.0 / scale),
                        px(quad.bounds.size.height.0 / scale),
                    ),
                })
                .collect::<Vec<_>>()
        })
    };

    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_reduce_motion(true);
    });

    // 短代码块不应出现横向滚动条或额外槽道。
    let short_handle = cx.open_window(size(px(360.), px(200.)), |_, _| BarHarness {
        code: "short line".into(),
        state: CodeScrollState::default(),
        key: 1,
    });
    let mut short_visual = VisualTestContext::from_window(short_handle.into(), cx);
    assert!(thumb_quads(&mut short_visual).is_empty());
    assert!(short_visual.debug_bounds("code-hscroll-gutter").is_none());
    assert!(short_visual.debug_bounds("code-vscroll-gutter").is_none());

    // 超宽代码块应显示底部横向滚动条（滑块严格位于文字区下方槽道内），且拖动槽道可向右滚动。
    let wide_state = CodeScrollState::default();
    let wide_scroll = wide_state.handle.clone();
    let wide_handle = cx.open_window(size(px(360.), px(200.)), |_, _| BarHarness {
        code: "0123456789_ABCDEFGHIJKLMNOPQRSTUVWXYZ_abcdefghijklmnopqrstuvwxyz_0123456789_END_"
            .repeat(3)
            .into(),
        state: wide_state,
        key: 2,
    });
    let mut wide_visual = VisualTestContext::from_window(wide_handle.into(), cx);
    wide_visual.update(|window, cx| window.draw(cx).clear(cx));
    let thumbs = thumb_quads(&mut wide_visual);
    assert!(!thumbs.is_empty());
    let code_bounds = wide_visual.debug_bounds("code-text").unwrap();
    let h_gutter = wide_visual.debug_bounds("code-hscroll-gutter").unwrap();
    assert!(h_gutter.top() >= code_bounds.bottom());
    let thumb = thumbs[0];
    assert!(thumb.size.width > thumb.size.height);
    // 真实绘制出的滑块也必须严格落在独立横槽道内，不得叠回 code-text。
    assert!(thumb.top() >= code_bounds.bottom());
    assert!(thumb.top() >= h_gutter.top());
    assert!(thumb.bottom() <= h_gutter.bottom());

    // 点击 code-text 底部文字区不会误触发横向滑条拖动。
    let text_bottom = point(h_gutter.left() + px(24.), code_bounds.bottom() - px(4.));
    wide_visual.simulate_event(MouseDownEvent {
        button: MouseButton::Left,
        position: text_bottom,
        modifiers: Modifiers::default(),
        click_count: 1,
        first_mouse: false,
    });
    wide_visual.simulate_event(MouseMoveEvent {
        position: point(text_bottom.x + px(80.), text_bottom.y),
        pressed_button: Some(MouseButton::Left),
        modifiers: Modifiers::default(),
    });
    wide_visual.simulate_event(MouseUpEvent {
        button: MouseButton::Left,
        position: point(text_bottom.x + px(80.), text_bottom.y),
        modifiers: Modifiers::default(),
        click_count: 1,
    });
    wide_visual.update(|window, cx| window.draw(cx).clear(cx));
    assert_eq!(wide_scroll.offset().x, px(0.));

    // 按住横槽道中心（严格位于 code-text 下方）向右拖动，offset.x 应正常变负。
    let start = point(thumb.center().x, h_gutter.center().y);
    let end = point(start.x + px(80.), h_gutter.center().y);
    wide_visual.simulate_event(MouseDownEvent {
        button: MouseButton::Left,
        position: start,
        modifiers: Modifiers::default(),
        click_count: 1,
        first_mouse: false,
    });
    wide_visual.simulate_event(MouseMoveEvent {
        position: end,
        pressed_button: Some(MouseButton::Left),
        modifiers: Modifiers::default(),
    });
    wide_visual.simulate_event(MouseUpEvent {
        button: MouseButton::Left,
        position: end,
        modifiers: Modifiers::default(),
        click_count: 1,
    });
    wide_visual.update(|window, cx| window.draw(cx).clear(cx));
    assert!(wide_scroll.offset().x < px(0.));
}

#[gpui_kit::test]
fn code_block_overflow_gutter_converges_without_oscillation_at_critical_width(
    cx: &mut TestAppContext,
) {
    use super::{code_body, CodeScrollState, Palette};
    use gpui_kit::{
        component::scroll::Scrollbar, px, size, Context, IntoElement, ParentElement, Pixels,
        Render, SharedString, Styled, Window,
    };

    struct ResizeHarness {
        width: Pixels,
        code: SharedString,
        state: CodeScrollState,
    }
    impl Render for ResizeHarness {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let palette = Palette::current(cx);
            div()
                .w(self.width)
                .child(code_body("txt", &self.code, palette, &self.state, 99, cx))
        }
    }

    let track = Scrollbar::width();
    let code: SharedString = (1..=30)
        .map(|i| format!("{i:02}: 0123456789_ABCDEFGHIJ_0123456789"))
        .collect::<Vec<_>>()
        .join("\n")
        .into();
    let state = CodeScrollState::default();
    let scroll_handle = state.handle.clone();
    let overflow = state.overflow.clone();
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_reduce_motion(true);
    });
    let handle = cx.open_window(size(px(800.), px(420.)), |_, _| ResizeHarness {
        width: px(200.),
        code,
        state,
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    let draw = |visual: &mut VisualTestContext| {
        visual.update(|window, cx| window.draw(cx).clear(cx));
    };
    draw(&mut visual);
    draw(&mut visual);
    assert!(scroll_handle.max_offset().x > px(0.));
    let content_w = scroll_handle.bounds().size.width + scroll_handle.max_offset().x;
    // 在临界宽度（content_w 附近及 content_w + track 附近）反复测试，最多 2 帧必须稳定无震荡。
    for delta in [-10., -1., 0., 1., 6., 12., 14., 24.] {
        let width = content_w + px(delta);
        handle
            .update(&mut visual, |view, _, cx| {
                view.width = width;
                cx.notify();
            })
            .unwrap();
        draw(&mut visual);
        draw(&mut visual);
        let settled = overflow.get();
        assert!(settled.vertical);
        let expect_h = content_w > (width - track) + px(0.5);
        assert_eq!(settled.horizontal, expect_h, "width={width:?}, content_w={content_w:?}");
        // 再连续重绘 3 帧确认状态绝不翻转震荡。
        for _ in 0..3 {
            draw(&mut visual);
            assert_eq!(overflow.get(), settled);
        }
    }
}
