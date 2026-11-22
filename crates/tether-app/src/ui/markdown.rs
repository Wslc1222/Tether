use std::{
    hash::{DefaultHasher, Hash, Hasher},
    path::PathBuf,
};

use gpui_kit::{
    base::{
        h_flex,
        text::{
            markdown_ast, InlineElement, InlineRenderContext, MarkdownExtensions, MarkdownNode,
            MarkdownParseContext, MarkdownPlugin, TextView, TextViewStyle,
        },
        v_flex, StyledExt,
    },
    component::{
        button::{Button, ButtonVariants},
        label::Label,
        ActiveTheme,
    },
    prelude::FluentBuilder,
    *,
};
use url::{ParseError, Url};

use crate::icons::AppIcon;

use super::{icon_button, palette::Palette, toast::ToastKind, TetherWindow};

mod highlight;
mod rich_block;

use highlight::highlight_code;
use rich_block::{RichBlockInput, RichBlockRegistry};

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
    offset: usize,
    closed: bool,
}

fn parse_code_block(
    node: &markdown_ast::Node,
    cx: &MarkdownParseContext<'_>,
) -> Option<MarkdownNode> {
    let markdown_ast::Node::Code(code) = node else {
        return None;
    };
    let source = cx.node_source(node).unwrap_or_default();
    let mut lines = source.lines();
    let opening = lines.next().unwrap_or_default().trim_start();
    let closed = opening.starts_with(['`', '~'])
        && lines.last().is_some_and(|closing| {
            let fence = opening.as_bytes()[0];
            let length = opening.bytes().take_while(|&byte| byte == fence).count();
            let mut closing = closing.trim();
            while let Some(quoted) = closing.strip_prefix('>') {
                closing = quoted.trim_start();
            }
            closing.len() >= length && closing.bytes().all(|byte| byte == fence)
        });
    let block = CodeBlock {
        language: code.lang.as_deref().unwrap_or("纯文本").into(),
        code: code.value.clone().into(),
        offset: cx.offset() + code.position.as_ref().map_or(0, |pos| pos.start.offset),
        closed,
    };
    Some(
        MarkdownNode::new("code-card", block.clone())
            .text(block.code)
            .markdown(source),
    )
}

impl TetherWindow {
    pub(super) fn markdown(
        &self,
        message_id: &str,
        text: &str,
        workspace: Option<&std::path::Path>,
        cx: &Context<Self>,
    ) -> Div {
        let palette = Palette::current(cx);
        let mono = cx.theme().mono_font_family.clone();
        let view = cx.weak_entity();
        let link_view = view.clone();
        let workspace = workspace.map(PathBuf::from);
        let message_id = SharedString::from(message_id.to_owned());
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
        let extensions = code_cards(
            RichBlockRegistry::default_registry(),
            message_id.clone(),
            move |cx| {
                let _ = view.update(cx, |view, cx| {
                    view.toast(ToastKind::Success, "已复制代码", cx);
                });
            },
        )
        .raw_html(false)
        .plugin(Strong);

        div()
            .w_full()
            .min_w_0()
            .text_size(px(14.))
            .line_height(px(21.))
            .text_color(palette.text_body)
            .child(
                TextView::markdown(message_id, text.to_owned())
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

fn code_cards(
    registry: &'static RichBlockRegistry,
    message_id: SharedString,
    copied: impl Fn(&mut App) + Clone + Send + Sync + 'static,
) -> MarkdownExtensions {
    MarkdownExtensions::default()
        .block_parser(parse_code_block)
        .block_renderer("code-card", move |node, window, cx| {
            let block = node.data::<CodeBlock>().expect("代码块来自 Markdown 解析");
            let mut hasher = DefaultHasher::new();
            (&message_id, block.offset).hash(&mut hasher);
            let block_key = hasher.finish();
            let palette = Palette::current(cx);
            let rich = block
                .closed
                .then(|| {
                    registry.render(
                        &RichBlockInput {
                            language: &block.language,
                            code: &block.code,
                            block_key,
                            palette,
                        },
                        window,
                        cx,
                    )
                })
                .flatten();
            let (label, toggle, body) = if let Some(rich) = rich {
                let state = window.use_keyed_state(("code-source", block_key), cx, |_, _| false);
                let show_source = *state.read(cx);
                let action = if show_source { "预览" } else { "源码" };
                let toggle = div().debug_selector(|| action.to_owned()).child(
                    Button::new(("code-toggle", block_key))
                        .ghost()
                        .compact()
                        .h(px(22.))
                        .px(px(7.))
                        .text_size(px(11.))
                        .text_color(palette.text_secondary)
                        .label(action)
                        .on_click(move |_, _, cx| {
                            state.update(cx, |show_source, cx| {
                                *show_source = !*show_source;
                                cx.notify();
                            })
                        }),
                );
                let body = if show_source {
                    code_body(block, palette, cx)
                } else {
                    rich.body
                };
                let body = if cx.reduce_motion() {
                    body
                } else {
                    div()
                        .w_full()
                        .min_w_0()
                        .child(body)
                        .with_animation(
                            ("code-content", u64::from(show_source)),
                            Animation::new(super::motion::HOVER),
                            |body, progress| body.opacity(0.82 + 0.18 * progress),
                        )
                        .into_any_element()
                };
                (rich.label, Some(toggle), body)
            } else {
                (block.language.clone(), None, code_body(block, palette, cx))
            };
            let code = block.code.clone();
            let copied = copied.clone();
            v_flex()
                .id(("code-card", block_key))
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
                            div().min_w_0().debug_selector(|| label.to_string()).child(
                                Label::new(label)
                                    .min_w_0()
                                    .truncate()
                                    .when(toggle.is_none(), |label| {
                                        label.font_family(cx.theme().mono_font_family.clone())
                                    })
                                    .text_size(px(11.))
                                    .text_color(palette.text_secondary),
                            ),
                        )
                        .child(
                            h_flex().flex_shrink_0().gap(px(3.)).children(toggle).child(
                                div().debug_selector(|| "copy-code".into()).child(
                                    icon_button(
                                        ("copy-code", block_key),
                                        AppIcon::Copy,
                                        "复制代码",
                                    )
                                    .size(px(20.))
                                    .text_color(palette.text_secondary)
                                    .on_click(
                                        move |_, _, cx| {
                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                code.to_string(),
                                            ));
                                            copied(cx);
                                        },
                                    ),
                                ),
                            ),
                        ),
                )
                .child(body)
        })
}

fn code_body(block: &CodeBlock, palette: Palette, cx: &App) -> AnyElement {
    div()
        .id("code-text")
        .debug_selector(|| "code-text".into())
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
        .child(
            StyledText::new(block.code.clone()).with_highlights(highlight_code(
                &block.language,
                &block.code,
                &palette,
            )),
        )
        .into_any_element()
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
mod tests;
