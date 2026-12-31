use std::{
    borrow::{Borrow, Cow},
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    hash::{DefaultHasher, Hash, Hasher},
    path::{Path, PathBuf},
    rc::Rc,
    sync::{Arc, LazyLock, Mutex},
};

use base64::{engine::general_purpose::STANDARD as BASE64_STANDARD, Engine as _};
use gpui_kit::{
    base::{
        h_flex,
        text::{
            markdown_ast, Link, MarkdownExtensions, MarkdownNode, MarkdownParseContext, TextView,
            TextViewStyle,
        },
        v_flex, StyledExt,
    },
    component::{
        button::{Button, ButtonVariants},
        label::Label,
        scroll::{Scrollbar, ScrollbarMode},
        tooltip::Tooltip,
        ActiveTheme,
    },
    prelude::FluentBuilder,
    *,
};
use regex::Regex;
use url::{ParseError, Url};

use crate::icons::AppIcon;

use super::{
    icon_button,
    palette::{Palette, RADIUS_CONTROL},
    toast::ToastKind,
    TetherWindow,
};

mod highlight;
mod rich_block;

use highlight::highlight_code;
use rich_block::{RichBlockInput, RichBlockRegistry};

// 渲染缓存的命中路径只做哈希查找。达到上限时才查找最久未使用的项。
pub(super) struct RenderCache<K, V> {
    entries: HashMap<K, (V, usize, u64)>,
    capacity: usize,
    byte_limit: usize,
    pub(super) bytes: usize,
    clock: u64,
}

impl<K: Eq + Hash + Clone, V> RenderCache<K, V> {
    pub(super) fn new(capacity: usize, byte_limit: usize) -> Self {
        Self {
            entries: HashMap::new(),
            capacity,
            byte_limit,
            bytes: 0,
            clock: 0,
        }
    }

    pub(super) fn get_mut<Q>(&mut self, key: &Q) -> Option<&mut V>
    where
        K: Borrow<Q>,
        Q: Eq + Hash + ?Sized,
    {
        let (value, _, used) = self.entries.get_mut(key)?;
        self.clock += 1;
        *used = self.clock;
        Some(value)
    }

    pub(super) fn insert(&mut self, key: K, value: V, bytes: usize) -> Vec<(K, V)> {
        let mut evicted = Vec::new();
        if let Some((value, size, _)) = self.entries.remove(&key) {
            self.bytes -= size;
            evicted.push((key.clone(), value));
        }
        if self.capacity == 0 || bytes > self.byte_limit {
            return evicted;
        }
        while self.entries.len() >= self.capacity || self.bytes > self.byte_limit - bytes {
            let oldest = self
                .entries
                .iter()
                .min_by_key(|(_, (_, _, used))| used)
                .map(|(key, _)| key.clone())
                .expect("超出缓存容量时至少有一个条目");
            let (value, size, _) = self.entries.remove(&oldest).unwrap();
            self.bytes -= size;
            evicted.push((oldest, value));
        }
        self.clock += 1;
        self.entries.insert(key, (value, bytes, self.clock));
        self.bytes += bytes;
        evicted
    }
}

type PreparedMarkdown = (
    SharedString,
    Arc<HashMap<String, Link>>,
    Arc<HashMap<String, Link>>,
);

fn prepare_markdown(source: &str) -> PreparedMarkdown {
    thread_local! {
        static CACHE: RefCell<RenderCache<SharedString, PreparedMarkdown>> =
            RefCell::new(RenderCache::new(256, 8 * 1024 * 1024));
    }
    CACHE.with_borrow_mut(|cache| {
        if let Some(prepared) = cache.get_mut(source) {
            return prepared.clone();
        }
        let original = SharedString::from(source);
        let normalized = match normalize_embeds(source) {
            Cow::Borrowed(_) => original.clone(),
            Cow::Owned(text) => text.into(),
        };
        let (references, definitions) = reference_links(source);
        let references = Arc::new(references);
        let definitions = Arc::new(definitions);
        let map_bytes = |map: &HashMap<String, Link>| {
            map.iter()
                .map(|(key, link)| {
                    key.len() + link.url.len() + link.title.as_deref().map_or(0, str::len)
                })
                .sum::<usize>()
        };
        // 引用标签、定义标识符、URL 与标题都从原文提取，也计入预算。
        let bytes = source.len() + normalized.len() + map_bytes(&references) + map_bytes(&definitions);
        let prepared = (normalized, references, definitions);
        cache.insert(original, prepared.clone(), bytes);
        prepared
    })
}

#[derive(Clone)]
struct CodeBlock {
    language: SharedString,
    code: SharedString,
    offset: usize,
    closed: bool,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct EmbedReference {
    src: String,
    title: Option<String>,
}

const VISUALIZE_START: &str = "\u{e200}visualize\u{e202}";

fn visualize_embed(payload: &str) -> Option<(String, usize)> {
    #[derive(serde::Deserialize)]
    struct Directive {
        path: PathBuf,
        title: Option<String>,
    }

    if !payload.trim_start().starts_with('{') {
        return None;
    }
    let mut json = serde_json::Deserializer::from_str(payload).into_iter::<Directive>();
    let Directive { path, title } = json.next()?.ok()?;
    let rest = payload[json.byte_offset()..]
        .trim_start()
        .strip_prefix('\u{e201}')?;
    let extension = path.extension()?.to_str()?;
    if !extension.eq_ignore_ascii_case("html") && !extension.eq_ignore_ascii_case("htm") {
        return None;
    }
    let url = Url::from_file_path(path).ok()?;
    let src = if title.is_some() {
        serde_json::to_string(&EmbedReference {
            src: url.into(),
            title,
        })
        .expect("内嵌引用可以序列化为 JSON")
    } else {
        url.into()
    };
    Some((src, payload.len() - rest.len()))
}

fn normalize_embeds(source: &str) -> Cow<'_, str> {
    static OPEN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?i)^<agent-embed(?:\s+[^\s=/>"']+(?:\s*=\s*(?:"[^"]*"|'[^']*'|[^\s>]+))?)*?\s+src="([^"\r\n]+)""#)
            .expect("内嵌标签语法有效")
    });
    static CLOSE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)^\s*</agent-embed>").expect("内嵌标签闭合语法有效"));
    const TAG: &str = "<agent-embed";
    if !source.contains(VISUALIZE_START)
        && !source.match_indices('<').any(|(start, _)| {
            source
                .get(start..start + TAG.len())
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case(TAG))
        })
    {
        return Cow::Borrowed(source);
    }
    // 关闭块级 HTML，避免独立标签吞掉同一段里的正文或紧随其后的围栏。
    // Markdown 仍负责识别围栏、行内代码、转义和合法的 HTML 标签边界。
    let mut options = markdown::ParseOptions::gfm();
    options.constructs.html_flow = false;
    let Ok(root) = markdown::to_mdast(source, &options) else {
        return Cow::Borrowed(source);
    };
    let mut pending = vec![&root];
    let mut output = String::new();
    let mut cursor = 0;
    let mut replace = |start, end, src: &str| {
        if start < cursor {
            return;
        }
        // 保持 src 原文，围栏至少比 src 开头连续的波浪号长。
        let fence =
            "~".repeat(3.max(src.trim_start().bytes().take_while(|&b| b == b'~').count() + 1));
        output.push_str(&source[cursor..start]);
        output.push_str(&format!("\n\n{fence}agent-embed\n{src}\n{fence}\n\n"));
        cursor = end;
    };
    while let Some(node) = pending.pop() {
        if let Some(children) = node.children() {
            pending.extend(children.iter().rev());
        }
        let Some(position) = node.position() else {
            continue;
        };
        let start = position.start.offset;
        let end = position.end.offset;
        match node {
            markdown_ast::Node::Html(_) => {
                if let Some(src) = OPEN.captures(&source[start..end]).and_then(|m| m.get(1)) {
                    let end = end + CLOSE.find(&source[end..]).map_or(0, |m| m.end());
                    replace(start, end, src.as_str());
                }
            }
            markdown_ast::Node::Text(_) => {
                for (offset, _) in source[start..end].match_indices(VISUALIZE_START) {
                    let start = start + offset;
                    let payload = start + VISUALIZE_START.len();
                    // JSON 字符串可能含 Markdown 标记，指令结尾可以跨越文本节点。
                    if let Some((src, consumed)) = visualize_embed(&source[payload..]) {
                        replace(start, payload + consumed, &src);
                    }
                }
            }
            _ => {}
        }
    }
    if cursor == 0 {
        return Cow::Borrowed(source);
    }
    output.push_str(&source[cursor..]);
    Cow::Owned(output)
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

fn parse_wide_table(
    node: &markdown_ast::Node,
    cx: &MarkdownParseContext<'_>,
) -> Option<MarkdownNode> {
    use markdown_ast::{AlignKind, Node};

    let Node::Table(table) = node else {
        return None;
    };
    // 多列数据表保留横向滚动。普通对照表使用原生换行布局，避免
    // gpui-kit 滚动表格的 160–480 px 列宽下限把右列推出阅读区。
    if table.align.len() <= 4 {
        return None;
    }
    let (header, rows) = table.children.split_first()?;
    let mut source = cx.node_source(header)?.to_owned();
    source.push_str("\n|");
    for alignment in &table.align {
        source.push_str(match alignment {
            AlignKind::Left => " :--- |",
            AlignKind::Right => " ---: |",
            AlignKind::Center => " :---: |",
            AlignKind::None => " --- |",
        });
    }
    for row in rows {
        source.push('\n');
        source.push_str(cx.node_source(row)?);
    }
    let text = table
        .children
        .iter()
        .filter_map(Node::children)
        .map(|cells| {
            cells
                .iter()
                .take(table.align.len())
                .map(Node::to_string)
                .collect::<Vec<_>>()
                .join("\t")
        })
        .collect::<Vec<_>>()
        .join("\n");

    let mut references = HashSet::new();
    if source.contains('[') {
        let mut pending = vec![node];
        while let Some(node) = pending.pop() {
            match node {
                Node::LinkReference(link) => {
                    references.insert(link.identifier.as_str());
                }
                Node::ImageReference(image) => {
                    references.insert(image.identifier.as_str());
                }
                _ => {}
            }
            pending.extend(node.children().into_iter().flatten());
        }
    }
    let mut render_source = source.clone();
    if !references.is_empty() {
        let mut options = markdown::ParseOptions::gfm();
        options.constructs.html_flow = false;
        options.constructs.html_text = false;
        if let Ok(root) = markdown::to_mdast(cx.source(), &options) {
            let mut pending = vec![&root];
            while let Some(node) = pending.pop() {
                if let Node::Definition(definition) = node {
                    if references.remove(definition.identifier.as_str()) {
                        let url = definition
                            .url
                            .replace('&', "&amp;")
                            .replace('\\', "\\\\")
                            .replace('<', "&lt;")
                            .replace('>', "&gt;");
                        render_source
                            .push_str(&format!("\n\n[{}]: <{url}>", definition.identifier));
                        if let Some(title) = &definition.title {
                            let title = title
                                .replace('&', "&amp;")
                                .replace('\\', "\\\\")
                                .replace('"', "&quot;");
                            render_source.push_str(&format!(" \"{title}\""));
                        }
                    }
                }
                pending.extend(node.children().into_iter().flatten().rev());
            }
        }
    }
    Some(
        MarkdownNode::new("wide-table", SharedString::from(render_source))
            .text(text)
            .markdown(source),
    )
}

fn reference_links(source: &str) -> (HashMap<String, Link>, HashMap<String, Link>) {
    if !source.contains("]:") {
        return (HashMap::new(), HashMap::new());
    }
    let mut options = markdown::ParseOptions::gfm();
    options.constructs.html_flow = false;
    options.constructs.html_text = false;
    let Ok(document) = markdown::to_mdast(source, &options) else {
        return (HashMap::new(), HashMap::new());
    };
    let mut pending = vec![&document];
    let mut definitions = HashMap::new();
    let mut references = Vec::new();
    while let Some(node) = pending.pop() {
        match node {
            markdown_ast::Node::Definition(definition) => {
                definitions
                    .entry(&definition.identifier)
                    .or_insert(definition);
            }
            markdown_ast::Node::LinkReference(reference) => references.push(reference),
            _ => {}
        }
        pending.extend(node.children().into_iter().flatten().rev());
    }
    let to_link = |definition: &markdown_ast::Definition| {
        let mut link = Link::new(definition.url.clone());
        if let Some(title) = &definition.title {
            link = link.title(title.clone());
        }
        link
    };
    let link_refs = references
        .into_iter()
        .filter_map(|reference| {
            let label = reference.label.clone()?;
            let definition = definitions.get(&reference.identifier)?;
            Some((label, to_link(definition)))
        })
        .collect();
    let definition_map = definitions
        .into_iter()
        .map(|(identifier, definition)| (identifier.clone(), to_link(definition)))
        .collect();
    (link_refs, definition_map)
}

// 显式来源失效时，绝对路径仍可打开，但不能借用当前焦点的会话和工作区。
#[derive(Clone)]
pub(super) enum FileSource {
    Focus,
    Session(SharedString),
    Unavailable,
}

impl TetherWindow {
    pub(super) fn markdown(
        message_id: &str,
        text: &str,
        workspace: Option<&std::path::Path>,
        file_source: &FileSource,
        cx: &Context<Self>,
    ) -> Div {
        let palette = Palette::current(cx);
        let mono = cx.theme().mono_font_family.clone();
        let view = cx.weak_entity();
        let link_view = view.clone();
        let image_view = view.clone();
        let workspace = workspace.map(PathBuf::from);
        let image_workspace = workspace.clone();
        let standalone_workspace = workspace.clone();
        let file_source = file_source.clone();
        let image_file_source = file_source.clone();
        let open_link =
            move |href: &SharedString, event: &ClickEvent, _: &mut Window, cx: &mut App| {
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
                match link_target(href, workspace.as_deref()) {
                    Some(LinkTarget::External(url)) => cx.open_url(url.as_str()),
                    Some(LinkTarget::Local(path, anchor)) => {
                        let _ = link_view.update(cx, |view, cx| {
                            view.open_conversation_file(
                                path,
                                anchor,
                                &file_source,
                                |cx, path| cx.reveal_path(path),
                                cx,
                            );
                        });
                    }
                    None => {
                        let _ = link_view.update(cx, |view, cx| {
                            view.toast(ToastKind::Warning, "无法打开此链接", cx);
                        });
                    }
                }
            };
        let image_source = move |uri: &SharedUri| {
            markdown_image_source(uri, image_workspace.as_deref())
        };
        let wide_image_source = image_source.clone();
        let standalone_image_source = image_source.clone();
        let standalone_open_link = open_link.clone();
        let message_id = SharedString::from(message_id.to_owned());
        let table = StyleRefinement::default()
            .rounded(RADIUS_CONTROL)
            .bg(palette.canvas_bg);
        let style = TextViewStyle::from_theme(&gpui_kit::base::Theme::global(cx))
            .with_foreground(palette.md_strong)
            .with_link(palette.md_link)
            .with_border(palette.hairline)
            .with_paragraph_gap(rems(0.45))
            // GPUI 默认标记列仅为 1.4em，右对齐后两位序号几乎贴住卡片左缘。
            // 只扩展标记列，多位数可按固有宽度继续增长，代码块与表格不缩进。
            .with_list_style(
                StyleRefinement::default()
                    .min_w(px(32.))
                    .pl(px(6.))
                    .pr(px(7.))
                    .whitespace_nowrap(),
            )
            .with_heading(move |level| {
                let (size, height, gap) = match level {
                    1 => (21., 28., 6.),
                    2 => (18., 25., 5.),
                    3 => (16., 22., 4.),
                    4 => (14., 19., 3.),
                    _ => (13., 18., 3.),
                };
                StyleRefinement::default()
                    .text_size(px(size))
                    .line_height(px(height))
                    .pt(px(gap * 2.))
                    .pb(px(gap))
                    .font_semibold()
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
                    .rounded(RADIUS_CONTROL),
            )
            .with_table(table.clone())
            .with_table_head(
                StyleRefinement::default()
                    .bg(palette.soft_bg)
                    .text_color(palette.md_table_head)
                    .font_semibold(),
            )
            .with_table_cell(
                StyleRefinement::default()
                    .text_size(px(12.5))
                    .line_height(px(20.))
                    .whitespace_normal()
                    .px(px(11.))
                    .py(px(7.)),
            );
        let mut scrollable_table = table;
        scrollable_table.overflow.x = Some(Overflow::Scroll);
        let wide_style = style.clone().with_table(scrollable_table);
        let wide_open_link = open_link.clone();
        // gpui-kit 0.10 的 TextView 会把引用标签留在 title，绘制时可能丢失解析出的 URL。
        let (normalized, references, definitions) = prepare_markdown(text);
        let resolve_link = move |link: &Link, _: &App| {
            Some(if link.url.is_empty() {
                link.title
                    .as_deref()
                    .and_then(|label| references.get(label))
                    .unwrap_or(link)
                    .clone()
            } else {
                link.clone()
            })
        };
        let wide_resolve_link = resolve_link.clone();
        let table_view = view.clone();
        let image_message_id = message_id.clone();
        let extensions = code_cards(
            RichBlockRegistry::default_registry(),
            message_id.clone(),
            Some(cx.weak_entity()),
            move |cx| {
                let _ = view.update(cx, |view, cx| {
                    view.toast(ToastKind::Success, "已复制代码", cx);
                });
            },
        )
        // 原生粗体仍是可分行、可选择的文字。自定义内联块是不可拆分的，
        // 长粗体在窄列中会溢出，并被表格单元格的内容遮罩裁掉。
        .raw_html(false)
        .block_parser(parse_wide_table)
        .block_parser(move |node, cx| parse_standalone_image(node, &definitions, cx))
        .block_renderer("standalone-image", move |node, _, cx| {
            let data = node
                .data::<StandaloneImageData>()
                .expect("独立图片来自 Markdown 解析");
            let mut hasher = DefaultHasher::new();
            (&image_message_id, data.offset, &data.url).hash(&mut hasher);
            let key = hasher.finish();
            let source = standalone_image_source(&data.url);
            let local_path = if is_data_url(data.url.as_ref()) {
                None
            } else {
                resolve_local_image_path(data.url.as_ref(), standalone_workspace.as_deref())
            };
            let click_handler = if let Some(href) = data.link.clone() {
                let open_link = standalone_open_link.clone();
                Some(Rc::new(move |event: &ClickEvent, window: &mut Window, cx: &mut App| {
                    open_link(&href, event, window, cx);
                }) as ImageClickHandler)
            } else if let Some(local) = local_path {
                let image_view = image_view.clone();
                let image_file_source = image_file_source.clone();
                Some(Rc::new(move |event: &ClickEvent, _: &mut Window, cx: &mut App| {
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
                    if let Some(path) = local.existing_file() {
                        let _ = image_view.update(cx, |view, cx| {
                            view.open_conversation_file(
                                path,
                                None,
                                &image_file_source,
                                |cx, path| cx.open_with_system(path),
                                cx,
                            );
                        });
                    }
                }) as ImageClickHandler)
            } else {
                None
            };
            div()
                .w_full()
                .min_w_0()
                .child(SizedMarkdownImage {
                    key,
                    source,
                    alt: data.alt.clone(),
                    title: data.title.clone(),
                    palette: Palette::current(cx),
                    on_click: click_handler,
                })
        })
        .block_renderer("wide-table", move |node, _, cx| {
            let source = node
                .data::<SharedString>()
                .expect("宽表格来自 Markdown 解析");
            let offset = node.source_range().map_or(0, |range| range.start);
            let copy_source = source.clone();
            let table_view = table_view.clone();
            v_flex()
                .w_full()
                .min_w_0()
                .child(
                    h_flex().justify_end().child(
                        icon_button(("copy-table", offset), AppIcon::Copy, "复制表格")
                            .debug_selector(|| "copy-table".into())
                            .size(px(20.))
                            .text_color(Palette::current(cx).text_secondary)
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(
                                    copy_source.to_string(),
                                ));
                                let _ = table_view.update(cx, |view, cx| {
                                    view.toast(ToastKind::Success, "已复制表格", cx);
                                });
                            }),
                    ),
                )
                .child(
                    TextView::markdown(("wide-table", offset), source.clone())
                        .style(wide_style.clone().with_paragraph_gap(rems(0.)))
                        .markdown_raw_html(false)
                        .image_source(wide_image_source.clone())
                        .link(wide_resolve_link.clone())
                        .on_link_click(wide_open_link.clone()),
                )
        });

        div()
            .w_full()
            .min_w_0()
            .text_size(px(14.))
            .line_height(px(21.))
            .text_color(palette.text_body)
            .child(
                TextView::markdown(message_id, normalized)
                    .style(style)
                    .markdown_extensions(extensions)
                    .image_source(image_source)
                    .link(resolve_link)
                    .on_link_click(open_link),
            )
    }
}

fn code_cards(
    registry: &'static RichBlockRegistry,
    message_id: SharedString,
    view: Option<WeakEntity<TetherWindow>>,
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
                    if let Some((view, id)) = view.as_ref().and_then(|view| {
                        let id = view
                            .read_with(cx, |window, _| {
                                window
                                    .plugins
                                    .rich_block_owner(&block.language)
                                    .map(str::to_owned)
                            })
                            .ok()
                            .flatten()?;
                        Some((view, id))
                    }) {
                        return view
                            .update(cx, |view, cx| {
                                view.plugin_rich_block(
                                    &id,
                                    block_key,
                                    &block.language,
                                    &block.code,
                                    window,
                                    cx,
                                )
                            })
                            .ok()
                            .flatten()
                            .map(|(label, body)| rich_block::RichBlockRender::plugin(label, body));
                    }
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
            let scroll_state = window
                .use_keyed_state(("code-scroll", block_key), cx, |_, _| {
                    CodeScrollState::default()
                })
                .read(cx)
                .clone();
            let (label, toggle, body, extra_actions, code) = if let Some(rich) = rich {
                let code = rich.source_override.unwrap_or_else(|| block.code.clone());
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
                    code_body(&block.language, &code, palette, &scroll_state, block_key, cx)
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
                (rich.label, Some(toggle), body, rich.extra_actions, code)
            } else {
                (
                    block.language.clone(),
                    None,
                    code_body(
                        &block.language,
                        &block.code,
                        palette,
                        &scroll_state,
                        block_key,
                        cx,
                    ),
                    vec![],
                    block.code.clone(),
                )
            };
            let copied = copied.clone();
            v_flex()
                .id(("code-card", block_key))
                .w_full()
                .min_w_0()
                .rounded(RADIUS_CONTROL)
                .border_1()
                .border_color(if palette.is_dark {
                    palette.control_border
                } else {
                    palette.hairline
                })
                .bg(palette.md_code_bg)
                .child(
                    h_flex()
                        .h(px(28.))
                        .justify_between()
                        .px(px(11.))
                        .border_b_1()
                        .border_color(palette.hairline)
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
                            h_flex()
                                .flex_shrink_0()
                                .gap(px(3.))
                                .children(toggle)
                                .child(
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
                                )
                                .children(extra_actions),
                        ),
                )
                .child(body)
        })
}

const CODE_MAX_HEIGHT: Pixels = px(300.);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct CodeScrollOverflow {
    pub(super) horizontal: bool,
    pub(super) vertical: bool,
}

#[derive(Clone)]
pub(super) struct CodeScrollState {
    pub(super) handle: ScrollHandle,
    pub(super) last_offset: Rc<Cell<Point<Pixels>>>,
    pub(super) overflow: Rc<Cell<CodeScrollOverflow>>,
}

impl Default for CodeScrollState {
    fn default() -> Self {
        Self {
            handle: ScrollHandle::new(),
            last_offset: Rc::new(Cell::new(Point::default())),
            overflow: Rc::new(Cell::new(CodeScrollOverflow::default())),
        }
    }
}

fn code_scrollbar(scrollbar: Scrollbar, thumb: Hsla, hover: Hsla) -> Scrollbar {
    scrollbar
        .viewport_from_layout()
        .mode(ScrollbarMode::Always)
        .styles(|styles| {
        styles
            .track(|s| s.bg(transparent_black()).border_color(transparent_black()))
            .track_hover(|s| s.bg(transparent_black()).border_color(transparent_black()))
            .track_active(|s| s.bg(transparent_black()).border_color(transparent_black()))
            .thumb(|s| s.bg(thumb).radius(px(4.)))
            .thumb_hover(|s| s.bg(hover).radius(px(4.)))
            .thumb_active(|s| s.bg(hover).radius(px(4.)))
    })
}

// 等父元素的字体和颜色生效后直接生成 TextRun，避免 with_highlights 再收集一份 Vec。
#[derive(IntoElement)]
struct HighlightedCode {
    text: SharedString,
    highlights: highlight::Highlights,
}

impl RenderOnce for HighlightedCode {
    fn render(self, window: &mut Window, _: &mut App) -> impl IntoElement {
        StyledText::new(self.text)
            .with_default_highlights(&window.text_style(), self.highlights.iter().cloned())
    }
}

pub(super) fn code_body(
    language: &str,
    code: &SharedString,
    palette: Palette,
    state: &CodeScrollState,
    block_key: u64,
    cx: &App,
) -> AnyElement {
    let track = Scrollbar::width();
    let overflow = state.overflow.get();
    let max = state.handle.max_offset();
    let current = state.handle.offset();
    state.last_offset.set(point(
        current.x.clamp(-max.x, px(0.)),
        current.y.clamp(-max.y, px(0.)),
    ));
    let handle = state.handle.clone();
    let last_offset = state.last_offset.clone();
    let (thumb, hover) = if cx.theme().is_dark() {
        (
            palette.text_secondary.opacity(0.45),
            palette.text_secondary.opacity(0.72),
        )
    } else {
        (
            cx.theme().scrollbar_thumb,
            cx.theme().scrollbar_thumb_hover,
        )
    };
    let content = div()
        .id(("code-text", block_key))
        .debug_selector(|| "code-text".into())
        .flex_1()
        .min_w_0()
        .max_h(CODE_MAX_HEIGHT)
        .overflow_scroll()
        .track_scroll(&state.handle)
        .on_scroll(move |event, window, cx| {
            let max = handle.max_offset();
            let old = last_offset.get();
            let delta = event.delta.pixel_delta(window.line_height());
            if delta.x == px(0.) && delta.y == px(0.) {
                return;
            }
            let has_h = max.x > px(0.);
            let has_v = max.y > px(0.);
            let shift_horizontal = event.modifiers.shift && has_h && delta.y.abs() > px(0.);
            let is_horizontal = has_h && (shift_horizontal || delta.x.abs() >= delta.y.abs());
            if is_horizontal {
                let move_x = if shift_horizontal { delta.y } else { delta.x };
                let next_x = (old.x + move_x).clamp(-max.x, px(0.));
                let next = point(next_x, old.y);
                handle.set_offset(next);
                last_offset.set(next);
                window.refresh();
                cx.stop_propagation();
                return;
            }
            if has_v {
                let can_scroll_down = delta.y < px(0.) && old.y > -max.y + px(0.5);
                let can_scroll_up = delta.y > px(0.) && old.y < px(-0.5);
                if can_scroll_down || can_scroll_up {
                    let next_y = (old.y + delta.y).clamp(-max.y, px(0.));
                    let next = point(old.x, next_y);
                    handle.set_offset(next);
                    last_offset.set(next);
                    window.refresh();
                    cx.stop_propagation();
                    return;
                }
            }
            // 到达边界或无纵向溢出时恢复夹紧位置，放行冒泡给外层滚动容器。
            handle.set_offset(old);
            last_offset.set(old);
        })
        .px(px(11.))
        .pt(px(8.))
        .pb(px(8.))
        .font_family(cx.theme().mono_font_family.clone())
        .text_size(px(13.))
        .line_height(px(19.))
        .text_color(palette.text_body)
        .whitespace_nowrap()
        .flex()
        .items_start()
        .child(
            div()
                .flex_shrink_0()
                .whitespace_nowrap()
                .child(HighlightedCode {
                    text: code.clone(),
                    highlights: highlight_code(language, code, &palette),
                }),
        );
    let measure_state = state.clone();
    let measure = canvas(
        move |outer_bounds, window, _| {
            let max = measure_state.handle.max_offset();
            let vp = measure_state.handle.bounds().size;
            if vp.width <= px(0.) && vp.height <= px(0.) {
                return;
            }
            // 用内容真实尺寸与外层可用尺寸直接判定双轴溢出，避免槽道自耦合震荡。
            let content_w = vp.width + max.x;
            let content_h = vp.height + max.y;
            let next_v = content_h > CODE_MAX_HEIGHT + px(0.5);
            let avail_w = outer_bounds.size.width - if next_v { track } else { px(0.) };
            let next_h = content_w > avail_w + px(0.5);
            let next = CodeScrollOverflow {
                horizontal: next_h,
                vertical: next_v,
            };
            if measure_state.overflow.get() != next {
                measure_state.overflow.set(next);
                window.refresh();
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0();
    v_flex()
        .relative()
        .w_full()
        .min_w_0()
        .flex_shrink_0()
        .child(
            h_flex()
                .w_full()
                .min_w_0()
                .items_stretch()
                .child(content)
                .when(overflow.vertical, |el| {
                    el.child(
                        div()
                            .w(track)
                            .flex_shrink_0()
                            .relative()
                            .debug_selector(|| "code-vscroll-gutter".into())
                            .child(code_scrollbar(
                                Scrollbar::vertical(&state.handle).id(("code-vscroll", block_key)),
                                thumb,
                                hover,
                            )),
                    )
                }),
        )
        .when(overflow.horizontal, |el| {
            el.child(
                h_flex()
                    .w_full()
                    .h(track)
                    .flex_shrink_0()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h(track)
                            .relative()
                            .debug_selector(|| "code-hscroll-gutter".into())
                            .child(code_scrollbar(
                                Scrollbar::horizontal(&state.handle)
                                    .id(("code-hscroll", block_key)),
                                thumb,
                                hover,
                            )),
                    )
                    .when(overflow.vertical, |row| {
                        row.child(div().w(track).h(track).flex_shrink_0())
                    }),
            )
        })
        .child(measure)
        .into_any_element()
}

const DATA_IMAGE_CACHE_CAPACITY: usize = 128;
const DATA_IMAGE_CACHE_BYTES: usize = 32 * 1024 * 1024;
const MARKDOWN_IMAGE_MAX_HEIGHT: Pixels = px(480.);

static DATA_IMAGE_CACHE: LazyLock<Mutex<RenderCache<SharedString, Option<Arc<Image>>>>> =
    LazyLock::new(|| {
        Mutex::new(RenderCache::new(
            DATA_IMAGE_CACHE_CAPACITY,
            DATA_IMAGE_CACHE_BYTES,
        ))
    });

fn is_data_url(url: &str) -> bool {
    url.get(..5)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("data:"))
}

fn percent_decode_bytes(input: &str) -> Vec<u8> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_value(bytes[i + 1]), hex_value(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    out
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn decode_data_image_url(url: &str) -> Option<Arc<Image>> {
    if !is_data_url(url) {
        return None;
    }
    let (header, payload) = url[5..].split_once(',')?;
    let mut segments = header.split(';');
    let mime = segments.next()?.trim().to_ascii_lowercase();
    let format = ImageFormat::from_mime_type(&mime)?;
    let is_base64 = segments
        .next_back()
        .is_some_and(|param| param.trim().eq_ignore_ascii_case("base64"));
    let bytes = if is_base64 {
        let payload = payload.split('#').next().unwrap_or(payload);
        let raw: Cow<'_, [u8]> = if payload.contains('%') {
            Cow::Owned(percent_decode_bytes(payload))
        } else {
            Cow::Borrowed(payload.as_bytes())
        };
        let cleaned: Cow<'_, [u8]> = if raw.iter().any(|b| b.is_ascii_whitespace()) {
            Cow::Owned(
                raw.iter()
                    .copied()
                    .filter(|b| !b.is_ascii_whitespace())
                    .collect(),
            )
        } else {
            raw
        };
        BASE64_STANDARD.decode(cleaned.as_ref()).ok()?
    } else {
        percent_decode_bytes(payload)
    };
    if bytes.is_empty() {
        return None;
    }
    Some(Arc::new(Image::from_bytes(format, bytes)))
}

fn cached_data_image(url: &SharedUri) -> Option<Arc<Image>> {
    let key: &SharedString = url;
    if let Some(entry) = DATA_IMAGE_CACHE
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .get_mut(key.as_ref())
    {
        return entry.clone();
    }
    let decoded = decode_data_image_url(key.as_ref());
    let bytes = key.len() + decoded.as_ref().map_or(0, |image| image.bytes.len());
    DATA_IMAGE_CACHE
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .insert(key.clone(), decoded.clone(), bytes);
    decoded
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum LocalImagePath {
    Direct(PathBuf),
    Candidates(Vec<PathBuf>),
}

impl LocalImagePath {
    fn existing_file(&self) -> Option<PathBuf> {
        match self {
            Self::Direct(path) => path.is_file().then(|| path.clone()),
            Self::Candidates(paths) => paths.iter().find(|path| path.is_file()).cloned(),
        }
    }
}

fn resolve_local_image_path(raw: &str, workspace: Option<&Path>) -> Option<LocalImagePath> {
    let home = raw.starts_with("~/").then(std::env::home_dir).flatten();
    resolve_local_image_path_with_home(raw, workspace, home.as_deref())
}

fn resolve_local_image_path_with_home(
    raw: &str,
    workspace: Option<&Path>,
    home_dir: Option<&Path>,
) -> Option<LocalImagePath> {
    if raw.is_empty() || raw.trim().is_empty() || raw.starts_with(['#', '?']) {
        return None;
    }
    if raw
        .get(..5)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("file:"))
    {
        let url = Url::parse(raw).ok()?;
        if url.scheme() != "file" {
            return None;
        }
        return url.to_file_path().ok().map(LocalImagePath::Direct);
    }
    if Url::parse(raw).is_ok() || raw.starts_with("//") {
        return None;
    }
    let (base, relative_part, literal_path) = if raw.starts_with('/') {
        (PathBuf::from("/"), raw, PathBuf::from(raw))
    } else if let Some(rest) = raw.strip_prefix("~/") {
        if rest.is_empty() || rest.starts_with('/') {
            return None;
        }
        let home = home_dir?;
        (home.to_path_buf(), rest, home.join(rest))
    } else {
        let workspace = workspace?;
        (workspace.to_path_buf(), raw, workspace.join(raw))
    };
    if !relative_part.contains(['%', '?', '#']) {
        return Some(LocalImagePath::Direct(literal_path));
    }
    let decoded = Url::from_directory_path(&base)
        .ok()
        .and_then(|url| url.join(relative_part).ok())
        .and_then(|url| url.to_file_path().ok());
    if let Some(decoded) = decoded {
        if decoded != literal_path {
            return Some(LocalImagePath::Candidates(vec![literal_path, decoded]));
        }
    }
    Some(LocalImagePath::Direct(literal_path))
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum PreviewInput {
    Paths(Vec<PathBuf>),
    Inline(Arc<Image>),
    Data(SharedUri),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct PreviewKey {
    input: PreviewInput,
    bounds: (usize, usize),
}

impl Asset for PreviewKey {
    type Source = Self;
    type Output = Result<Arc<RenderImage>, ImageCacheError>;

    fn load(
        key: Self,
        cx: &mut App,
    ) -> impl std::future::Future<Output = Self::Output> + Send + 'static {
        let renderer = cx.svg_renderer();
        // 原生加载器仅作为 SVG 等格式的解码后备，不在 App 中另建路径资源。
        let mut paths = Vec::new();
        if let PreviewInput::Paths(candidates) = &key.input {
            for path in candidates {
                let fallback: std::pin::Pin<
                    Box<dyn std::future::Future<Output = Self::Output> + Send>,
                > = Box::pin(ImageAssetLoader::load(path.clone().into(), cx));
                paths.push((path.clone(), fallback));
            }
        }
        async move {
            let image = match key.input {
                PreviewInput::Paths(_) => {
                    // 在同一个后台任务中探测百分号转义候选路径，无需缓存额外的 ImagePathProbe。
                    let (path, fallback) = paths
                        .into_iter()
                        .find(|(path, _)| path.is_file())
                        .ok_or_else(|| ImageCacheError::Asset("本地图片不存在".into()))?;
                    #[cfg(target_os = "macos")]
                    if !path
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("svg"))
                    {
                        if let Some(preview) = crate::attachments::decode_preview(
                            crate::attachments::PreviewSource::File(&path),
                            key.bounds,
                            false,
                            renderer,
                        ) {
                            return Ok(preview.frame(false).0);
                        }
                    }
                    return fallback.await;
                }
                PreviewInput::Inline(image) => image,
                PreviewInput::Data(uri) => cached_data_image(&uri)
                    .ok_or_else(|| ImageCacheError::Asset("无效的内嵌图片".into()))?,
            };
            #[cfg(target_os = "macos")]
            if image.format != ImageFormat::Svg {
                if let Some(preview) = crate::attachments::decode_preview(
                    crate::attachments::PreviewSource::Bytes(&image.bytes),
                    key.bounds,
                    false,
                    renderer.clone(),
                ) {
                    return Ok(preview.frame(false).0);
                }
            }
            image.to_image_data(renderer).map_err(Into::into)
        }
    }
}

struct PreviewCache {
    active: HashMap<PreviewKey, usize>,
    idle: RenderCache<PreviewKey, ()>,
}

impl Global for PreviewCache {}
impl Default for PreviewCache {
    fn default() -> Self {
        Self {
            active: HashMap::new(),
            idle: RenderCache::new(128, 32 << 20),
        }
    }
}

impl PreviewKey {
    fn release(&self, cx: &mut App) {
        let cache = cx.default_global::<PreviewCache>();
        let count = cache.active.get_mut(self).unwrap();
        *count -= 1;
        if *count != 0 {
            return;
        }
        cache.active.remove(self);

        // 离屏时才进入 LRU。在途、失败和单张超预算的资源只存活到最后一个挂载点释放。
        let Some(Ok(image)) = cx.fetch_asset::<Self>(self) else {
            cx.remove_asset::<Self>(self);
            return;
        };
        let bytes = crate::attachments::pixel_bytes(&image)
            + match &self.input {
                PreviewInput::Inline(image) => image.bytes.len(),
                PreviewInput::Data(uri) => uri.len(),
                PreviewInput::Paths(_) => 0,
            };
        let idle = &mut cx.default_global::<PreviewCache>().idle;
        // 插件已单独缓存内嵌原文。离屏不再持有它，避免阻止插件回收或重新收纳超限原文。
        if matches!(self.input, PreviewInput::Inline(_)) || bytes > idle.byte_limit {
            cx.drop_image(image, None);
            cx.remove_asset::<Self>(self);
            return;
        }
        for (old, ()) in idle.insert(self.clone(), (), bytes) {
            if let Some(Ok(image)) = cx.fetch_asset::<Self>(&old) {
                cx.drop_image(image, None);
            }
            cx.remove_asset::<Self>(&old);
        }
    }
}

pub(super) fn preview_source(input: PreviewInput, bounds: (usize, usize)) -> ImageSource {
    let key = PreviewKey { input, bounds };
    let mut hash = DefaultHasher::new();
    key.hash(&mut hash);
    let id = hash.finish();
    ImageSource::Custom(Arc::new(move |window, cx| {
        window.use_keyed_state(("image-preview", id), cx, |_, cx| {
            let cache = cx.default_global::<PreviewCache>();
            if let Some((_, bytes, _)) = cache.idle.entries.remove(&key) {
                cache.idle.bytes -= bytes;
            }
            *cache.active.entry(key.clone()).or_default() += 1;
            cx.on_release(|key: &mut PreviewKey, cx| key.release(cx))
                .detach();
            key.clone()
        });
        window.use_asset::<PreviewKey>(&key, cx)
    }))
}

const MARKDOWN_PREVIEW_BOUNDS: (usize, usize) = (2560, 960);

fn markdown_image_source(uri: &SharedUri, workspace: Option<&Path>) -> ImageSource {
    let input = if is_data_url(uri.as_ref()) {
        Some(PreviewInput::Data(uri.clone()))
    } else {
        resolve_local_image_path(uri.as_ref(), workspace).map(|path| {
            PreviewInput::Paths(match path {
                LocalImagePath::Direct(path) => vec![path],
                LocalImagePath::Candidates(paths) => paths,
            })
        })
    };
    match input {
        Some(input) => preview_source(input, MARKDOWN_PREVIEW_BOUNDS),
        None => ImageSource::Custom(Arc::new(|_, _| {
            Some(Err(ImageCacheError::Asset("无效的图片地址".into())))
        })),
    }
}

fn fit_image_size(intrinsic: Size<Pixels>, max_width: Pixels, max_height: Pixels) -> Size<Pixels> {
    if intrinsic.width <= px(0.) || intrinsic.height <= px(0.) {
        return size(px(0.), px(0.));
    }
    let scale_w = if max_width > px(0.) && intrinsic.width > max_width {
        max_width / intrinsic.width
    } else {
        1.
    };
    let scale_h = if max_height > px(0.) && intrinsic.height > max_height {
        max_height / intrinsic.height
    } else {
        1.
    };
    let scale = scale_w.min(scale_h).min(1.);
    size(intrinsic.width * scale, intrinsic.height * scale)
}

#[derive(Clone)]
struct StandaloneImageData {
    url: SharedUri,
    alt: SharedString,
    title: Option<SharedString>,
    link: Option<SharedString>,
    offset: usize,
}

fn resolve_ast_image(
    node: &markdown_ast::Node,
    definitions: &HashMap<String, Link>,
) -> Option<(String, String, Option<String>)> {
    match node {
        markdown_ast::Node::Image(image) => {
            Some((image.url.clone(), image.alt.clone(), image.title.clone()))
        }
        markdown_ast::Node::ImageReference(reference) => {
            let def = definitions.get(&reference.identifier)?;
            Some((
                def.url.to_string(),
                reference.alt.clone(),
                def.title.as_ref().map(ToString::to_string),
            ))
        }
        _ => None,
    }
}

fn parse_standalone_image(
    node: &markdown_ast::Node,
    definitions: &HashMap<String, Link>,
    cx: &MarkdownParseContext<'_>,
) -> Option<MarkdownNode> {
    let markdown_ast::Node::Paragraph(paragraph) = node else {
        return None;
    };
    let [child] = paragraph.children.as_slice() else {
        return None;
    };
    let (url, alt, title, link) = match child {
        markdown_ast::Node::Image(_) | markdown_ast::Node::ImageReference(_) => {
            let (url, alt, title) = resolve_ast_image(child, definitions)?;
            (url, alt, title, None)
        }
        markdown_ast::Node::Link(link) => {
            let [inner] = link.children.as_slice() else {
                return None;
            };
            let (url, alt, title) = resolve_ast_image(inner, definitions)?;
            (url, alt, title, Some(link.url.clone()))
        }
        markdown_ast::Node::LinkReference(link_ref) => {
            let def = definitions.get(&link_ref.identifier)?;
            let [inner] = link_ref.children.as_slice() else {
                return None;
            };
            let (url, alt, title) = resolve_ast_image(inner, definitions)?;
            (url, alt, title, Some(def.url.to_string()))
        }
        _ => return None,
    };
    let source = cx.node_source(node).unwrap_or_default();
    let offset = cx.offset() + paragraph.position.as_ref().map_or(0, |pos| pos.start.offset);
    let data = StandaloneImageData {
        url: url.into(),
        alt: alt.into(),
        title: title.map(Into::into),
        link: link.map(Into::into),
        offset,
    };
    Some(
        MarkdownNode::new("standalone-image", data)
            .text("")
            .markdown(source),
    )
}

type ImageClickHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

struct SizedMarkdownImage {
    key: u64,
    source: ImageSource,
    alt: SharedString,
    title: Option<SharedString>,
    palette: Palette,
    on_click: Option<ImageClickHandler>,
}

enum SizedImageLayout {
    Loaded {
        intrinsic: Size<Pixels>,
        display_source: ImageSource,
    },
    Replacement(AnyElement),
}

enum SizedImagePaint {
    Loaded(AnyElement),
    Replacement(AnyElement),
}

impl SizedMarkdownImage {
    fn broken_element(&self) -> AnyElement {
        let color = self.palette.text_secondary;
        let alt = self.alt.clone();
        h_flex()
            .debug_selector(|| "markdown-broken-image".into())
            .h(px(21.))
            .max_w_full()
            .items_center()
            .gap(px(4.))
            .overflow_hidden()
            .text_size(px(13.))
            .text_color(color)
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| {
                        let side = bounds.size.width.min(bounds.size.height);
                        let stroke = (side / 12.).max(px(1.));
                        let inset = side * 0.125;
                        let at = |x: f32, y: f32| {
                            point(
                                bounds.origin.x + inset + (side - inset * 2.) * x,
                                bounds.origin.y + inset + (side - inset * 2.) * y,
                            )
                        };
                        let mut builder = PathBuilder::stroke(stroke);
                        builder.add_polygon(&[at(0., 0.), at(1., 0.), at(1., 1.), at(0., 1.)], true);
                        builder.add_polygon(
                            &[at(0.15, 0.75), at(0.38, 0.48), at(0.58, 0.7), at(0.85, 0.4)],
                            false,
                        );
                        builder.move_to(at(-0.1, -0.1));
                        builder.line_to(at(1.1, 1.1));
                        if let Ok(path) = builder.build() {
                            window.paint_path(path, color.opacity(0.85));
                        }
                    },
                )
                .flex_none()
                .size(px(14.)),
            )
            .when(!alt.is_empty(), |el| {
                el.child(div().min_w_0().truncate().child(alt))
            })
            .into_any_element()
    }

    fn pending_element(&self) -> AnyElement {
        div()
            .debug_selector(|| "markdown-image-loading".into())
            .size(px(16.))
            .rounded(px(3.))
            .bg(self.palette.soft_bg)
            .into_any_element()
    }

    fn loaded_element(&self, fitted: Size<Pixels>, display_source: ImageSource) -> AnyElement {
        let tip = self
            .title
            .clone()
            .filter(|text| !text.is_empty())
            .or_else(|| (!self.alt.is_empty()).then(|| self.alt.clone()));
        div()
            .id(("md-img", self.key))
            .debug_selector(|| "markdown-image".into())
            .w(fitted.width)
            .h(fitted.height)
            .rounded(RADIUS_CONTROL)
            .overflow_hidden()
            .when_some(self.on_click.clone(), |el, handler| {
                el.cursor_pointer()
                    .when_some(tip, |el, tip| {
                        el.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                    })
                    .on_click(move |event, window, cx| {
                        cx.stop_propagation();
                        handler(event, window, cx);
                    })
            })
            .child(
                img(display_source)
                    .id(("md-img-el", self.key))
                    .size_full()
                    .rounded(RADIUS_CONTROL)
                    .object_fit(ObjectFit::Contain),
            )
            .into_any_element()
    }
}

impl Element for SizedMarkdownImage {
    type RequestLayoutState = SizedImageLayout;
    type PrepaintState = SizedImagePaint;

    fn id(&self) -> Option<ElementId> {
        Some(("md-img-wrap", self.key).into())
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let ImageSource::Custom(load) = &self.source else {
            unreachable!("Markdown 图片统一使用受控加载器");
        };
        match load(window, cx) {
            None => {
                let mut el = self.pending_element();
                let id = el.request_layout(window, cx);
                (id, SizedImageLayout::Replacement(el))
            }
            Some(Err(_)) => {
                let mut el = self.broken_element();
                let id = el.request_layout(window, cx);
                (id, SizedImageLayout::Replacement(el))
            }
            Some(Ok(data)) => {
                // 复用已解码的 RenderImage（含多帧 GIF 全部帧），避免与 img() 私有缓存键重复解码。
                let display_source = ImageSource::Render(data);
                // 复用 Img 原生布局测量以使用 pub(crate) 的 render_size(0)（兼容 SVG 2x 光栅化缩放）。
                let mut probe = img(display_source.clone()).into_any_element();
                let intrinsic = probe.layout_as_root(AvailableSpace::min_size(), window, cx);
                if intrinsic.width <= px(0.) || intrinsic.height <= px(0.) {
                    let mut el = self.broken_element();
                    let id = el.request_layout(window, cx);
                    return (id, SizedImageLayout::Replacement(el));
                }
                let mut style = Style::default();
                style.max_size.width = Length::Definite(relative(1.));
                let layout_id = window.request_measured_layout(
                    style,
                    move |known, available, _, _| {
                        let max_width = known
                            .width
                            .or(match available.width {
                                AvailableSpace::Definite(width) => Some(width),
                                _ => None,
                            })
                            .unwrap_or(intrinsic.width);
                        fit_image_size(intrinsic, max_width, MARKDOWN_IMAGE_MAX_HEIGHT)
                    },
                );
                (
                    layout_id,
                    SizedImageLayout::Loaded {
                        intrinsic,
                        display_source,
                    },
                )
            }
        }
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        layout_state: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        match layout_state {
            SizedImageLayout::Loaded {
                intrinsic,
                display_source,
            } => {
                let fitted = fit_image_size(
                    *intrinsic,
                    bounds.size.width.max(px(0.)),
                    MARKDOWN_IMAGE_MAX_HEIGHT,
                );
                let mut el = self.loaded_element(fitted, display_source.clone());
                el.prepaint_as_root(
                    bounds.origin,
                    size(
                        AvailableSpace::Definite(fitted.width),
                        AvailableSpace::Definite(fitted.height),
                    ),
                    window,
                    cx,
                );
                SizedImagePaint::Loaded(el)
            }
            SizedImageLayout::Replacement(el) => {
                let mut el = std::mem::replace(el, div().into_any_element());
                el.prepaint(window, cx);
                SizedImagePaint::Replacement(el)
            }
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        match prepaint {
            SizedImagePaint::Loaded(el) | SizedImagePaint::Replacement(el) => {
                el.paint(window, cx);
            }
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum LinkTarget {
    External(Url),
    Local(PathBuf, Option<String>),
}

fn link_target(href: &str, workspace: Option<&Path>) -> Option<LinkTarget> {
    static POSITION: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r":([0-9]+)(?::([0-9]+))?$").expect("行列号语法有效"));
    if href.is_empty() || href.starts_with(['#', '?']) {
        return None;
    }
    let url = match Url::parse(href) {
        Ok(url) if matches!(url.scheme(), "http" | "https" | "mailto") => {
            return Some(LinkTarget::External(url));
        }
        Ok(url) if url.scheme() == "file" => url,
        Ok(_) if POSITION.is_match(href) && !href.contains("://") => {
            Url::from_directory_path(workspace?)
                .ok()?
                .join(&format!("./{href}"))
                .ok()?
        }
        Err(ParseError::RelativeUrlWithoutBase) if !href.starts_with("//") => {
            let base = if href.starts_with('/') {
                Path::new("/")
            } else {
                workspace?
            };
            Url::from_directory_path(base).ok()?.join(href).ok()?
        }
        _ => return None,
    };
    let path = url.to_file_path().ok()?;
    let anchor = url.fragment().map(str::to_owned);
    if path.exists() {
        return Some(LinkTarget::Local(path, anchor));
    }
    let path_text = path.to_str()?;
    let position = POSITION.captures(path_text)?;
    let path = PathBuf::from(&path_text[..position.get(0)?.start()]);
    let anchor = anchor.or_else(|| {
        Some(match position.get(2) {
            Some(column) => format!("L{}C{}", &position[1], column.as_str()),
            None => format!("L{}", &position[1]),
        })
    });
    path.exists().then_some(LinkTarget::Local(path, anchor))
}

pub(super) fn changed_file_target(path: &str, workspace: Option<&Path>) -> Option<PathBuf> {
    let raw = Path::new(path);
    let absolute = if raw.is_absolute() {
        Some(raw.to_path_buf())
    } else {
        workspace.map(|workspace| workspace.join(raw))
    };
    if let Some(path) = absolute.filter(|path| path.exists()) {
        return Some(path);
    }
    match link_target(path, workspace)? {
        LinkTarget::Local(path, _) => Some(path),
        LinkTarget::External(_) => None,
    }
}

impl TetherWindow {
    pub(super) fn open_conversation_file(
        &mut self,
        path: PathBuf,
        anchor: Option<String>,
        file_source: &FileSource,
        fallback: fn(&mut App, &Path),
        cx: &mut Context<Self>,
    ) {
        if let Some(worker) = &self.plugins.worker {
            let context = self.file_context(file_source);
            let command = self.view == super::View::Command;
            let owner = self.persistent_panel_owner().map(str::to_owned);
            let handled = worker.open_file(path.clone(), anchor, context, move |handler| {
                if !command || owner.as_deref().is_some_and(|id| id != handler) {
                    tether_plugins::FilePresentation::Inspector
                } else {
                    tether_plugins::FilePresentation::Panel
                }
            });
            cx.spawn(async move |_, cx| {
                if handled.await != Ok(true) {
                    cx.update(|cx| fallback(cx, &path));
                }
            })
            .detach();
        } else {
            fallback(cx, &path);
        }
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod render_cache_tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn cache_promotes_hits_and_evicts_by_count_and_bytes() {
        let mut cache = RenderCache::new(2, 6);
        cache.insert("a", 1, 2);
        cache.insert("b", 2, 3);
        assert_eq!(cache.get_mut("a"), Some(&mut 1));
        assert_eq!(cache.insert("c", 3, 2), vec![("b", 2)]);
        assert_eq!(cache.insert("d", 4, 5), vec![("a", 1), ("c", 3)]);
        assert!(cache.insert("large", 5, 7).is_empty());
        assert!(cache.get_mut("large").is_none());
        assert_eq!(cache.get_mut("d"), Some(&mut 4));
    }

    #[::core::prelude::v1::test]
    fn prepared_markdown_reuses_references_and_normalized_source() {
        let text = "[参考][ref]\n\n[ref]: https://example.com\n\n<agent-embed src=\"file:///test.html\"></agent-embed>";
        let (first, links, defs) = prepare_markdown(text);
        let (again, same_links, same_defs) = prepare_markdown(text);
        assert!(Arc::ptr_eq(&links, &same_links));
        assert!(Arc::ptr_eq(&defs, &same_defs));
        assert_eq!(first.as_ptr(), again.as_ptr());
        assert!(first.contains("~~~agent-embed"));
        assert_eq!(links["ref"].url.as_ref(), "https://example.com");
        assert_eq!(defs["ref"].url.as_ref(), "https://example.com");
    }
}
