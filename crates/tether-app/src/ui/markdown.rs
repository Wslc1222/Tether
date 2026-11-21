use std::path::PathBuf;

use gpui_kit::{
    base::{
        h_flex,
        text::{
            markdown_ast, InlineElement, InlineRenderContext, MarkdownExtensions, MarkdownNode,
            MarkdownParseContext, MarkdownPlugin, TextView, TextViewStyle,
        },
        v_flex, StyledExt,
    },
    component::{label::Label, ActiveTheme},
    *,
};
use url::{ParseError, Url};

use crate::icons::AppIcon;

use super::{icon_button, palette::Palette, toast::ToastKind, TetherWindow};

mod highlight;

use highlight::highlight_code;

struct Strong;

impl Strong {
    fn style(palette: Palette, inherited: Hsla) -> TextStyleRefinement {
        TextStyleRefinement {
            color: Some(if inherited == palette.md_link {
                inherited
            } else {
                palette.md_strong
            }),
            font_weight: Some(FontWeight::SEMIBOLD),
            ..Default::default()
        }
    }
}

impl MarkdownPlugin for Strong {
    fn name(&self) -> &str {
        "strong"
    }

    fn parse(
        &self,
        node: &markdown_ast::Node,
        cx: &MarkdownParseContext<'_>,
    ) -> Option<MarkdownNode> {
        let markdown_ast::Node::Strong(strong) = node else {
            return None;
        };
        // 自定义内联元素是原子对象。复合标记继续交给原生渲染，以保留链接、代码胶囊和图片。
        let [markdown_ast::Node::Text(text)] = strong.children.as_slice() else {
            return None;
        };
        Some(
            MarkdownNode::new(self.name(), ())
                .text(
                    text.value
                        .split_ascii_whitespace()
                        .collect::<Vec<_>>()
                        .join(" "),
                )
                .markdown(cx.node_source(node)?),
        )
    }

    fn render_inline(
        &self,
        node: &MarkdownNode,
        context: &InlineRenderContext,
        _: &mut Window,
        cx: &mut App,
    ) -> Option<InlineElement> {
        let mut text = div();
        text.style().text = Self::style(Palette::current(cx), context.text_style().color);
        Some(InlineElement::new(text.child(node.as_text().to_owned())))
    }
}

#[derive(Clone)]
struct CodeBlock {
    language: SharedString,
    code: SharedString,
}

fn parse_code_block(
    node: &markdown_ast::Node,
    cx: &MarkdownParseContext<'_>,
) -> Option<MarkdownNode> {
    let markdown_ast::Node::Code(code) = node else {
        return None;
    };
    let block = CodeBlock {
        language: code.lang.as_deref().unwrap_or("纯文本").into(),
        code: code.value.clone().into(),
    };
    Some(
        MarkdownNode::new("code-card", block.clone())
            .text(block.code)
            .markdown(cx.node_source(node).unwrap_or_default()),
    )
}

impl TetherWindow {
    pub(super) fn markdown(
        &self,
        text: &str,
        workspace: Option<&std::path::Path>,
        cx: &Context<Self>,
    ) -> Div {
        let palette = Palette::current(cx);
        let mono = cx.theme().mono_font_family.clone();
        let view = cx.weak_entity();
        let link_view = view.clone();
        let workspace = workspace.map(PathBuf::from);
        let mut table = StyleRefinement::default()
            .rounded(px(8.))
            .bg(palette.canvas_bg);
        table.overflow.x = Some(Overflow::Scroll);
        let style = TextViewStyle::from_theme(&gpui_kit::base::Theme::global(cx))
            .with_foreground(palette.text_body)
            .with_link(palette.md_link)
            .with_paragraph_gap(rems(0.45))
            .with_heading(move |level| {
                let (size, height, gap) = match level {
                    1 => (26., 32., 5.),
                    2 => (24., 28., 4.),
                    3 => (16., 20., 3.),
                    4 => (14., 19., 3.),
                    _ => (13., 18., 3.),
                };
                StyleRefinement::default()
                    .text_size(px(size))
                    .line_height(px(height))
                    .pb(px(gap))
                    .text_color(palette.md_heading)
            })
            .with_inline_code_style(
                StyleRefinement::default()
                    .font_family(mono)
                    .text_size(px(12.))
                    .text_color(palette.md_code)
                    .bg(palette.md_code_bg)
                    .px(px(6.))
                    .py(px(2.))
                    .rounded(px(5.)),
            )
            .with_table(table)
            .with_table_head(
                StyleRefinement::default()
                    .bg(palette.soft_bg)
                    .text_color(palette.md_table_head)
                    .font_semibold(),
            )
            .with_table_cell(
                StyleRefinement::default()
                    .text_size(px(12.5))
                    .line_height(px(18.))
                    .px(px(11.))
                    .py(px(5.)),
            );
        let extensions = MarkdownExtensions::default()
            .raw_html(false)
            .plugin(Strong)
            .block_parser(parse_code_block)
            .block_renderer("code-card", move |node, _, cx| {
                let block = node.data::<CodeBlock>().expect("代码块来自 Markdown 解析");
                let code = block.code.clone();
                let view = view.clone();
                let palette = Palette::current(cx);
                let highlights = highlight_code(&block.language, &code, &palette);
                v_flex()
                    .w_full()
                    .min_w_0()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(palette.hairline)
                    .bg(palette.soft_bg)
                    .child(
                        h_flex()
                            .h(px(28.))
                            .justify_between()
                            .px(px(11.))
                            .child(
                                Label::new(block.language.clone())
                                    .min_w_0()
                                    .truncate()
                                    .font_family(cx.theme().mono_font_family.clone())
                                    .text_size(px(11.))
                                    .text_color(palette.text_secondary),
                            )
                            .child(
                                icon_button("copy-code", AppIcon::Copy, "复制代码")
                                    .size(px(20.))
                                    .text_color(palette.text_secondary)
                                    .on_click(move |_, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            code.to_string(),
                                        ));
                                        let _ = view.update(cx, |view, cx| {
                                            view.toast(ToastKind::Success, "已复制代码", cx);
                                        });
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .id("code-text")
                            .min_w_0()
                            .max_h(px(300.))
                            .overflow_scroll()
                            .px(px(11.))
                            .pb(px(11.))
                            .font_family(cx.theme().mono_font_family.clone())
                            .text_size(px(13.))
                            .line_height(px(19.))
                            .text_color(palette.text_body)
                            .whitespace_nowrap()
                            .child(StyledText::new(block.code.clone()).with_highlights(highlights)),
                    )
            });

        div()
            .w_full()
            .min_w_0()
            .text_size(px(14.))
            .line_height(px(21.))
            .text_color(palette.text_body)
            .child(
                TextView::markdown("markdown", text.to_owned())
                    .style(style)
                    .markdown_extensions(extensions)
                    .on_link_click(move |href, event, _, cx| {
                        let activate = match event {
                            ClickEvent::Mouse(click) => {
                                matches!(click.up.button, MouseButton::Left | MouseButton::Middle)
                            }
                            ClickEvent::Keyboard(_) => true,
                            ClickEvent::Touch(touch) => !touch.long_press,
                        };
                        if !activate {
                            return;
                        }
                        if let Some(target) = link_target(href, workspace.as_deref()) {
                            cx.open_url(target.as_str());
                        } else {
                            let _ = link_view.update(cx, |view, cx| {
                                view.toast(ToastKind::Warning, "无法打开此链接", cx);
                            });
                        }
                    }),
            )
    }
}

fn link_target(href: &str, workspace: Option<&std::path::Path>) -> Option<Url> {
    match Url::parse(href) {
        Ok(url) if matches!(url.scheme(), "http" | "https" | "mailto") => Some(url),
        Ok(url) if url.scheme() == "file" => {
            let workspace = workspace?.canonicalize().ok()?;
            let path = url.to_file_path().ok()?.canonicalize().ok()?;
            (path.is_file() && path.starts_with(workspace)).then_some(url)
        }
        Err(ParseError::RelativeUrlWithoutBase) => {
            let workspace = workspace?.canonicalize().ok()?;
            let url = Url::from_directory_path(&workspace).ok()?.join(href).ok()?;
            let path = url.to_file_path().ok()?.canonicalize().ok()?;
            (path.is_file() && path.starts_with(workspace)).then_some(url)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        sync::{Arc, Mutex},
    };

    use gpui_kit::{
        base::text::{MarkdownExtensions, TextView},
        component::{Theme, ThemeMode},
        div, px, size, Context, FontWeight, ParentElement, Render, TestAppContext, Window,
    };

    use super::{link_target, parse_code_block, CodeBlock, Palette, Strong};

    struct MarkdownSample(Arc<Mutex<Vec<(String, String)>>>);

    impl Render for MarkdownSample {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl gpui_kit::IntoElement {
            let blocks = self.0.clone();
            TextView::markdown(
                "sample",
                "# 一级\n\n## 二级\n\n### 三级\n\n#### 四级\n\n**Rust + GPUI** 和 *斜体*。\n\n| 模块 | 职责 |\n| --- | --- |\n| `core` | [架构][doc] |\n\n> ~~~bash extra\n> printf '你好'\n> ~~~\n\n- 无序\n\n1. 有序\n\n[doc]: https://example.com\n\n````rust\nlet fence = \"```\";",
            )
            .markdown_extensions(MarkdownExtensions::default()
                .plugin(Strong)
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
    fn strong_uses_semantic_color_and_semibold_in_both_appearances(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            for mode in [ThemeMode::Light, ThemeMode::Dark] {
                Theme::change(mode, None, cx);
                let palette = Palette::current(cx);
                let style = Strong::style(palette, palette.text_body);
                assert_eq!(style.color, Some(palette.md_strong));
                assert_eq!(style.font_weight, Some(FontWeight::SEMIBOLD));
            }
        });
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

    #[test]
    fn markdown_opens_web_links_and_files_within_the_workspace() {
        let temp = tempfile::tempdir().unwrap();
        let workspace = temp.path().join("workspace");
        fs::create_dir(&workspace).unwrap();
        fs::write(workspace.join("设计 说明.md"), "").unwrap();
        fs::write(temp.path().join("outside.md"), "").unwrap();
        let opened = link_target(
            "%E8%AE%BE%E8%AE%A1%20%E8%AF%B4%E6%98%8E.md",
            Some(&workspace),
        )
        .unwrap();
        assert_eq!(
            opened.to_file_path().unwrap(),
            workspace.canonicalize().unwrap().join("设计 说明.md")
        );
        assert!(link_target("../outside.md", Some(&workspace)).is_none());
        assert!(link_target("javascript:void(0)", Some(&workspace)).is_none());
        assert!(link_target("https://example.com", None).is_some());
    }
}
