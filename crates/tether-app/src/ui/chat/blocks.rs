use super::{
    message::{badge, changed_files, thinking_indicator, Message},
    process::{self, DisclosureState},
};
use crate::{
    state::{ConsoleState, SessionTimeline},
    ui::{
        markdown::{FileSource, RenderCache},
        palette::{RADIUS_CONTROL, RADIUS_MICRO},
        Palette, TetherWindow,
    },
};
use gpui_kit::{
    base::{h_flex, v_flex, SelectableText, TestTextExt},
    component::{label::Label, ActiveTheme},
    prelude::FluentBuilder as _,
    *,
};
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    path::Path,
    rc::Rc,
    time::{Duration, Instant},
};
use tether_core::{SessionEventKind, SessionStatus, ToolCallContent};
use tether_plugins::ui::{
    ChatContentFormat, ChatMessageBlock as Block, ChatMessageRole, ChatPlanPriority,
    ChatPlanStatus, Tone, TurnStreamPart,
};

fn plain_text(text: &str, user_bubble: bool, focus: Option<FocusHandle>) -> AnyElement {
    div()
        .id("message-plain-text")
        .when(focus.is_none(), |el| el.focusable())
        .role(Role::Label)
        .aria_value(text.to_owned())
        .when(user_bubble, |el| {
            el.debug_selector(|| "local-prompt-text".into())
        })
        .when_some(focus, |el, focus| {
            el.on_mouse_down(MouseButton::Left, move |_, window, cx| {
                focus.focus(window, cx)
            })
        })
        .child(SelectableText::new("local-prompt-text", text.to_owned()))
        .test_text(text.to_owned())
        .into_any_element()
}
fn quote(quote: &str, user_bubble: bool, palette: Palette) -> Div {
    div()
        .border_1()
        .border_color(palette.hairline)
        .rounded(RADIUS_MICRO)
        .bg(if user_bubble {
            palette.surface_bg
        } else {
            palette.inset_bg
        })
        .px_2()
        .py_1()
        .child(
            Label::new(quote.to_owned())
                .text_xs()
                .truncate()
                .text_color(palette.text_secondary),
        )
}
fn status(
    text: &str,
    tone: Tone,
    thinking: bool,
    has_body: bool,
    cx: &Context<TetherWindow>,
) -> AnyElement {
    let palette = Palette::current(cx);
    let color =
        super::super::plugin::tone_color(Some(tone.as_str()), cx).unwrap_or(palette.text_secondary);
    if thinking {
        thinking_indicator(text, color, cx)
            .debug_selector(|| "chat-message-thinking".into())
            .into_any_element()
    } else {
        Label::new(text.to_owned())
            .when(has_body, |label| label.mt_3())
            .text_sm()
            .text_color(color)
            .into_any_element()
    }
}

impl Message<'_> {
    pub(super) fn compose_blocks(
        &mut self,
        user_bubble: bool,
        compact: bool,
        cx: &Context<TetherWindow>,
    ) {
        if !self.blocks.is_empty() {
            return;
        }
        let palette = Palette::current(cx);
        let body = if self.collapsed {
            self.collapsed_preview
                .or(self.content)
                .filter(|text| !text.trim().is_empty())
                .map(|preview| {
                    div()
                        .id("message-preview")
                        .focusable()
                        .role(Role::Label)
                        .aria_value(preview.to_owned())
                        .w_full()
                        .min_w_0()
                        .line_clamp(self.preview_lines)
                        .text_ellipsis()
                        .child(SelectableText::new("message-preview", preview.to_owned()))
                        .test_text(preview.to_owned())
                        .into_any_element()
                })
        } else {
            self.content
                .filter(|text| !text.trim().is_empty())
                .map(|text| {
                    let markdown = self
                        .format
                        .map_or(self.role == ChatMessageRole::Assistant, |format| {
                            format == ChatContentFormat::Markdown
                        });
                    if markdown {
                        TetherWindow::markdown(self.id, text, self.workspace, &self.file_source, cx)
                            .into_any_element()
                    } else {
                        plain_text(text, user_bubble, self.text_focus.take())
                    }
                })
        };
        let show_images = !self.images.is_empty()
            && (!self.collapsed || (compact && self.role == ChatMessageRole::User));
        let show_files = !self.collapsed && !self.changed_files.is_empty();
        let has_body = self.quote.is_some()
            || (!self.collapsed && !self.processes.is_empty())
            || body.is_some()
            || show_images
            || show_files;
        let detail = self.status.or(self
            .streaming_placeholder
            .then_some(("正在思考…", Tone::Muted)));

        if let Some(label) = self.quote {
            self.blocks
                .push(quote(label, user_bubble, palette).into_any_element());
        }
        if !self.collapsed {
            self.blocks.append(&mut self.processes);
        }
        self.blocks.extend(body);
        if show_images {
            self.blocks.push(
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .children(std::mem::take(&mut self.images))
                    .into_any_element(),
            );
        }
        if show_files {
            self.blocks.push(
                changed_files(
                    self.changed_files,
                    self.workspace,
                    &self.file_source,
                    compact,
                    palette,
                    cx,
                )
                .into_any_element(),
            );
        }
        if let Some((text, tone)) = detail {
            self.blocks
                .push(status(text, tone, self.streaming_placeholder, has_body, cx));
        }
    }
}

pub(in crate::ui) fn source<'a>(
    console: &'a ConsoleState,
    id: &str,
) -> (Option<&'a SessionTimeline>, Option<&'a Path>, FileSource) {
    let Some(row) = console.sessions.iter().find(|r| r.session.id == id) else {
        return (None, None, FileSource::Unavailable);
    };
    let workspace = console
        .workspaces
        .iter()
        .find(|w| w.id == row.session.workspace_id)
        .map(|w| w.path.as_path());
    (
        Some(row),
        workspace,
        FileSource::Session(row.session.id.clone().into()),
    )
}

enum Part<'a> {
    Process(&'a [tether_core::SessionEvent], bool),
    Content(&'a str),
    Plan(&'a [tether_core::PlanEntry]),
    Files(&'a [String]),
    Status(&'a str, Tone),
}
pub(in crate::ui) struct Projection<'a> {
    workspace: Option<&'a Path>,
    file_source: FileSource,
    parts: Vec<Part<'a>>,
    pub(in crate::ui) live: bool,
}
impl<'a> Projection<'a> {
    pub(in crate::ui) fn new(
        console: &'a ConsoleState,
        id: &str,
        request: &str,
        segment: Option<usize>,
    ) -> Self {
        let (row, workspace, file_source) = source(console, id);
        let mut parts = Vec::new();
        let mut events = row.map_or(&[][..], SessionTimeline::events);
        let running = row.is_some_and(|r| r.session.status == SessionStatus::Running)
            && events.last().and_then(|e| e.request_id.as_deref()) == Some(request);
        let mut seen_request = false;
        let mut latest_segment = 0;
        let mut any_turn_content = false;
        let mut plan = None;
        while let Some((event, rest)) = events.split_first() {
            if event.request_id.as_deref() != Some(request) {
                events = rest;
                continue;
            }
            if seen_request && matches!(event.kind, SessionEventKind::Prompt { .. }) {
                latest_segment += 1;
            }
            seen_request = true;
            let selected = segment.is_none_or(|target| target == latest_segment);
            match &event.kind {
                SessionEventKind::AssistantDelta { text } if !text.trim().is_empty() => {
                    // 完成摘要属于整轮，即便正文在更早的段中也不能重复展示。
                    any_turn_content = true;
                    if selected {
                        parts.push(Part::Content(text));
                    }
                }
                _ if !selected => {}
                SessionEventKind::ThoughtDelta { .. } | SessionEventKind::ToolCall { .. } => {
                    let run = process::process_run(events).unwrap();
                    events = &events[run.events.len()..];
                    parts.push(Part::Process(run.events, running && events.is_empty()));
                    continue;
                }
                SessionEventKind::Plan { entries } => {
                    plan = (!entries.is_empty()).then_some((parts.len(), Part::Plan(entries)));
                }
                SessionEventKind::Completed {
                    summary,
                    changed_files,
                } => {
                    if !any_turn_content && !summary.trim().is_empty() {
                        parts.push(Part::Content(summary));
                    }
                    parts.push(Part::Files(changed_files));
                }
                SessionEventKind::Failed { message } => {
                    parts.push(Part::Status(message, Tone::Danger))
                }
                SessionEventKind::Cancelled => parts.push(Part::Status("已停止", Tone::Muted)),
                _ => {}
            }
            events = rest;
        }
        // 全量投影可能跨越多个计划，保留最后一份在事件流中的位置。
        if let Some((index, plan)) = plan {
            parts.insert(index, plan);
        }
        let live = running && segment.is_none_or(|target| target == latest_segment);
        if live {
            parts.push(Part::Status("生成中…", Tone::Muted));
        }
        Self {
            workspace,
            file_source,
            parts,
            live,
        }
    }

    pub(in crate::ui) fn changed_files(&self) -> &'a [String] {
        self.parts
            .iter()
            .rev()
            .find_map(|part| match part {
                Part::Files(files) => Some(*files),
                _ => None,
            })
            .unwrap_or_default()
    }

    pub(in crate::ui) fn render(
        &self,
        include: Option<&[TurnStreamPart]>,
        state: &DisclosureState<'_>,
        compact: bool,
        window: &mut Window,
        cx: &mut Context<TetherWindow>,
    ) -> Vec<AnyElement> {
        let wants = |kind| include.is_none_or(|list| list.contains(&kind));
        let palette = Palette::current(cx);
        self.parts
            .iter()
            .enumerate()
            .filter_map(|(index, part)| {
                Some(match part {
                    Part::Process(events, tail) if wants(TurnStreamPart::Process) => {
                        process::render_events(
                            process::ProcessRun { events },
                            self.live,
                            *tail,
                            &DisclosureState {
                                view: BlockView {
                                    workspace: self.workspace,
                                    file_source: &self.file_source,
                                    ..state.view
                                },
                                toggle: state.toggle.clone(),
                                ..*state
                            },
                            window,
                            cx,
                        )
                        .into_any_element()
                    }
                    Part::Plan(entries) if wants(TurnStreamPart::Plan) => div()
                        .id(("plan", index))
                        .child(plan(entries, palette))
                        .into_any_element(),
                    Part::Content(text) if wants(TurnStreamPart::Content) => {
                        TetherWindow::markdown(
                            &format!("{}{index}", state.scope),
                            text,
                            self.workspace,
                            &self.file_source,
                            cx,
                        )
                        .into_any_element()
                    }
                    Part::Files(files)
                        if !files.is_empty() && wants(TurnStreamPart::ChangedFiles) =>
                    {
                        changed_files(
                            files,
                            self.workspace,
                            &self.file_source,
                            compact,
                            palette,
                            cx,
                        )
                        .into_any_element()
                    }
                    Part::Status(text, tone) if wants(TurnStreamPart::Status) => {
                        status(text, *tone, self.live, false, cx)
                    }
                    _ => return None,
                })
            })
            .collect()
    }
}

pub(in crate::ui) fn scope(parent: &str, block: &Block, index: usize) -> String {
    let (kind, key) = block.kind_and_key();
    key.map_or_else(
        || format!("{parent}{kind}/{index}/"),
        |k| format!("{parent}{kind}/key/{}:{k}/", k.len()),
    )
}

const MAX_ROWS: usize = 300;
const DIFF_LIMIT: Duration = Duration::from_millis(12);
#[derive(Default)]
struct Preview {
    rows: Vec<(char, String)>,
    limited: bool,
}
const DIFF_CACHE_BYTES: usize = 4 << 20;
type DiffKey = (u64, [usize; 3]);
pub(in crate::ui) struct DiffCache(RenderCache<DiffKey, Rc<Preview>>);

impl Default for DiffCache {
    fn default() -> Self {
        Self(RenderCache::new(16, DIFF_CACHE_BYTES))
    }
}

fn parse_hunk_header(line: &str) -> Option<(usize, usize, usize, usize)> {
    let rest = line.strip_prefix("@@ -")?;
    let header_end = rest.find(" @@")?;
    let (old_part, new_part) = rest[..header_end].split_once(" +")?;
    let parse_range = |part: &str| -> Option<(usize, usize)> {
        let mut iter = part.split(',');
        let start = iter.next()?.parse::<usize>().ok()?;
        let count = match iter.next() {
            Some(c) => c.parse::<usize>().ok()?,
            None => 1,
        };
        Some((start, count))
    };
    let (old_start, old_count) = parse_range(old_part)?;
    let (new_start, new_count) = parse_range(new_part)?;
    Some((old_start, old_count, new_start, new_count))
}

fn format_unified_patch(patch: &str) -> Preview {
    let mut preview = Preview::default();
    let mut hunk: Option<(usize, usize, usize, usize)> = None;
    for line in patch.lines() {
        if preview.rows.len() >= MAX_ROWS {
            preview.limited = true;
            break;
        }
        if let Some(parsed) = parse_hunk_header(line) {
            hunk = Some(parsed);
            preview
                .rows
                .push((' ', format!("{:>4} {:>4} {line}", "", "")));
            continue;
        }
        let in_hunk = hunk.is_some_and(|(_, old_rem, _, new_rem)| old_rem > 0 || new_rem > 0);
        if !in_hunk
            && (line.starts_with("diff --git ")
                || line.starts_with("--- ")
                || line.starts_with("+++ "))
        {
            hunk = None;
            preview
                .rows
                .push((' ', format!("{:>4} {:>4} {line}", "", "")));
            continue;
        }
        if line.starts_with('\\') {
            preview
                .rows
                .push((' ', format!("{:>4} {:>4} {line}", "", "")));
            continue;
        }
        if in_hunk {
            let (old_line, old_rem, new_line, new_rem) = hunk.as_mut().unwrap();
            if line.starts_with('-') {
                let row = format!("{:>4} {:>4} {line}", *old_line, "");
                *old_line += 1;
                *old_rem = old_rem.saturating_sub(1);
                preview.rows.push(('-', row));
            } else if line.starts_with('+') {
                let row = format!("{:>4} {:>4} {line}", "", *new_line);
                *new_line += 1;
                *new_rem = new_rem.saturating_sub(1);
                preview.rows.push(('+', row));
            } else if line.starts_with(' ') || line.is_empty() {
                let row = format!("{:>4} {:>4} {line}", *old_line, *new_line);
                *old_line += 1;
                *new_line += 1;
                *old_rem = old_rem.saturating_sub(1);
                *new_rem = new_rem.saturating_sub(1);
                preview.rows.push((' ', row));
            } else {
                preview
                    .rows
                    .push((' ', format!("{:>4} {:>4} {line}", "", "")));
            }
        } else {
            let sign = match line.chars().next() {
                Some('+') => '+',
                Some('-') => '-',
                _ => ' ',
            };
            preview
                .rows
                .push((sign, format!("{:>4} {:>4} {line}", "", "")));
        }
    }
    preview
}

impl DiffCache {
    fn get(&mut self, old: &str, new: &str, patch: &str) -> Rc<Preview> {
        let mut hasher = DefaultHasher::new();
        (old, new, patch).hash(&mut hasher);
        let key = (hasher.finish(), [old.len(), new.len(), patch.len()]);
        if let Some(hit) = self.0.get_mut(&key) {
            return hit.clone();
        }
        let mut preview = if !patch.is_empty() {
            format_unified_patch(patch)
        } else {
            Preview::default()
        };
        if !patch.is_empty() {
        } else if old.lines().chain(new.lines()).take(2001).count() > 2000 {
            preview.limited = true;
        } else {
            let start = Instant::now();
            let diff = similar::TextDiff::configure()
                .timeout(DIFF_LIMIT)
                .diff_lines(old, new);
            for change in diff.iter_all_changes() {
                if preview.rows.len() >= MAX_ROWS || start.elapsed() >= DIFF_LIMIT {
                    preview.limited = true;
                    break;
                }
                let sign = match change.tag() {
                    similar::ChangeTag::Insert => '+',
                    similar::ChangeTag::Delete => '-',
                    similar::ChangeTag::Equal => ' ',
                };
                let number = |n: Option<usize>| n.map_or_else(String::new, |i| (i + 1).to_string());
                preview.rows.push((
                    sign,
                    format!(
                        "{:>4} {:>4} {sign} {}",
                        number(change.old_index()),
                        number(change.new_index()),
                        change.value().trim_end_matches(['\r', '\n'])
                    ),
                ));
            }
        }
        let bytes = size_of::<Preview>()
            + preview.rows.capacity() * size_of::<(char, String)>()
            + preview
                .rows
                .iter()
                .map(|(_, line)| line.capacity())
                .sum::<usize>();
        let preview = Rc::new(preview);
        self.0.insert(key, preview.clone(), bytes);
        preview
    }
}

fn large(text: &str) -> bool {
    text.len() > 4096 || text.lines().nth(24).is_some()
}

#[derive(Clone, Copy)]
pub(in crate::ui) struct BlockView<'a> {
    pub workspace: Option<&'a Path>,
    pub file_source: &'a FileSource,
    pub compact: bool,
    pub user: bool,
    pub thumbnails: &'a Rc<std::cell::RefCell<crate::attachments::ThumbnailCache>>,
    pub cache: &'a std::cell::RefCell<DiffCache>,
}

// 同时借用显式消息块和事件正文，折叠时不克隆 diff 或终端输出。
#[derive(Clone, Copy)]
pub(in crate::ui) enum BlockRef<'a> {
    Message(&'a Block),
    Tool(&'a ToolCallContent),
}

impl BlockView<'_> {
    pub(in crate::ui) fn render(
        &self,
        block: BlockRef<'_>,
        state: &DisclosureState<'_>,
        window: &mut Window,
        cx: &mut Context<TetherWindow>,
    ) -> Option<AnyElement> {
        let p = Palette::current(cx);
        use BlockRef::{Message as M, Tool as T};
        let mono = cx.theme().mono_font_family.clone();
        let files = |paths: &[String]| {
            changed_files(paths, self.workspace, self.file_source, self.compact, p, cx)
        };
        let folding = |kind: &'static str, title: String, collapsed: bool| {
            let open = (!collapsed) ^ (state.expanded)("body");
            let toggle = state.toggle.clone();
            let header = h_flex()
                .id("fold")
                .debug_selector(|| format!("block-fold:{kind}"))
                .cursor_pointer()
                .gap_2()
                .text_sm()
                .child(if open { "▾" } else { "▸" })
                .child(div().min_w_0().truncate().child(title))
                .on_click(move |_, _, cx| toggle("body", cx));
            (open, header)
        };
        let truncated = |size: Option<usize>| {
            Label::new(size.map_or_else(
                || "内容已截断".to_owned(),
                |n| format!("内容已截断 · 原始 {n} 字节"),
            ))
            .text_xs()
            .text_color(p.text_secondary)
        };
        let panel = || {
            v_flex()
                .min_w_0()
                .gap_1()
                .rounded(RADIUS_CONTROL)
                .p_2()
                .bg(p.inset_bg)
        };
        Some(match block {
            M(Block::Text { text, .. }) => plain_text(text, self.user, None),
            M(Block::Markdown { text, .. }) => {
                TetherWindow::markdown(state.scope, text, self.workspace, self.file_source, cx)
                    .into_any_element()
            }
            M(Block::Quote { label, .. }) => quote(label, self.user, p).into_any_element(),
            M(Block::Status {
                detail,
                tone,
                thinking,
                ..
            }) => status(
                detail,
                tone.unwrap_or(Tone::Muted),
                thinking.unwrap_or(false),
                false,
                cx,
            ),
            M(Block::ChangedFiles { files: paths, .. }) if !paths.is_empty() => {
                files(paths).into_any_element()
            }
            M(Block::Images { items, .. }) => {
                let images = items
                    .iter()
                    .enumerate()
                    .filter_map(|(index, image)| {
                        let path = if image.path.is_absolute() {
                            image.path.clone()
                        } else {
                            self.workspace?.join(&image.path)
                        };
                        Some(super::message::image_thumbnail(
                            self.thumbnails,
                            index,
                            &path,
                            image.alt.as_deref(),
                            self.file_source,
                            p,
                            cx,
                        ))
                    })
                    .collect::<Vec<_>>();
                if images.is_empty() {
                    return None;
                }
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .children(images)
                    .into_any_element()
            }
            M(Block::ProcessGroup { group, .. }) => {
                process::render_explicit(group, state, window, cx)?.into_any_element()
            }
            M(Block::Plan { entries, .. }) => div()
                .id(SharedString::from(format!("plan/{}", state.scope)))
                .child(plan(entries, p))
                .into_any_element(),
            M(Block::Terminal {
                output,
                truncated: cut,
                original_bytes,
                ..
            })
            | T(ToolCallContent::Terminal {
                output,
                truncated: cut,
                original_bytes,
                ..
            })
            | T(ToolCallContent::Text {
                text: output,
                truncated: cut,
                original_bytes,
            }) => {
                let (kind, command, exit_code, live, collapsed) = match block {
                    M(Block::Terminal {
                        command,
                        exit_code,
                        live,
                        collapsed,
                        ..
                    }) => (
                        "terminal",
                        command.as_deref(),
                        *exit_code,
                        live.unwrap_or(false),
                        *collapsed,
                    ),
                    T(ToolCallContent::Terminal {
                        command, exit_code, ..
                    }) => ("terminal", command.as_deref(), *exit_code, false, None),
                    _ => ("text", None, None, false, None),
                };
                let (open, header) = folding(
                    kind,
                    command.map_or_else(
                        || {
                            if kind == "text" {
                                "文本输出".into()
                            } else {
                                "终端输出".into()
                            }
                        },
                        |c| format!("$ {c}"),
                    ),
                    collapsed.unwrap_or_else(|| large(output)),
                );
                panel()
                    .child(
                        header
                            .font_family(mono.clone())
                            .children(exit_code.map(|code| {
                                badge(
                                    "exit",
                                    &format!("退出码 {code}"),
                                    if code == 0 {
                                        p.status_ok
                                    } else {
                                        p.status_error
                                    },
                                    false,
                                )
                            }))
                            .when(live, |h| h.child(badge("live", "运行中", p.accent, true))),
                    )
                    .when(open, |el| {
                        el.child(
                            div()
                                .font_family(mono)
                                .text_xs()
                                .child(SelectableText::new("output", output.clone())),
                        )
                    })
                    .when(cut.unwrap_or(false), |el| {
                        el.child(truncated(*original_bytes))
                    })
                    .into_any_element()
            }
            M(Block::Diff {
                path,
                old_text,
                new_text,
                patch,
                truncated: cut,
                original_bytes,
                ..
            })
            | T(ToolCallContent::Diff {
                path,
                old_text,
                new_text,
                patch,
                truncated: cut,
                original_bytes,
            }) => {
                let (summary, collapsed) = match block {
                    M(Block::Diff {
                        summary, collapsed, ..
                    }) => (summary.clone(), *collapsed),
                    _ => (None, None),
                };
                let old = old_text.as_deref().unwrap_or_default();
                let new = new_text.as_deref().unwrap_or_default();
                let patch = patch.as_deref().unwrap_or_default();
                let (open, header) = folding(
                    "diff",
                    summary.unwrap_or_else(|| "文件差异".into()),
                    collapsed.unwrap_or_else(|| large(old) || large(new) || large(patch)),
                );
                let mut el = panel()
                    .child(files(std::slice::from_ref(path)))
                    .child(header);
                if open {
                    let preview = self.cache.borrow_mut().get(old, new, patch);
                    el = el
                        .children(preview.rows.iter().map(|(sign, line)| {
                            let color = match sign {
                                '+' => p.status_ok,
                                '-' => p.status_error,
                                _ => p.text_body,
                            };
                            div()
                                .font_family(mono.clone())
                                .text_xs()
                                .text_color(color)
                                .when(matches!(sign, '+' | '-'), |el| el.bg(color.opacity(0.09)))
                                .test_text(line.clone())
                                .child(line.clone())
                        }))
                        .when(preview.limited, |el| {
                            el.child(Label::new("差异预览超出预算，已截断").text_xs())
                        });
                }
                el.when(cut.unwrap_or(false), |el| {
                    el.child(truncated(*original_bytes))
                })
                .into_any_element()
            }
            M(Block::Custom { .. } | Block::TurnStream { .. } | Block::ChangedFiles { .. }) => {
                return None
            }
        })
    }
}

pub(in crate::ui) fn plan(entries: &[tether_core::PlanEntry], p: Palette) -> AnyElement {
    let done = entries
        .iter()
        .filter(|e| e.status == ChatPlanStatus::Completed)
        .count();
    v_flex()
        .min_w_0()
        .gap_1()
        .rounded(RADIUS_CONTROL)
        .p_2()
        .bg(p.inset_bg)
        .child(
            Label::new(format!("计划 · {done}/{} 已完成", entries.len()))
                .id("plan-header")
                .text_sm(),
        )
        .children(entries.iter().enumerate().map(|(i, e)| {
            let (icon, color) = match e.status {
                ChatPlanStatus::Completed => ("✓", p.status_ok),
                ChatPlanStatus::InProgress => ("◉", p.accent),
                ChatPlanStatus::Pending => ("○", p.text_secondary),
            };
            h_flex()
                .id(("plan-entry", i))
                .gap_2()
                .child(div().text_color(color).child(icon))
                .child(
                    Label::new(e.content.clone())
                        .id(("plan-entry-label", i))
                        .flex_1()
                        .min_w_0(),
                )
                .children(e.priority.map(|level| {
                    badge(
                        ("priority", i),
                        match level {
                            ChatPlanPriority::Low => "低",
                            ChatPlanPriority::Medium => "中",
                            ChatPlanPriority::High => "高",
                        },
                        color,
                        false,
                    )
                }))
        }))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{large, scope, Block, ConsoleState, DiffCache, FileSource, Projection, MAX_ROWS};
    use serde_json::json;

    #[test]
    fn diff_cache_promotes_hits_and_rejects_oversized_previews() {
        use std::rc::Rc;
        let mut cache = DiffCache::default();
        let make = |c: char| c.to_string().repeat(super::DIFF_CACHE_BYTES / 3);
        let first = cache.get("", "", &make('a'));
        let second = cache.get("", "", &make('b'));
        assert!(Rc::ptr_eq(&first, &cache.get("", "", &make('a'))));
        let _ = cache.get("", "", &make('c'));
        assert!(Rc::ptr_eq(&first, &cache.get("", "", &make('a'))));
        assert!(!Rc::ptr_eq(&second, &cache.get("", "", &make('b'))));
        let before = cache.0.bytes;
        let large = cache.get("", "", &"x".repeat(super::DIFF_CACHE_BYTES));
        assert_eq!(large.rows.len(), 1);
        assert_eq!(cache.0.bytes, before);
        assert!(before <= super::DIFF_CACHE_BYTES);
    }

    #[test]
    fn diff_is_lazy_bounded_and_preserves_line_numbers() {
        let mut cache = DiffCache::default();
        let long = "重复行\n".repeat(2100);
        assert!(large(&long));
        assert!(cache.get("", &long, "").limited);
        let patch = cache.get("", "", &long);
        assert!(patch.limited);
        assert_eq!(patch.rows.len(), MAX_ROWS);
        let lines = &cache.get("甲\n乙", "甲\n丙", "").rows;
        assert_eq!(lines[1], ('-', "   2      - 乙".to_owned()));
        assert_eq!(lines[2], ('+', "        2 + 丙".to_owned()));
    }

    #[test]
    fn unified_diff_patch_uses_real_hunk_line_numbers_and_skips_fake_numbers() {
        let mut cache = DiffCache::default();
        let patch = "\
diff --git a/demo.rs b/demo.rs
--- a/demo.rs
+++ b/demo.rs
@@ -47,2 +47,2 @@
 fn demo() {
-const limit = 12;
+const limit = 64;
\\ No newline at end of file
@@ -100,1 +100,2 @@
-old
+new1
+new2";
        let rows = &cache.get("", "", patch).rows;
        assert_eq!(rows[0], (' ', "          diff --git a/demo.rs b/demo.rs".to_owned()));
        assert_eq!(rows[1], (' ', "          --- a/demo.rs".to_owned()));
        assert_eq!(rows[2], (' ', "          +++ b/demo.rs".to_owned()));
        assert_eq!(rows[3], (' ', "          @@ -47,2 +47,2 @@".to_owned()));
        assert_eq!(rows[4], (' ', "  47   47  fn demo() {".to_owned()));
        assert_eq!(rows[5], ('-', "  48      -const limit = 12;".to_owned()));
        assert_eq!(rows[6], ('+', "       48 +const limit = 64;".to_owned()));
        assert_eq!(rows[7], (' ', "          \\ No newline at end of file".to_owned()));
        assert_eq!(rows[8], (' ', "          @@ -100,1 +100,2 @@".to_owned()));
        assert_eq!(rows[9], ('-', " 100      -old".to_owned()));
        assert_eq!(rows[10], ('+', "      100 +new1".to_owned()));
        assert_eq!(rows[11], ('+', "      101 +new2".to_owned()));

        let non_hunk = "- let x = 0;\n+ let x = 1;\n  unchanged";
        let plain_rows = &cache.get("", "", non_hunk).rows;
        assert_eq!(plain_rows[0], ('-', "          - let x = 0;".to_owned()));
        assert_eq!(plain_rows[1], ('+', "          + let x = 1;".to_owned()));
        assert_eq!(plain_rows[2], (' ', "            unchanged".to_owned()));
    }

    #[test]
    fn unified_diff_hunk_body_preserves_triple_dash_and_plus_content_lines() {
        let mut cache = DiffCache::default();
        let patch = "\
@@ -1,2 +1,2 @@
--- 旧说明
-SELECT 1;
+++ 新说明
+SELECT 2;";
        let rows = &cache.get("", "", patch).rows;
        assert_eq!(rows[0], (' ', "          @@ -1,2 +1,2 @@".to_owned()));
        assert_eq!(rows[1], ('-', "   1      --- 旧说明".to_owned()));
        assert_eq!(rows[2], ('-', "   2      -SELECT 1;".to_owned()));
        assert_eq!(rows[3], ('+', "        1 +++ 新说明".to_owned()));
        assert_eq!(rows[4], ('+', "        2 +SELECT 2;".to_owned()));
    }

    #[gpui_kit::test]
    fn multiple_plans_with_multiple_entries_render_without_duplicate_a11y_ids(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use super::plan;
        use crate::ui::Palette;
        use gpui_kit::{
            base::v_flex, div, px, size, InteractiveElement, IntoElement, ParentElement, Render,
            Styled, VisualTestContext,
        };
        use tether_core::{PlanEntry, PlanPriority, PlanStatus};

        struct MultiPlanView(Vec<Vec<PlanEntry>>);
        impl Render for MultiPlanView {
            fn render(
                &mut self,
                _: &mut gpui_kit::Window,
                cx: &mut gpui_kit::Context<Self>,
            ) -> impl IntoElement {
                let p = Palette::current(cx);
                v_flex().gap_2().children(self.0.iter().enumerate().map(|(i, entries)| {
                    div().id(("plan-block", i)).child(plan(entries, p))
                }))
            }
        }

        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_reduce_motion(true);
        });
        let entries = vec![
            PlanEntry {
                content: "读取配置".into(),
                status: PlanStatus::Completed,
                priority: Some(PlanPriority::Low),
            },
            PlanEntry {
                content: "调整渲染逻辑".into(),
                status: PlanStatus::InProgress,
                priority: Some(PlanPriority::Medium),
            },
            PlanEntry {
                content: "验证输出".into(),
                status: PlanStatus::Pending,
                priority: Some(PlanPriority::High),
            },
        ];
        let handle = cx.open_window(size(px(640.), px(480.)), |_, _| {
            MultiPlanView(vec![entries.clone(), entries])
        });
        let mut visual = VisualTestContext::from_window(handle.into(), cx);
        visual.update(|window, cx| window.draw(cx).clear(cx));
    }

    #[test]
    fn keyed_blocks_survive_insertions_without_sharing_disclosures() {
        let terminal: Block =
            serde_json::from_value(json!({"kind":"terminal","key":"log","output":"构建"})).unwrap();
        let other: Block =
            serde_json::from_value(json!({"kind":"terminal","key":"second","output":"构建"}))
                .unwrap();
        let custom: Block = serde_json::from_value(
            json!({"kind":"custom","node":{"kind":"text","value":"标签","key":"badge"}}),
        )
        .unwrap();
        let a = scope("plugin/group/main/m1/", &terminal, 0);
        assert_eq!(a, scope("plugin/group/main/m1/", &terminal, 3));
        assert_ne!(a, scope("plugin/group/main/m1/", &other, 0));
        assert_ne!(a, scope("plugin/group/modal/m1/", &terminal, 0));
        assert_eq!(scope("m/", &custom, 0), scope("m/", &custom, 1));
    }

    #[test]
    fn steer_segments_preserve_plans_and_tool_origins_live_and_on_replay() {
        use super::Part;
        use tether_core::{
            AccessMode, RuntimeEvent, SessionEvent, SessionEventKind as Kind, SessionOrigin,
            SessionStatus, SqliteStore, TetherRuntime,
        };

        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("events.sqlite");
        let rt = TetherRuntime::with_default_runners(SqliteStore::open(&db).unwrap()).unwrap();
        let ws = rt.add_workspace(dir.path(), AccessMode::ReadOnly).unwrap();
        let session = rt
            .create_session(&ws.id, "codex", SessionOrigin::Local, "测试", None, None)
            .unwrap();
        let id = &session.id;
        let store = SqliteStore::open(&db).unwrap();
        let mut live = ConsoleState::load(&rt).unwrap();
        live.select(&rt, id).unwrap();
        live.active_mut().unwrap().session.status = SessionStatus::Running;
        let mut sequence = 0;
        let mut append = |console: &mut ConsoleState, request: &str, kind: Kind| {
            sequence += 1;
            let event = SessionEvent {
                id: sequence.to_string(),
                session_id: id.clone(),
                request_id: Some(request.into()),
                timestamp_ms: sequence,
                kind,
            };
            store.append_event(&event).unwrap();
            console
                .apply_event(&rt, RuntimeEvent::SessionEventAppended(event), true)
                .unwrap();
        };
        let prompt = || Kind::Prompt {
            sender: "user".into(),
            text: "继续".into(),
            images: vec![],
        };
        let plan = |content: &str| {
            serde_json::from_value(json!({
                "type":"plan","entries":[{"content":content,"status":"pending"}]
            }))
            .unwrap()
        };
        let tool = |call_id: Option<&str>, ok: Option<bool>| {
            serde_json::from_value(json!({
                "type":"tool_call","tool_name":"sh","summary":"检查","call_id":call_id,"ok":ok
            }))
            .unwrap()
        };
        let completed = || Kind::Completed {
            summary: "摘要".into(),
            changed_files: vec!["a.rs".into()],
        };

        append(&mut live, "r", prompt());
        append(&mut live, "r", plan("初稿"));
        append(&mut live, "other", prompt());
        assert!(!Projection::new(&live, id, "r", Some(0)).live);
        append(&mut live, "r", plan("第一段"));
        append(
            &mut live,
            "r",
            Kind::AssistantDelta {
                text: "正文".into(),
            },
        );
        append(&mut live, "r", tool(Some("a"), None));
        append(&mut live, "r", tool(None, None));
        let first = Projection::new(&live, id, "r", Some(0));
        assert!(first.live);
        assert!(matches!(
            first.parts.as_slice(),
            [
                Part::Plan(_),
                Part::Content("正文"),
                Part::Process(_, true),
                Part::Status(..)
            ]
        ));

        for target in 1..=3 {
            append(&mut live, "r", prompt());
            assert!(!Projection::new(&live, id, "r", Some(target - 1)).live);
            assert!(Projection::new(&live, id, "r", Some(target)).live);
            assert!(!Projection::new(&live, id, "r", Some(target + 1)).live);
        }
        append(&mut live, "r", tool(Some("a"), Some(true)));
        append(&mut live, "r", tool(None, Some(false)));
        append(&mut live, "r", plan("新计划"));
        let whole = Projection::new(&live, id, "r", None);
        assert!(whole.live);
        assert!(matches!(whole.parts.as_slice(),
            [Part::Content("正文"), Part::Process(_, false), Part::Plan([entry]), Part::Status(..)]
            if entry.content == "新计划"));
        append(&mut live, "r", Kind::Plan { entries: vec![] });
        append(&mut live, "r", tool(Some("b"), Some(true)));
        append(&mut live, "r", completed());

        // 缺少首条 Prompt 的轮次也从段 0 开始，空白增量不抑制摘要。
        append(
            &mut live,
            "late",
            Kind::ThoughtDelta {
                text: "思考".into(),
            },
        );
        append(&mut live, "late", prompt());
        append(&mut live, "late", Kind::AssistantDelta { text: " ".into() });
        append(&mut live, "late", completed());
        live.active_mut().unwrap().session.status = SessionStatus::Completed;

        let mut replay = ConsoleState::load(&rt).unwrap();
        replay.select(&rt, id).unwrap();
        assert_eq!(
            live.active().unwrap().events(),
            replay.active().unwrap().events()
        );
        for console in [&live, &replay] {
            let first = Projection::new(console, id, "r", Some(0));
            let [Part::Plan([entry]), Part::Content("正文"), Part::Process(tools, false)] =
                first.parts.as_slice()
            else {
                panic!("首段应保留独立计划、正文和跨段完成的工具");
            };
            assert_eq!(entry.content, "第一段");
            assert_eq!(tools.len(), 2);
            assert!(matches!(
                tools[0].kind,
                Kind::ToolCall { ok: Some(true), .. }
            ));
            assert!(matches!(
                tools[1].kind,
                Kind::ToolCall {
                    ok: Some(false),
                    ..
                }
            ));
            for segment in [1, 2, 4] {
                assert!(Projection::new(console, id, "r", Some(segment))
                    .parts
                    .is_empty());
            }
            let last = Projection::new(console, id, "r", Some(3));
            assert_eq!(last.changed_files(), ["a.rs"]);
            assert!(matches!(
                last.parts.as_slice(),
                [Part::Process([_], false), Part::Files(_)]
            ));
            assert!(matches!(
                Projection::new(console, id, "r", None).parts.as_slice(),
                [
                    Part::Content("正文"),
                    Part::Process(_, false),
                    Part::Process(_, false),
                    Part::Files(_)
                ]
            ));
            assert!(matches!(
                Projection::new(console, id, "late", Some(0))
                    .parts
                    .as_slice(),
                [Part::Process(_, false)]
            ));
            assert!(matches!(
                Projection::new(console, id, "late", Some(1))
                    .parts
                    .as_slice(),
                [Part::Content("摘要"), Part::Files(_)]
            ));
        }
    }

    #[test]
    fn projected_files_bind_to_each_session_without_focus_fallback() {
        use tether_core::{AccessMode, SessionOrigin, SqliteStore, TetherRuntime};
        let rt =
            TetherRuntime::with_default_runners(SqliteStore::open_in_memory().unwrap()).unwrap();
        let dirs = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
        let sessions = dirs.each_ref().map(|dir| {
            let ws = rt.add_workspace(dir.path(), AccessMode::ReadOnly).unwrap();
            rt.create_session(&ws.id, "codex", SessionOrigin::Local, "会话", None, None)
                .unwrap()
        });
        let mut console = ConsoleState::load(&rt).unwrap();
        console.select(&rt, &sessions[0].id).unwrap();
        for (session, dir) in sessions.iter().zip(&dirs) {
            let turn = Projection::new(&console, &session.id, "request", None);
            assert_eq!(
                turn.workspace,
                Some(dir.path().canonicalize().unwrap().as_path())
            );
            assert!(matches!(turn.file_source,FileSource::Session(id) if id.as_ref()==session.id));
        }
        let missing = Projection::new(&console, "deleted", "request", None);
        assert!(
            missing.workspace.is_none() && matches!(missing.file_source, FileSource::Unavailable)
        );
    }
}
