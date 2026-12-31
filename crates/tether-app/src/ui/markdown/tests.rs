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

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

fn adler32(bytes: &[u8]) -> u32 {
    let mut a = 1u32;
    let mut b = 0u32;
    for &byte in bytes {
        a = (a + u32::from(byte)) % 65521;
        b = (b + a) % 65521;
    }
    (b << 16) | a
}

fn push_png_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let mut check = Vec::with_capacity(4 + data.len());
    check.extend_from_slice(kind);
    check.extend_from_slice(data);
    out.extend_from_slice(&crc32(&check).to_be_bytes());
}

fn make_png(width: u32, height: u32, rgba: [u8; 4]) -> Vec<u8> {
    let row_len = 1 + width as usize * 4;
    let mut row = Vec::with_capacity(row_len);
    row.push(0); // filter: None
    for _ in 0..width {
        row.extend_from_slice(&rgba);
    }
    let mut raw = Vec::with_capacity(row_len * height as usize);
    for _ in 0..height {
        raw.extend_from_slice(&row);
    }
    let mut zlib = Vec::with_capacity(raw.len() + 64);
    zlib.extend_from_slice(&[0x78, 0x01]);
    let mut chunks = raw.chunks(65535).peekable();
    while let Some(chunk) = chunks.next() {
        let is_last = chunks.peek().is_none();
        zlib.push(u8::from(is_last));
        let len = chunk.len() as u16;
        zlib.extend_from_slice(&len.to_le_bytes());
        zlib.extend_from_slice(&(!len).to_le_bytes());
        zlib.extend_from_slice(chunk);
    }
    zlib.extend_from_slice(&adler32(&raw).to_be_bytes());

    let mut png = Vec::new();
    png.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]); // 8-bit RGBA
    push_png_chunk(&mut png, b"IHDR", &ihdr);
    push_png_chunk(&mut png, b"IDAT", &zlib);
    push_png_chunk(&mut png, b"IEND", &[]);
    png
}

fn wait_for_images(visual: &mut VisualTestContext, cx: &mut TestAppContext) {
    cx.run_until_parked();
    visual.update(|window, cx| {
        begin_frame(window);
        window.draw(cx).clear(cx);
    });
    cx.run_until_parked();
    visual.update(|window, cx| {
        begin_frame(window);
        window.draw(cx).clear(cx);
    });
}

struct ImageMarkdownSample {
    view: Entity<super::TetherWindow>,
    source: String,
    workspace: Option<std::path::PathBuf>,
    width: gpui_kit::Pixels,
}

impl Render for ImageMarkdownSample {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl gpui_kit::IntoElement {
        use gpui_kit::Styled;

        let content = self.view.update(cx, |_, cx| {
            super::TetherWindow::markdown(
                "image-sample",
                &self.source,
                self.workspace.as_deref(),
                &super::FileSource::Focus,
                cx,
            )
        });
        div().w(self.width).child(content)
    }
}

#[test]
fn data_image_urls_decode_variants_and_reuse_cached_arc() {
    use gpui_kit::{ImageFormat, SharedUri};

    let png_bytes = make_png(2, 2, [0x20, 0x80, 0xff, 0xff]);
    let png_b64 = {
        use base64::Engine as _;
        base64::engine::general_purpose::STANDARD.encode(&png_bytes)
    };
    let png_url = format!("data:image/png;base64,{png_b64}");
    let jpg_url = "data:image/jpg;base64,/9j/4A==";
    let charset_png_url = format!("data:image/png;charset=utf-8;base64,{png_b64}");
    let svg_url = "data:image/svg+xml,%3Csvg%20xmlns%3D%22http%3A%2F%2Fwww.w3.org%2F2000%2Fsvg%22%3E%3C%2Fsvg%3E";
    let svg_charset_url = "data:image/svg+xml;charset=utf-8,%3Csvg%3E%3C%2Fsvg%3E";

    let decoded_png = super::decode_data_image_url(&png_url).unwrap();
    assert_eq!(decoded_png.format(), ImageFormat::Png);
    assert_eq!(decoded_png.bytes(), png_bytes.as_slice());

    let decoded_jpg = super::decode_data_image_url(jpg_url).unwrap();
    assert_eq!(decoded_jpg.format(), ImageFormat::Jpeg);
    assert_eq!(decoded_jpg.bytes(), b"\xff\xd8\xff\xe0");

    let decoded_charset_png = super::decode_data_image_url(&charset_png_url).unwrap();
    assert_eq!(decoded_charset_png.format(), ImageFormat::Png);
    assert_eq!(decoded_charset_png.bytes(), png_bytes.as_slice());

    let decoded_svg = super::decode_data_image_url(svg_url).unwrap();
    assert_eq!(decoded_svg.format(), ImageFormat::Svg);
    assert_eq!(
        decoded_svg.bytes(),
        br#"<svg xmlns="http://www.w3.org/2000/svg"></svg>"#
    );

    let decoded_svg_charset = super::decode_data_image_url(svg_charset_url).unwrap();
    assert_eq!(decoded_svg_charset.format(), ImageFormat::Svg);
    assert_eq!(decoded_svg_charset.bytes(), b"<svg></svg>");

    for invalid in [
        "data:text/plain;base64,aGVsbG8=",
        "data:image/png;base64,not*base64",
        "data:image/png",
        "data:image/png;base64,",
        "data:image/svg+xml,",
        "https://example.com/a.png",
    ] {
        assert!(super::decode_data_image_url(invalid).is_none(), "{invalid}");
    }

    let uri = SharedUri::from(png_url);
    let first = super::cached_data_image(&uri).unwrap();
    let second = super::cached_data_image(&uri).unwrap();
    assert!(Arc::ptr_eq(&first, &second));

    let bad_uri = SharedUri::from("data:image/png;base64,***");
    assert!(super::cached_data_image(&bad_uri).is_none());
    assert!(super::cached_data_image(&bad_uri).is_none());
}

#[test]
fn local_image_path_resolution_handles_all_supported_and_rejected_forms() {
    use gpui_kit::{ImageSource, SharedUri};

    let temp = tempfile::tempdir().unwrap();
    let workspace = temp.path().join("ws");
    let home = temp.path().join("home");
    let abs_dir = temp.path().join("中文 目录");
    fs::create_dir_all(&workspace).unwrap();
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&abs_dir).unwrap();

    let spaced = abs_dir.join("角色 行走.png");
    let literal_special = abs_dir.join("图 100%?#.png");
    let literal_percent = abs_dir.join("100%.png");
    let file_url = url::Url::from_file_path(&spaced).unwrap();

    // 常见路径直接返回 Direct（无 UI 线程 fs I/O）。
    assert_eq!(
        super::resolve_local_image_path_with_home(spaced.to_str().unwrap(), None, Some(&home)),
        Some(super::LocalImagePath::Direct(spaced.clone()))
    );
    assert_eq!(
        super::resolve_local_image_path_with_home(
            literal_percent.to_str().unwrap(),
            None,
            Some(&home)
        ),
        Some(super::LocalImagePath::Direct(literal_percent.clone()))
    );
    // 含 %20 / ? / # 的路径生成字面与 URL 解码候选，由后台探针选择。
    assert_eq!(
        super::resolve_local_image_path_with_home(
            literal_special.to_str().unwrap(),
            None,
            Some(&home)
        ),
        Some(super::LocalImagePath::Candidates(vec![
            literal_special.clone(),
            abs_dir.join("图 100%"),
        ]))
    );
    let encoded_spaced = format!(
        "{}/%E8%A7%92%E8%89%B2%20%E8%A1%8C%E8%B5%B0.png",
        abs_dir.to_str().unwrap()
    );
    assert_eq!(
        super::resolve_local_image_path_with_home(&encoded_spaced, None, Some(&home)),
        Some(super::LocalImagePath::Candidates(vec![
            std::path::PathBuf::from(&encoded_spaced),
            spaced.clone(),
        ]))
    );
    // file:// URL（含 file:///、file://localhost、%20、中文、?query 和 #fragment）。
    assert_eq!(
        super::resolve_local_image_path_with_home(
            &format!("{file_url}?v=1#top"),
            None,
            Some(&home)
        ),
        Some(super::LocalImagePath::Direct(spaced.clone()))
    );
    let localhost_url = format!(
        "file://localhost{}",
        file_url.as_str().strip_prefix("file://").unwrap()
    );
    assert_eq!(
        super::resolve_local_image_path_with_home(&localhost_url, None, Some(&home)),
        Some(super::LocalImagePath::Direct(spaced.clone()))
    );
    // 工作区相对路径：./、../、dir/a.png。
    assert_eq!(
        super::resolve_local_image_path_with_home("./dir/a.png", Some(&workspace), Some(&home)),
        Some(super::LocalImagePath::Direct(workspace.join("./dir/a.png")))
    );
    assert_eq!(
        super::resolve_local_image_path_with_home("../out.png", Some(&workspace), Some(&home)),
        Some(super::LocalImagePath::Direct(workspace.join("../out.png")))
    );
    assert_eq!(
        super::resolve_local_image_path_with_home("dir/a.png", Some(&workspace), Some(&home)),
        Some(super::LocalImagePath::Direct(workspace.join("dir/a.png")))
    );
    // 无 workspace 时禁止回退到进程当前目录。
    assert_eq!(
        super::resolve_local_image_path_with_home("./dir/a.png", None, Some(&home)),
        None
    );
    assert_eq!(
        super::resolve_local_image_path_with_home("dir/a.png", None, Some(&home)),
        None
    );
    // ~/ 家目录路径。
    assert_eq!(
        super::resolve_local_image_path_with_home("~/目录/图 1.png", None, Some(&home)),
        Some(super::LocalImagePath::Direct(home.join("目录/图 1.png")))
    );
    assert_eq!(
        super::resolve_local_image_path_with_home("~/a.png", None, None),
        None
    );
    assert_eq!(
        super::resolve_local_image_path_with_home("~//etc/passwd", None, Some(&home)),
        None
    );
    // 远程协议、协议相对、空串与远端 file:// 一律拒绝。
    for rejected in [
        "",
        "   ",
        "#anchor",
        "?query=1",
        "http://example.com/a.png",
        "https://example.com/a.png",
        "//example.com/a.png",
        "ftp://example.com/a.png",
        "javascript:alert(1)",
        "file://remote/example.png",
    ] {
        assert_eq!(
            super::resolve_local_image_path_with_home(rejected, Some(&workspace), Some(&home)),
            None,
            "{rejected}"
        );
    }

    assert!(matches!(
        super::markdown_image_source(
            &SharedUri::from(spaced.to_string_lossy().into_owned()),
            None
        ),
        ImageSource::Custom(_)
    ));
    assert!(matches!(
        super::markdown_image_source(&SharedUri::from("https://example.com/a.png"), None),
        ImageSource::Custom(_)
    ));
}

#[gpui_kit::test]
fn markdown_standalone_images_preserve_sprite_size_and_scale_wide_and_tall_images(
    cx: &mut TestAppContext,
) {
    let temp = tempfile::tempdir().unwrap();
    let sprite = temp.path().join("sprite.png");
    let wide = temp.path().join("wide.png");
    let tall = temp.path().join("tall.png");
    fs::write(&sprite, make_png(64, 64, [0x10, 0x90, 0x40, 0xff])).unwrap();
    fs::write(&wide, make_png(1200, 600, [0x20, 0x60, 0xe0, 0xff])).unwrap();
    fs::write(&tall, make_png(400, 2000, [0xd0, 0x40, 0x40, 0xff])).unwrap();

    cx.update(gpui_kit::init);
    let container_width = px(400.);

    // 1. 小图 64x64 在 400px 容器内保持原始清晰尺寸，不被拉伸。
    let handle = cx.open_window(size(px(500.), px(600.)), |window, cx| ImageMarkdownSample {
        view: cx
            .new(|cx| super::TetherWindow::loading(window, cx, super::super::View::Command, false)),
        source: format!("![小图]({})", sprite.display()),
        workspace: Some(temp.path().to_path_buf()),
        width: container_width,
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    visual.update(|window, _| window.activate_window());
    wait_for_images(&mut visual, cx);
    let sprite_bounds = visual.debug_bounds("markdown-image").expect("应渲染小图");
    assert_eq!(sprite_bounds.size.width, px(64.));
    assert_eq!(sprite_bounds.size.height, px(64.));

    // 2. 宽图 1200x600 在 400px 容器内等比压缩为 400x200，无上下大片留白。
    handle
        .update(&mut visual, |sample, _, cx| {
            sample.source = format!("![宽图]({})\n\n下方文字", wide.display());
            cx.notify();
        })
        .unwrap();
    wait_for_images(&mut visual, cx);
    let wide_bounds = visual.debug_bounds("markdown-image").expect("应渲染宽图");
    assert_eq!(wide_bounds.size.width, px(400.));
    assert_eq!(wide_bounds.size.height, px(200.));
    let drawn = visual.update(|window, _| texts(window));
    let below = drawn
        .iter()
        .find(|text| text.text() == "下方文字")
        .expect("应绘制宽图下方文字");
    assert!(
        below.bounds().top() >= wide_bounds.bottom()
            && below.bounds().top() < wide_bounds.bottom() + px(24.),
        "下方文字应紧跟 200px 高宽图，避免原图 600px 高度留白: image={wide_bounds:?}, below={:?}",
        below.bounds()
    );

    // 3. 超长图 400x2000 在 400px 容器内受最大高度约束并等比缩放为 96x480。
    handle
        .update(&mut visual, |sample, _, cx| {
            sample.source = format!("![长图]({})", tall.display());
            cx.notify();
        })
        .unwrap();
    wait_for_images(&mut visual, cx);
    let tall_bounds = visual.debug_bounds("markdown-image").expect("应渲染长图");
    assert_eq!(tall_bounds.size.height, super::MARKDOWN_IMAGE_MAX_HEIGHT);
    assert_eq!(tall_bounds.size.width, px(96.));

    // 4. 对比 gpui-base 默认 TextView::markdown 渲染 1200x600 宽图（无 standalone-image 扩展）的实测高度。
    // gpui-base 0.13.0 + gpui-pre 0.3.16 已通过 aspect_ratio 等比缩放到 400x200，无 600px 留白。
    struct RawImageSample {
        source: String,
        path: std::path::PathBuf,
    }
    impl Render for RawImageSample {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl gpui_kit::IntoElement {
            use gpui_kit::Styled;
            let path = self.path.clone();
            div().w(px(400.)).child(
                TextView::markdown("raw-wide", self.source.clone()).image_source(move |_| {
                    gpui_kit::ImageSource::Resource(gpui_kit::Resource::Path(
                        std::sync::Arc::from(path.clone()),
                    ))
                }),
            )
        }
    }
    let raw_handle = cx.open_window(size(px(500.), px(900.)), |_, _| RawImageSample {
        source: format!("![宽图]({})\n\n下方文字", wide.display()),
        path: wide.clone(),
    });
    let mut raw_visual = VisualTestContext::from_window(raw_handle.into(), cx);
    wait_for_images(&mut raw_visual, cx);
    let raw_texts = raw_visual.update(|window, _| texts(window));
    let raw_below = raw_texts
        .iter()
        .find(|text| text.text() == "下方文字")
        .expect("默认渲染应绘制下方文字");
    assert!(
        raw_below.bounds().top() >= px(200.) && raw_below.bounds().top() < px(240.),
        "gpui-base 0.13.0 默认渲染 1200x600 宽图实测下方文字 top={:?}",
        raw_below.bounds().top()
    );
}

#[gpui_kit::test]
fn markdown_renders_local_data_ref_and_table_images_and_opens_on_click(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let workspace = temp.path().join("工作区");
    let sub = workspace.join("sub");
    fs::create_dir_all(&sub).unwrap();
    let spaced = sub.join("人物 走路.png");
    let special = sub.join("特殊%?#.png");
    let dir_path = sub.join("folder");
    fs::create_dir(&dir_path).unwrap();
    let png = make_png(48, 32, [0x33, 0xaa, 0xee, 0xff]);
    fs::write(&spaced, &png).unwrap();
    fs::write(&special, &png).unwrap();
    let file_url = url::Url::from_file_path(&spaced).unwrap();
    let encoded_spaced = spaced
        .to_string_lossy()
        .replace(' ', "%20");
    let data_url = {
        use base64::Engine as _;
        format!(
            "data:image/png;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(&png)
        )
    };
    let wide_headers = ["图1", "图2", "图3", "图4", "图5"].join(" | ");
    let wide_delim = ["---"; 5].join(" | ");
    let wide_row = format!(
        "![w1](<{}>) | ![w2][refimg] | c3 | c4 | c5",
        spaced.display()
    );

    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(640.), px(900.)), |window, cx| ImageMarkdownSample {
        view: cx
            .new(|cx| super::TetherWindow::loading(window, cx, super::super::View::Command, false)),
        source: format!(
            "![绝对](<{}>)\n\n\
             ![编码]({encoded_spaced})\n\n\
             ![特殊](<{}>)\n\n\
             ![文件URL]({file_url}?v=1#top)\n\n\
             ![相对](<./sub/人物 走路.png>)\n\n\
             ![内嵌]({data_url})\n\n\
             ![引用][refimg]\n\n\
             前文 ![混排](<{}>) 后文\n\n\
             | 项 | 图 |\n| --- | --- |\n| 普通表 | ![t1][refimg] |\n\n\
             | {wide_headers} |\n| {wide_delim} |\n| {wide_row} |\n\n\
             [refimg]: <{}>",
            spaced.display(),
            special.display(),
            spaced.display(),
            spaced.display(),
        ),
        workspace: Some(workspace.clone()),
        width: px(560.),
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    visual.update(|window, _| window.activate_window());
    wait_for_images(&mut visual, cx);
    assert!(
        visual.debug_bounds("markdown-broken-image").is_none(),
        "有效本地/data/引用图片不应降级为 BrokenImage"
    );
    let drawn = visual.update(|window, _| texts(window));
    for alt in ["混排", "t1", "w1", "w2"] {
        assert!(
            !drawn.iter().any(|text| text.text() == alt),
            "内联/表格图片不应退化为 BrokenImage alt 文本: {alt}"
        );
    }
    let first_image = visual.debug_bounds("markdown-image").expect("应渲染独立图片");
    visual.simulate_click(first_image.center(), Default::default());
    cx.run_until_parked();
    assert_eq!(cx.opened_path().as_deref(), Some(spaced.as_path()));

    // 无 workspace 时相对路径、缺失文件、目录与远程 https URL 均安全降级为 BrokenImage。
    handle
        .update(&mut visual, |sample, _, cx| {
            sample.workspace = None;
            sample.source = format!(
                "![相对无工作区](<./sub/人物 走路.png>)\n\n\
                 ![缺失](<{}>)\n\n\
                 ![目录](<{}>)\n\n\
                 ![远程](https://example.com/blocked.png)",
                workspace.join("missing.png").display(),
                dir_path.display(),
            );
            cx.notify();
        })
        .unwrap();
    wait_for_images(&mut visual, cx);
    assert!(visual.debug_bounds("markdown-image").is_none());
    assert!(visual.debug_bounds("markdown-broken-image").is_some());

    // 带链接的独立图片点击走 link_open，不走本地预览。
    handle
        .update(&mut visual, |sample, _, cx| {
            sample.workspace = Some(workspace.clone());
            sample.source = format!("[![外链图片](<{}>)](https://example.com/target)", spaced.display());
            cx.notify();
        })
        .unwrap();
    wait_for_images(&mut visual, cx);
    let linked = visual.debug_bounds("markdown-image").expect("应渲染带链接图片");
    visual.simulate_click(linked.center(), Default::default());
    assert_eq!(
        cx.opened_url().as_deref(),
        Some("https://example.com/target")
    );
}

#[gpui_kit::test]
fn markdown_wide_table_and_normal_table_render_images_without_broken_fallback(
    cx: &mut TestAppContext,
) {
    let temp = tempfile::tempdir().unwrap();
    // 加强断言：表格真实渲染 64x56 图片，行高至少容纳图片高度（而非 ~20px 单行 BrokenImage）。
    let img_path = temp.path().join("cell.png");
    fs::write(&img_path, make_png(64, 56, [0xff, 0x80, 0x20, 0xff])).unwrap();
    let source = format!(
        "| 列A | 图 |\n| --- | --- |\n| 普通 | ![normal-cell-alt]({0}) |\n\n\
         普通表下方\n\n\
         | C1 | C2 | C3 | C4 | C5 |\n| --- | --- | --- | --- | --- |\n| ![wide-cell-alt]({0}) | ![ref-cell-alt][cell] | v3 | v4 | v5 |\n\n\
         宽表下方\n\n\
         [cell]: <{0}>",
        img_path.display()
    );
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(720.), px(520.)), |window, cx| ImageMarkdownSample {
        view: cx
            .new(|cx| super::TetherWindow::loading(window, cx, super::super::View::Command, false)),
        source,
        workspace: Some(temp.path().to_path_buf()),
        width: px(640.),
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    visual.update(|window, _| window.activate_window());
    wait_for_images(&mut visual, cx);
    assert!(visual.debug_bounds("markdown-broken-image").is_none());
    let drawn = visual.update(|window, _| texts(window));
    let normal_header = drawn
        .iter()
        .find(|text| text.text() == "列A" && text.visible())
        .expect("应绘制普通表表头");
    let after_normal = drawn
        .iter()
        .find(|text| text.text() == "普通表下方" && text.visible())
        .expect("应绘制普通表下方锚点");
    let normal_height = after_normal.bounds().top() - normal_header.bounds().bottom();
    assert!(
        normal_height >= px(56.),
        "普通表应按真实 56px 图片高度展开（而非单行 BrokenImage），实测={normal_height:?}"
    );
    let wide_header = drawn
        .iter()
        .find(|text| text.text() == "C1" && text.visible())
        .expect("应绘制宽表表头");
    let after_wide = drawn
        .iter()
        .find(|text| text.text() == "宽表下方" && text.visible())
        .expect("应绘制宽表下方锚点");
    let wide_height = after_wide.bounds().top() - wide_header.bounds().bottom();
    assert!(
        wide_height >= px(56.),
        "宽表应按真实 56px 图片高度展开（而非单行 BrokenImage），实测={wide_height:?}"
    );
    assert!(drawn.iter().any(|text| text.text() == "普通" && text.visible()));
    assert!(drawn.iter().any(|text| text.text() == "v3" && text.visible()));
    for alt in ["normal-cell-alt", "wide-cell-alt", "ref-cell-alt"] {
        assert!(
            !drawn.iter().any(|text| text.text() == alt),
            "表格图片不应退化为 BrokenImage alt 文本: {alt}"
        );
    }
}

fn push_lzw_solid_codes(color: u8, pixel_count: usize) -> Vec<u8> {
    let mut codes = Vec::with_capacity(pixel_count * 2 + 4);
    let mut emitted = 0;
    while emitted < pixel_count {
        codes.push(4); // Clear code (min_code_size = 2)
        let batch = (pixel_count - emitted).min(2);
        for _ in 0..batch {
            codes.push(color);
        }
        emitted += batch;
    }
    codes.push(5); // EOI code

    let mut bytes = Vec::new();
    let mut acc = 0u32;
    let mut bits = 0u32;
    for code in codes {
        acc |= u32::from(code) << bits;
        bits += 3;
        while bits >= 8 {
            bytes.push((acc & 0xff) as u8);
            acc >>= 8;
            bits -= 8;
        }
    }
    if bits > 0 {
        bytes.push((acc & 0xff) as u8);
    }
    bytes
}

fn make_two_frame_gif(width: u16, height: u16, delay_cs: u16) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"GIF89a");
    out.extend_from_slice(&width.to_le_bytes());
    out.extend_from_slice(&height.to_le_bytes());
    out.push(0x90); // Global color table flag + 2 colors (size = 2^(0+1))
    out.push(0); // bg color index
    out.push(0); // pixel aspect ratio
    // Global color table: 0 = teal, 1 = orange
    out.extend_from_slice(&[0x10, 0x99, 0x88, 0xf2, 0x70, 0x43]);
    // Netscape 2.0 application extension (loop forever)
    out.extend_from_slice(&[0x21, 0xff, 0x0b]);
    out.extend_from_slice(b"NETSCAPE2.0");
    out.extend_from_slice(&[0x03, 0x01, 0x00, 0x00, 0x00]);

    let pixels = width as usize * height as usize;
    for color in [0u8, 1u8] {
        // Graphic Control Extension
        out.extend_from_slice(&[0x21, 0xf9, 0x04, 0x00]);
        out.extend_from_slice(&delay_cs.to_le_bytes());
        out.extend_from_slice(&[0x00, 0x00]);
        // Image Descriptor
        out.push(0x2c);
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&width.to_le_bytes());
        out.extend_from_slice(&height.to_le_bytes());
        out.push(0x00);
        // LZW data
        out.push(2); // min code size
        let lzw = push_lzw_solid_codes(color, pixels);
        for chunk in lzw.chunks(255) {
            out.push(chunk.len() as u8);
            out.extend_from_slice(chunk);
        }
        out.push(0x00);
    }
    out.push(0x3b); // Trailer
    out
}

#[gpui_kit::test]
fn markdown_standalone_svg_and_png_use_logical_size(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let svg_path = temp.path().join("badge.svg");
    let png_path = temp.path().join("sprite.png");
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="64" height="64" viewBox="0 0 64 64"><rect width="64" height="64" fill="#ffd60a"/><circle cx="32" cy="32" r="22" fill="#0000ff"/></svg>"##;
    fs::write(&svg_path, svg).unwrap();
    fs::write(&png_path, make_png(64, 64, [0x10, 0x99, 0x88, 0xff])).unwrap();

    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(500.), px(400.)), |window, cx| ImageMarkdownSample {
        view: cx
            .new(|cx| super::TetherWindow::loading(window, cx, super::super::View::Command, false)),
        source: format!("![矢量]({})", svg_path.display()),
        workspace: Some(temp.path().to_path_buf()),
        width: px(400.),
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    visual.update(|window, _| window.activate_window());
    wait_for_images(&mut visual, cx);
    let svg_bounds = visual.debug_bounds("markdown-image").expect("应渲染 SVG");
    assert_eq!(svg_bounds.size.width, px(64.));
    assert_eq!(svg_bounds.size.height, px(64.));

    // data:image/svg+xml 同样保持逻辑尺寸 64x64。
    let encoded_svg = svg
        .replace('%', "%25")
        .replace('<', "%3C")
        .replace('>', "%3E")
        .replace(' ', "%20")
        .replace('"', "%22")
        .replace('#', "%23");
    handle
        .update(&mut visual, |sample, _, cx| {
            sample.source = format!("![内嵌矢量](data:image/svg+xml,{encoded_svg})");
            cx.notify();
        })
        .unwrap();
    wait_for_images(&mut visual, cx);
    let data_svg_bounds = visual
        .debug_bounds("markdown-image")
        .expect("应渲染 data SVG");
    assert_eq!(data_svg_bounds.size.width, px(64.));
    assert_eq!(data_svg_bounds.size.height, px(64.));

    // 普通 64x64 PNG 不得被误缩放。
    handle
        .update(&mut visual, |sample, _, cx| {
            sample.source = format!("![位图]({})", png_path.display());
            cx.notify();
        })
        .unwrap();
    wait_for_images(&mut visual, cx);
    let png_bounds = visual.debug_bounds("markdown-image").expect("应渲染 PNG");
    assert_eq!(png_bounds.size.width, px(64.));
    assert_eq!(png_bounds.size.height, px(64.));
}

#[gpui_kit::test]
fn markdown_standalone_animated_gif_advances_frames(cx: &mut TestAppContext) {
    use super::{PreviewInput, PreviewKey, MARKDOWN_PREVIEW_BOUNDS};

    let temp = tempfile::tempdir().unwrap();
    let gif_path = temp.path().join("anim.gif");
    fs::write(&gif_path, make_two_frame_gif(32, 32, 2)).unwrap(); // 20ms per frame

    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_reduce_motion(false);
    });
    let handle = cx.open_window(size(px(480.), px(320.)), |window, cx| ImageMarkdownSample {
        view: cx
            .new(|cx| super::TetherWindow::loading(window, cx, super::super::View::Command, false)),
        source: format!("![动图]({})", gif_path.display()),
        workspace: Some(temp.path().to_path_buf()),
        width: px(400.),
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    visual.update(|window, _| window.activate_window());
    wait_for_images(&mut visual, cx);

    let bounds = visual.debug_bounds("markdown-image").expect("应渲染 GIF");
    assert_eq!(bounds.size.width, px(32.));
    assert_eq!(bounds.size.height, px(32.));

    let resource = PreviewKey {
        input: PreviewInput::Paths(vec![gif_path]),
        bounds: MARKDOWN_PREVIEW_BOUNDS,
    };
    let (image_id, active, delay0) = visual.update(|window, cx| {
        let rendered = window
            .get_asset::<PreviewKey>(&resource, cx)
            .expect("GIF 应已加载")
            .expect("GIF 解码应成功");
        assert_eq!(rendered.frame_count(), 2);
        (rendered.id, window.is_window_active(), std::time::Duration::from(rendered.delay(0)))
    });
    assert!(
        visual.update(|window, _| window.has_image_frame_atlas_entry(image_id, 0)),
        "首帧应已进入图集"
    );
    assert!(
        !visual.update(|window, _| window.has_image_frame_atlas_entry(image_id, 1)),
        "初始绘制时不应直接跳过首帧绘制第二帧"
    );

    std::thread::sleep(delay0 + std::time::Duration::from_millis(30));
    visual.update(|window, cx| {
        begin_frame(window);
        window.draw(cx).clear(cx);
    });
    assert!(
        visual.update(|window, _| window.has_image_frame_atlas_entry(image_id, 1)),
        "等待帧间隔并重绘后，独立 GIF 应推进到第 2 帧（active={active}, delay0={delay0:?}）"
    );
}

#[gpui_kit::test]
fn preview_lru_releases_assets_and_atlas_and_keeps_oversize_until_unmounted(
    cx: &mut TestAppContext,
) {
    use super::{PreviewCache, PreviewInput, PreviewKey, RenderCache, MARKDOWN_PREVIEW_BOUNDS};
    use base64::Engine as _;
    use gpui_kit::SharedUri;

    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("small.png");
    fs::write(&path, make_png(16, 16, [255; 4])).unwrap();
    let local = PreviewKey {
        input: PreviewInput::Paths(vec![path.clone()]),
        bounds: MARKDOWN_PREVIEW_BOUNDS,
    };
    let data = format!(
        "data:image/png;base64,{}",
        super::BASE64_STANDARD.encode(make_png(12, 12, [125; 4]))
    );
    let inline = PreviewKey {
        input: PreviewInput::Data(SharedUri::from(data.clone())),
        bounds: MARKDOWN_PREVIEW_BOUNDS,
    };
    let large = temp.path().join("large.png");
    fs::write(&large, make_png(64, 64, [200; 4])).unwrap();
    let oversize = PreviewKey {
        input: PreviewInput::Paths(vec![large.clone()]),
        bounds: MARKDOWN_PREVIEW_BOUNDS,
    };

    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_global(PreviewCache {
            idle: RenderCache::new(128, 1500),
            ..Default::default()
        });
    });
    let handle = cx.open_window(size(px(480.), px(320.)), |window, cx| ImageMarkdownSample {
        view: cx
            .new(|cx| super::TetherWindow::loading(window, cx, super::super::View::Command, false)),
        source: format!("![local]({})", path.display()),
        workspace: None,
        width: px(400.),
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    let show = |visual: &mut VisualTestContext, cx: &mut TestAppContext, source: String| {
        handle
            .update(visual, |sample, _, cx| {
                sample.source = source;
                cx.notify();
            })
            .unwrap();
        wait_for_images(visual, cx);
    };
    wait_for_images(&mut visual, cx);
    let first = visual.update(|window, cx| {
        let image = cx.fetch_asset::<PreviewKey>(&local).unwrap().unwrap();
        assert!(window.has_image_atlas_entry(&image));
        image
    });
    show(&mut visual, cx, format!("![inline]({data})"));
    visual.update(|_, cx| assert!(cx.has_asset::<PreviewKey>(&local)));
    show(&mut visual, cx, format!("![large]({})", large.display()));
    let temporary = visual.update(|window, cx| {
        assert!(!cx.has_asset::<PreviewKey>(&local));
        assert!(!window.has_image_atlas_entry(&first));
        assert!(cx.has_asset::<PreviewKey>(&inline));
        cx.fetch_asset::<PreviewKey>(&oversize).unwrap().unwrap()
    });
    wait_for_images(&mut visual, cx);
    visual.update(|_, cx| {
        assert!(Arc::ptr_eq(
            &temporary,
            &cx.fetch_asset::<PreviewKey>(&oversize).unwrap().unwrap()
        ))
    });
    show(&mut visual, cx, "空".to_owned());
    visual.update(|window, cx| {
        assert!(!cx.has_asset::<PreviewKey>(&oversize));
        assert!(!window.has_image_atlas_entry(&temporary));
        assert!(cx.has_asset::<PreviewKey>(&inline));
    });
}
