//! 声明式 Diff 编辑器。占位行只参与布局，不进入编辑、复制和保存的文本。
use std::{
    ops::Range,
    path::Path,
    rc::Rc,
    time::{Duration, Instant},
};

use gpui_kit::{
    base::h_flex,
    component::input::{
        Editor, EditorState, GutterDecoration, GutterDecorationCollection, InputEvent,
        LineDecoration, LineDecorationCollection, LineDecorationProvider, RangeDecoration,
        RangeDecorationCollection, RangeDecorationStyle, Spacer, SpacerProvider,
    },
    prelude::FluentBuilder as _,
    *,
};
use serde_json::{json, Value};
use similar::{ChangeTag, DiffTag, TextDiff};
use tether_plugins::{ui::DiffCommand, DiffEditor, DiffEditorMode, DiffEditorSyncMode};

use super::palette::Palette;

actions!(tether, [SaveDiff, NextHunk, PrevHunk]);

#[derive(Clone, Copy, serde::Serialize)]
#[serde(rename_all = "snake_case")]
enum ChangeReason {
    Dirty,
    Cursor,
    SaveAck,
    Hunk,
}

pub(super) struct DiffAction {
    pub id: String,
    pub payload: Value,
}

#[derive(Default)]
struct Marks {
    lines: Vec<usize>,
    words: Vec<Range<usize>>,
    bars: Vec<Range<usize>>,
}

#[derive(Default)]
struct Changes {
    hunks: Vec<Hunk>,
    sides: [Marks; 2],
    deletions: Vec<usize>,
    pairs: Vec<[Option<usize>; 2]>,
}

struct Hunk {
    original: usize,
    modified: usize,
    offset: usize,
    deletion: bool,
}

impl Changes {
    fn between(original: &str, modified: &str) -> Self {
        // 行级和词级共用一次后台计算预算，大块替换只标记整行。
        let deadline = Instant::now() + Duration::from_millis(80);
        let mut config = TextDiff::configure();
        config.deadline(deadline);
        let diff = config.diff_lines(original, modified);
        let inline = diff
            .ops()
            .iter()
            .filter(|op| op.tag() != DiffTag::Equal)
            .map(|op| op.old_range().len().max(op.new_range().len()))
            .sum::<usize>()
            <= 512;
        let lines = [diff.old_slices(), diff.new_slices()];
        let mut changes = Self::default();
        let mut offsets = [0, 0];
        let mut in_hunk = false;
        for op in diff.ops() {
            let ranges = [op.old_range(), op.new_range()];
            let starts = offsets;
            let changed = op.tag() != DiffTag::Equal;
            // 相邻非 Equal 操作属于同一块。删除的右侧锚点是下一行，允许等于 EOF。
            if changed && !in_hunk {
                changes.hunks.push(Hunk {
                    original: ranges[0].start,
                    modified: ranges[1].start,
                    offset: offsets[1],
                    deletion: ranges[1].is_empty(),
                });
            } else if changed && !ranges[1].is_empty() {
                changes.hunks.last_mut().unwrap().deletion = false;
            }
            in_hunk = changed;
            for i in 0..ranges[0].len().max(ranges[1].len()) {
                let pair = ranges.each_ref().map(|range| range.clone().nth(i));
                changes.pairs.push(pair);
                if changed && i == ranges[1].len() {
                    changes.deletions.push(offsets[1]);
                }
                if inline && changed && Instant::now() < deadline {
                    if let [Some(a), Some(b)] = pair {
                        let words = config.diff_unicode_words(
                            lines[0][a].trim_end_matches(['\r', '\n']),
                            lines[1][b].trim_end_matches(['\r', '\n']),
                        );
                        let mut at = offsets;
                        for word in words.iter_all_changes() {
                            let len = word.value().len();
                            let side = match word.tag() {
                                ChangeTag::Equal => {
                                    at[0] += len;
                                    at[1] += len;
                                    continue;
                                }
                                ChangeTag::Insert => 1,
                                ChangeTag::Delete => 0,
                            };
                            changes.sides[side].words.push(at[side]..at[side] + len);
                            at[side] += len;
                        }
                    }
                }
                for (side, row) in pair.into_iter().enumerate() {
                    if let Some(row) = row {
                        offsets[side] += lines[side][row].len();
                        if changed {
                            changes.sides[side].lines.push(row);
                        }
                    }
                }
            }
            if changed {
                for (side, marks) in changes.sides.iter_mut().enumerate() {
                    if offsets[side] > starts[side] {
                        marks.bars.push(starts[side]..offsets[side]);
                    }
                }
            }
        }
        changes
    }
}

struct Bands {
    changes: Rc<Changes>,
    side: usize,
    background: Hsla,
}

impl LineDecorationProvider for Bands {
    fn line_decorations(&self, rows: Range<usize>, _: &App) -> Vec<LineDecoration> {
        let marked = &self.changes.sides[self.side].lines;
        let start = marked.partition_point(|row| *row < rows.start);
        marked[start..]
            .iter()
            .take_while(|row| **row < rows.end)
            .map(|&row| LineDecoration::new(row).with_background(self.background))
            .collect()
    }
}

struct Alignment {
    editors: [WeakEntity<EditorState>; 2],
    changes: Rc<Changes>,
    side: usize,
    wrap: bool,
}

impl SpacerProvider for Alignment {
    fn spacers(&self, lines: Range<usize>, cx: &App) -> Vec<Spacer> {
        let [Some(left), Some(right)] = self.editors.each_ref().map(WeakEntity::upgrade) else {
            return vec![];
        };
        let maps = [left.read(cx).display_map(), right.read(cx).display_map()];
        let mut spaces = Vec::new();
        let mut next = 0;
        let mut gap = 0;
        let color = Palette::current(cx).text_secondary.opacity(0.07);
        for pair in &self.changes.pairs {
            if let Some(line) = pair[self.side] {
                if gap > 0 && lines.contains(&line) {
                    spaces.push(Spacer::above(line, gap).with_background(color));
                }
                gap = 0;
                next = line + 1;
            }
            let height = |side: usize| {
                pair[side].map_or(0, |row| {
                    if self.wrap && row < maps[side].buffer_line_count() {
                        maps[side]
                            .visible_wrap_row_count_for_buffer_line(row)
                            .max(1)
                    } else {
                        1
                    }
                })
            };
            gap += height(1 - self.side).saturating_sub(height(self.side));
        }
        if gap > 0 {
            if lines.contains(&next) {
                spaces.push(Spacer::above(next, gap).with_background(color));
            } else if next > 0 && lines.contains(&(next - 1)) {
                spaces.push(Spacer::below(next - 1, gap).with_background(color));
            }
        }
        spaces
    }
}

struct Pane {
    state: Entity<EditorState>,
    lines: LineDecorationCollection,
    bars: GutterDecorationCollection,
    words: RangeDecorationCollection,
    scroll_y: f64,
}

pub(super) struct DiffView {
    spec: DiffEditor,
    panes: [Pane; 2],
    dirty: bool,
    position: (u32, u32),
    hunk: Option<usize>,
    width: Pixels,
    dark: bool,
    saved_baseline: String,
    generation: u64,
    calculation: Option<Task<()>>,
    changes: Rc<Changes>,
    #[cfg(test)]
    original_cmp_count: usize,
    #[cfg(test)]
    split_defer_count: usize,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<DiffAction> for DiffView {}

fn language(spec: &DiffEditor) -> String {
    if let Some(name) = &spec.language {
        return name.clone();
    }
    let path = Path::new(&spec.path);
    let extension = path
        .extension()
        .or_else(|| path.file_name())
        .and_then(|name| name.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    match extension.as_str() {
        "rs" => "rust",
        "js" | "mjs" | "cjs" | "jsx" => "javascript",
        "ts" | "mts" | "cts" => "typescript",
        "py" => "python",
        "rb" => "ruby",
        "sh" | "zsh" => "bash",
        "md" | "mdx" => "markdown",
        "yml" => "yaml",
        "h" => "c",
        "cc" | "hpp" | "cxx" => "cpp",
        "cs" => "csharp",
        "kt" => "kotlin",
        "htm" => "html",
        "txt" => "text",
        _ => return extension,
    }
    .to_owned()
}

impl DiffView {
    pub(super) fn new(spec: &DiffEditor, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let language = language(spec);
        let changes = Rc::new(Changes::default());
        let panes = [0, 1].map(|side| {
            let value = [&spec.original, &spec.modified][side];
            let state = cx.new(|cx| {
                EditorState::new(window, cx)
                    .language(language.clone())
                    .line_number(true)
                    .folding(false)
                    .soft_wrap(spec.soft_wrap)
                    .scroll_bounce(false)
                    .gutter_decorations_width(px(3.))
                    .default_value(value.clone())
            });
            let (lines, bars, words) = state.update(cx, |state, cx| {
                (
                    state.create_line_decorations_collection(
                        Rc::new(Bands {
                            changes: changes.clone(),
                            side,
                            background: transparent_black(),
                        }),
                        cx,
                    ),
                    state.create_gutter_decorations_collection(vec![], cx),
                    state.create_range_decorations_collection(vec![], cx),
                )
            });
            Pane {
                state,
                lines,
                bars,
                words,
                scroll_y: 0.,
            }
        });
        let mut subscriptions =
            vec![
                cx.subscribe(&panes[1].state, |view, _, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change) {
                        view.report(None, cx);
                        view.recompute(Duration::from_millis(100), cx);
                    }
                }),
            ];
        for (side, pane) in panes.iter().enumerate() {
            subscriptions.push(cx.observe(&pane.state, move |view, _, cx| {
                view.sync_scroll(side, cx);
                if side == 1 && (view.spec.change_action_id.is_some() || view.hunk.is_some()) {
                    let position = view.panes[1].state.read(cx).cursor_position();
                    if view.position != (position.line + 1, position.character + 1) {
                        view.report(None, cx);
                    }
                }
            }));
        }
        let mut view = Self {
            spec: spec.clone(),
            panes,
            dirty: false,
            position: (1, 1),
            hunk: None,
            width: px(0.),
            dark: Palette::current(cx).is_dark,
            saved_baseline: spec.modified.clone(),
            generation: 0,
            calculation: None,
            changes,
            #[cfg(test)]
            original_cmp_count: 0,
            #[cfg(test)]
            split_defer_count: 0,
            _subscriptions: subscriptions,
        };
        view.recompute(Duration::ZERO, cx);
        view
    }

    pub(super) fn has_focus(&self, window: &Window, cx: &App) -> bool {
        self.panes
            .iter()
            .any(|pane| pane.state.read(cx).focus_handle(cx).is_focused(window))
    }

    pub(super) fn value(&self, cx: &App) -> SharedString {
        self.panes[1].state.read(cx).value()
    }

    pub(super) fn command(
        &mut self,
        command: DiffCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.spec.read_only && matches!(command, DiffCommand::Save | DiffCommand::Discard) {
            return;
        }
        match command {
            DiffCommand::Save => {
                if let Some(id) = &self.spec.save_action_id {
                    self.dispatch(id, None, cx);
                }
            }
            DiffCommand::Discard => {
                self.panes[1].state.update(cx, |state, cx| {
                    state.set_value(self.saved_baseline.clone(), window, cx)
                });
                self.report(Some(ChangeReason::Dirty), cx);
                self.recompute(Duration::ZERO, cx);
            }
            DiffCommand::NextHunk | DiffCommand::PrevHunk => {
                let hunks = &self.changes.hunks;
                let count = hunks.len();
                if count == 0 || self.calculation.is_some() {
                    return;
                }
                let line = self.panes[1].state.read(cx).cursor_position().line as usize;
                let index = if command == DiffCommand::NextHunk {
                    self.hunk
                        .map_or_else(|| hunks.partition_point(|h| h.modified < line), |i| i + 1)
                        % count
                } else {
                    let end = self
                        .hunk
                        .unwrap_or_else(|| hunks.partition_point(|h| h.modified <= line));
                    end.checked_sub(1).unwrap_or(count - 1)
                };
                let hunk = &hunks[index];
                // 双栏的删除行在左侧有真实行，右侧可能有多行占位或软换行。
                let original = self.deleted() || (self.split() && hunk.deletion);
                if original {
                    // 上报和切回单栏都沿用工作副本的位置。删除块定位到删除边界。
                    self.panes[1].state.update(cx, |state, cx| {
                        state.set_selected_range(hunk.offset..hunk.offset, cx)
                    });
                }
                let side = usize::from(!original);
                let row = if original {
                    hunk.original
                } else {
                    hunk.modified
                };
                let y = self.panes[side].state.update(cx, |state, cx| {
                    let map = state.display_map();
                    let row = row.min(map.buffer_line_count().saturating_sub(1));
                    let display = map.buffer_line_to_display_row(row);
                    let mut position = state.cursor_position();
                    position.line = row as u32;
                    position.character = 0;
                    state.set_cursor_position(position, window, cx);
                    let height = f64::from(f32::from(state.line_height()?));
                    let viewport = f64::from(f32::from(state.input_bounds().size.height));
                    let y = (viewport * 0.5 - (display as f64 + 0.5) * height).min(0.);
                    state.set_scroll_y_f64(y, cx);
                    Some(y)
                });
                if self.split() {
                    if let Some(y) = y {
                        self.panes[1 - side]
                            .state
                            .update(cx, |state, cx| state.set_scroll_y_f64(y, cx));
                    }
                }
                self.hunk = Some(index);
                self.report(Some(ChangeReason::Hunk), cx);
            }
        }
    }

    fn report(&mut self, reason: Option<ChangeReason>, cx: &mut Context<Self>) {
        let editor = self.panes[1].state.read(cx);
        // 计算完成与跳转只更新导航状态，不参与保存确认或重新比较全文。
        let dirty = if matches!(reason, Some(ChangeReason::Hunk)) {
            self.dirty
        } else {
            editor.text() != &self.saved_baseline
        };
        let cursor = editor.cursor_position();
        let position = (cursor.line + 1, cursor.character + 1);
        let reason = match reason {
            Some(reason) => reason,
            None if dirty != self.dirty => ChangeReason::Dirty,
            None if self.position != position => ChangeReason::Cursor,
            None => return,
        };
        if matches!(reason, ChangeReason::Dirty | ChangeReason::Cursor) {
            self.hunk = None;
        }
        self.position = position;
        self.dirty = dirty;
        if let Some(id) = &self.spec.change_action_id {
            self.dispatch(id, Some(reason), cx);
        }
    }

    fn recompute(&mut self, delay: Duration, cx: &mut Context<Self>) {
        self.hunk = None;
        self.generation += 1;
        let generation = self.generation;
        // Rope 快照可共享底层文本，转字符串、分行与比对都留给后台。
        let [before, after] = self
            .panes
            .each_ref()
            .map(|pane| pane.state.read(cx).text().clone());
        let executor = cx.background_executor().clone();
        let timer = (!delay.is_zero()).then(|| executor.timer(delay));
        self.calculation = Some(cx.spawn(async move |view, cx| {
            if let Some(timer) = timer {
                timer.await;
            }
            let changes = executor
                .spawn(async move { Changes::between(&before.to_string(), &after.to_string()) })
                .await;
            let _ = view.update(cx, |view, cx| {
                if view.generation == generation {
                    view.calculation = None;
                    view.changes = Rc::new(changes);
                    view.decorate(cx);
                    view.report(Some(ChangeReason::Hunk), cx);
                }
            });
        }));
    }

    fn sync_scroll(&mut self, side: usize, cx: &mut Context<Self>) {
        let y = self.panes[side].state.read(cx).scroll_y_f64();
        if self.panes[side].scroll_y == y {
            return;
        }
        self.panes[side].scroll_y = y;
        let peer = &self.panes[1 - side].state;
        if self.split() && peer.read(cx).scroll_y_f64() != y {
            peer.update(cx, |state, cx| state.set_scroll_y_f64(y, cx));
        }
    }

    fn deleted(&self) -> bool {
        self.spec.mode == Some(DiffEditorMode::Unified)
            && self.spec.read_only
            && self.saved_baseline.is_empty()
            && !self.spec.original.is_empty()
    }

    fn split(&self) -> bool {
        self.spec.mode.unwrap_or_default() == DiffEditorMode::Split
    }

    fn original_differs(&mut self, spec: &DiffEditor) -> bool {
        if self.spec.original.len() != spec.original.len() {
            return true;
        }
        #[cfg(test)]
        {
            self.original_cmp_count += 1;
        }
        self.spec.original != spec.original
    }

    pub(super) fn sync(&mut self, spec: &DiffEditor, window: &mut Window, cx: &mut Context<Self>) {
        let dark = Palette::current(cx).is_dark;
        let same_dark = self.dark == dark;
        let same_path = self.spec.path == spec.path;
        let same_revision = self.spec.revision == spec.revision;
        // 两个槽位的声明树独立缓存，切回旧槽位只能采用它的布局。
        let stale = matches!((spec.revision, self.spec.revision), (Some(next), Some(current)) if next < current);
        let meta_eq = same_dark
            && same_path
            && same_revision
            && self.spec.mode == spec.mode
            && self.spec.sync_mode == spec.sync_mode
            && self.spec.read_only == spec.read_only
            && self.spec.soft_wrap == spec.soft_wrap
            && self.spec.grow == spec.grow
            && self.spec.original.len() == spec.original.len()
            && self.spec.key == spec.key
            && self.spec.language == spec.language
            && self.spec.save_action_id == spec.save_action_id
            && self.spec.change_action_id == spec.change_action_id
            && self.spec.payload == spec.payload;
        let baseline_changed = !stale && self.original_differs(spec);
        if meta_eq && !baseline_changed {
            return;
        }
        let confirmed = same_path
            && spec.sync_mode == DiffEditorSyncMode::SaveAck
            && spec.revision > self.spec.revision;
        let reset = !stale && !confirmed && (!same_path || !same_revision);
        if reset || confirmed {
            self.saved_baseline.clone_from(&spec.modified);
        }
        if reset {
            self.dirty = false;
        }
        let work_y = self.panes[1].state.read(cx).scroll_y_f64();
        let realign = !reset
            && (baseline_changed || !self.split())
            && spec.mode.unwrap_or_default() == DiffEditorMode::Split;
        let wrap_changed = self.spec.soft_wrap != spec.soft_wrap;
        let update_language = !stale && (self.spec.language != spec.language || !same_path);
        let repaint = reset
            || baseline_changed
            || wrap_changed
            || !same_dark
            || self.spec.mode != spec.mode
            || (!stale && self.spec.read_only != spec.read_only);
        for (side, pane) in self.panes.iter_mut().enumerate() {
            let replace = reset || (side == 0 && baseline_changed);
            if replace || wrap_changed || update_language {
                pane.state.update(cx, |state, cx| {
                    if replace {
                        let value = if side == 0 {
                            &spec.original
                        } else {
                            &spec.modified
                        };
                        if reset {
                            state.set_value(value.clone(), window, cx);
                        } else {
                            // 同一文档的原文更新仅影响左侧只读编辑器。
                            state.replace_all(value.clone(), window, cx);
                        }
                        // 原文重载归零时不能反向带动工作副本滚回顶部。
                        pane.scroll_y = state.scroll_y_f64();
                    }
                    if wrap_changed {
                        state.set_soft_wrap(spec.soft_wrap, window, cx);
                    }
                    if update_language {
                        state.set_highlighter(language(spec), cx);
                    }
                });
            }
        }
        if realign {
            self.panes[0]
                .state
                .update(cx, |state, cx| state.set_scroll_y_f64(work_y, cx));
        }
        if stale {
            self.spec.mode = spec.mode;
            self.spec.soft_wrap = spec.soft_wrap;
            self.spec.grow = spec.grow;
        } else {
            if baseline_changed {
                self.spec.original.clone_from(&spec.original);
            }
            if reset || confirmed {
                self.spec.modified.clone_from(&spec.modified);
            }
            if self.spec.key != spec.key {
                self.spec.key.clone_from(&spec.key);
            }
            if !same_path {
                self.spec.path.clone_from(&spec.path);
            }
            if self.spec.language != spec.language {
                self.spec.language.clone_from(&spec.language);
            }
            self.spec.revision = spec.revision;
            self.spec.mode = spec.mode;
            self.spec.sync_mode = spec.sync_mode;
            self.spec.read_only = spec.read_only;
            self.spec.soft_wrap = spec.soft_wrap;
            self.spec.grow = spec.grow;
            if self.spec.save_action_id != spec.save_action_id {
                self.spec.save_action_id.clone_from(&spec.save_action_id);
            }
            if self.spec.change_action_id != spec.change_action_id {
                self.spec
                    .change_action_id
                    .clone_from(&spec.change_action_id);
            }
            if self.spec.payload != spec.payload {
                self.spec.payload.clone_from(&spec.payload);
            }
        }
        self.dark = dark;
        if confirmed {
            self.report(Some(ChangeReason::SaveAck), cx);
        }
        if reset {
            self.changes = Rc::new(Changes::default());
        }
        if reset || baseline_changed {
            self.recompute(Duration::ZERO, cx);
        }
        if repaint {
            self.decorate(cx);
        }
    }

    fn decorate(&self, cx: &mut Context<Self>) {
        let palette = Palette::current(cx);
        let colors = [palette.status_error, palette.status_ok];
        let editors = self.panes.each_ref().map(|pane| pane.state.downgrade());
        for (side, marks) in self.changes.sides.iter().enumerate() {
            let pane = &self.panes[side];
            let color = colors[side];
            pane.lines.set_provider(
                Rc::new(Bands {
                    changes: self.changes.clone(),
                    side,
                    background: color.opacity(if self.dark { 0.16 } else { 0.11 }),
                }),
                cx,
            );
            let mut bars: Vec<_> = marks
                .bars
                .iter()
                .cloned()
                .map(|range| GutterDecoration::new(range).with_color(color))
                .collect();
            if side == 1 && !self.split() {
                bars.extend(
                    self.changes
                        .deletions
                        .iter()
                        .map(|&at| GutterDecoration::new(at..at).with_color(colors[0])),
                );
            }
            pane.bars.set(bars, cx);
            pane.words.set(
                marks
                    .words
                    .iter()
                    .cloned()
                    .map(|range| {
                        RangeDecoration::new(range)
                            .with_style(RangeDecorationStyle::Fill)
                            .with_color(color.opacity(0.28))
                    })
                    .collect(),
                cx,
            );
            let provider = self.split().then(|| {
                Rc::new(Alignment {
                    editors: editors.clone(),
                    changes: self.changes.clone(),
                    side,
                    wrap: self.spec.soft_wrap,
                }) as Rc<dyn SpacerProvider>
            });
            pane.state
                .update(cx, |state, cx| state.set_spacer_provider(provider, cx));
        }
        cx.notify();
    }

    fn dispatch(&self, id: &str, reason: Option<ChangeReason>, cx: &mut Context<Self>) {
        let mut payload = self
            .spec
            .payload
            .as_ref()
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        payload.insert("path".into(), json!(self.spec.path));
        payload.insert("revision".into(), json!(self.spec.revision));
        if let Some(reason) = reason {
            payload.insert("reason".into(), json!(reason));
            payload.insert("dirty".into(), json!(self.dirty));
            payload.insert("hunk_count".into(), json!(self.changes.hunks.len()));
            payload.insert("hunk_index".into(), json!(self.hunk.map(|i| i + 1)));
            payload.insert("line".into(), json!(self.position.0));
            payload.insert("column".into(), json!(self.position.1));
        } else {
            payload.insert("content".into(), json!(self.value(cx).as_ref()));
        }
        cx.emit(DiffAction {
            id: id.to_owned(),
            payload: Value::Object(payload),
        });
    }
}

impl Render for DiffView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let split = self.split();
        let deleted = self.deleted();
        let pane = |side: usize| {
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .overflow_hidden()
                .debug_selector(move || {
                    if side == 0 {
                        "diff-original".into()
                    } else {
                        "diff-modified".into()
                    }
                })
                .child(
                    Editor::new(&self.panes[side].state)
                        .bordered(false)
                        .appearance(false)
                        .readonly(side == 0 || self.spec.read_only)
                        .h_full(),
                )
        };
        let mut row = h_flex()
            .size_full()
            .min_h_0()
            .overflow_hidden()
            .key_context("DiffView")
            .on_action(cx.listener(|view, _: &NextHunk, window, cx| {
                view.command(DiffCommand::NextHunk, window, cx)
            }))
            .on_action(cx.listener(|view, _: &PrevHunk, window, cx| {
                view.command(DiffCommand::PrevHunk, window, cx)
            }));
        if split || deleted {
            row = row.child(pane(0));
        }
        if split {
            row = row.child(
                div()
                    .w(px(1.))
                    .h_full()
                    .flex_shrink_0()
                    .bg(Palette::current(cx).hairline),
            );
        }
        if !deleted {
            row = row.child(pane(1).when(
                !self.spec.read_only && self.spec.save_action_id.is_some(),
                |el| {
                    el.key_context("EditableDiff").on_action(cx.listener(
                        |view, _: &SaveDiff, window, cx| {
                            view.command(DiffCommand::Save, window, cx)
                        },
                    ))
                },
            ));
        }
        if split {
            // 放到两侧 pane 之后 prepaint，仅在滚动偏移或软换行宽度真实变化时才排队同步。
            let view = cx.weak_entity();
            let last_scroll = [self.panes[0].scroll_y, self.panes[1].scroll_y];
            let last_width = self.width;
            let soft_wrap = self.spec.soft_wrap;
            let pane_states = [
                self.panes[0].state.downgrade(),
                self.panes[1].state.downgrade(),
            ];
            row = row.relative().child(
                canvas(
                    move |bounds, _, cx| {
                        let scroll_changed = pane_states.iter().enumerate().any(|(side, pane)| {
                            pane.upgrade().is_some_and(|state| {
                                state.read(cx).scroll_y_f64() != last_scroll[side]
                            })
                        });
                        let width_changed = soft_wrap && last_width != bounds.size.width;
                        if !scroll_changed && !width_changed {
                            return;
                        }
                        cx.defer(move |cx| {
                            let _ = view.update(cx, |view, cx| {
                                #[cfg(test)]
                                {
                                    view.split_defer_count += 1;
                                }
                                for side in 0..2 {
                                    view.sync_scroll(side, cx);
                                }
                                if view.spec.soft_wrap && view.width != bounds.size.width {
                                    view.width = bounds.size.width;
                                    view.panes[0]
                                        .state
                                        .update(cx, |state, cx| state.refresh_spacers(cx));
                                }
                            });
                        });
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            );
        }
        row
    }
}

#[cfg(test)]
mod tests {
    use super::{
        json, px, size, Changes, DiffEditor, DiffEditorMode, DiffView, TestAppContext,
        VisualTestContext,
    };

    #[test]
    fn changed_words_use_full_utf8_offsets_and_deleted_rows_use_boundaries() {
        let old = "起点\nlet x = 10;\n删除\n保留\n";
        let new = "起点\nlet x = 20;\n保留\n新增\n";
        let diff = Changes::between(old, new);
        assert_eq!(diff.sides[0].lines, [1, 2]);
        assert_eq!(diff.sides[1].lines, [1, 3]);
        assert_eq!(&old[diff.sides[0].words[0].clone()], "10");
        assert_eq!(&new[diff.sides[1].words[0].clone()], "20");
        assert_eq!(diff.deletions, [new.find("保留").unwrap()]);
        assert_eq!(diff.pairs[2], [Some(2), None]);
        assert_eq!(diff.pairs[4], [None, Some(3)]);
    }

    #[test]
    fn hunk_anchors_merge_replacements_and_keep_deletion_boundaries() {
        for (old, new, expected) in [
            ("", "", vec![]),
            ("a", "a", vec![]),
            ("", "a", vec![(0, 0, false)]),
            ("a\nb", "", vec![(0, 0, true)]),
            ("a\nb\nc\nd\n", "b\nc\n", vec![(0, 0, true), (3, 2, true)]),
            ("a\nb\nc\nd", "x\ny\nd", vec![(0, 0, false)]),
        ] {
            let changes = Changes::between(old, new);
            assert_eq!(
                changes
                    .hunks
                    .iter()
                    .map(|h| (h.original, h.modified, h.deletion))
                    .collect::<Vec<_>>(),
                expected
            );
        }
    }

    #[gpui_kit::test]
    fn readonly_shortcuts_cycle_wrapped_hunks_across_modes(cx: &mut TestAppContext) {
        use super::DiffCommand;
        cx.update(gpui_kit::init);
        cx.update(crate::ui::bind_diff_keys);
        let middle = format!("{}\n{}", "wrapped ".repeat(50), "line\n".repeat(40));
        let tail = "tail\n".repeat(40);
        let mut spec: DiffEditor = serde_json::from_value(json!({
            "path":"demo.txt","original":format!("old\n{middle}delete\nend\n{tail}"),
            "modified":format!("new\n{middle}end\n{tail}"),"read_only":true,"soft_wrap":true,
            "save_action_id":"save","change_action_id":"change"
        }))
        .unwrap();
        let handle = cx.open_window(size(px(640.), px(300.)), |window, cx| {
            let view = DiffView::new(&spec, window, cx);
            let mut expected = [None, Some(1), Some(2), Some(1), Some(2)].into_iter();
            cx.subscribe_self(move |_, action: &super::DiffAction, _| {
                assert_eq!(
                    action.payload["hunk_index"],
                    json!(expected.next().unwrap())
                );
                assert_eq!(action.id, "change");
                assert_eq!(action.payload["reason"], "hunk");
                assert_eq!(action.payload["hunk_count"], 2);
            })
            .detach();
            view
        });
        let mut visual = VisualTestContext::from_window(handle.into(), cx);
        visual.run_until_parked();
        handle
            .update(&mut visual, |view, window, cx| {
                view.command(DiffCommand::Save, window, cx);
                view.command(DiffCommand::Discard, window, cx);
                view.panes[1]
                    .state
                    .update(cx, |state, cx| state.focus(window, cx));
            })
            .unwrap();
        let draw = |v: &mut VisualTestContext| v.update(|window, cx| window.draw(cx).clear(cx));
        draw(&mut visual);
        visual.simulate_keystrokes("alt-down");
        handle
            .update(&mut visual, |view, _, _| assert_eq!(view.hunk, Some(0)))
            .unwrap();
        visual.simulate_keystrokes("alt-up");
        draw(&mut visual);
        handle
            .update(&mut visual, |view, window, cx| {
                assert_eq!(view.hunk, Some(1));
                let left = view.panes[0].state.read(cx);
                assert_eq!(left.cursor_position().line, 42);
                assert!(left.display_map().buffer_line_to_display_row(42) > 42);
                let target = left.display_map().buffer_line_to_display_row(42) as f64 + 0.5;
                let center = target * f64::from(f32::from(left.line_height().unwrap()))
                    + left.scroll_y_f64();
                assert!(
                    (center - f64::from(f32::from(left.input_bounds().size.height)) * 0.5).abs()
                        < 1.
                );
                assert_eq!(view.position, (43, 1));
                spec.mode = Some(DiffEditorMode::Unified);
                view.sync(&spec, window, cx);
            })
            .unwrap();
        draw(&mut visual);
        handle
            .update(&mut visual, |view, window, cx| {
                view.command(DiffCommand::NextHunk, window, cx);
                assert_eq!(view.hunk, Some(0));
                view.command(DiffCommand::PrevHunk, window, cx);
                assert_eq!(view.panes[1].state.read(cx).cursor_position().line, 42);
                assert_eq!(view.value(cx).as_ref(), spec.modified);
            })
            .unwrap();
    }

    #[gpui_kit::test]
    fn diff_modes_keep_edits_and_align_both_directions(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let tail = (0..100).map(|i| format!("// {i}\n")).collect::<String>();
        let mut spec: DiffEditor = serde_json::from_value(json!({
            "path":"demo.rs","original":format!("a\nb\nc\n{tail}"),
            "modified":format!("a\nc\nd\n{tail}"),"revision":1
        }))
        .unwrap();
        let handle = cx.open_window(size(px(820.), px(400.)), |window, cx| {
            DiffView::new(&spec, window, cx)
        });
        let mut visual = VisualTestContext::from_window(handle.into(), cx);
        let draw =
            |visual: &mut VisualTestContext| visual.update(|window, cx| window.draw(cx).clear(cx));
        visual.run_until_parked();
        draw(&mut visual);
        let [left, right] = handle
            .update(&mut visual, |view, _, cx| {
                let [left, right] = view.panes.each_ref().map(|pane| pane.state.clone());
                assert!(left.read(cx).context_menu_capabilities().is_readonly());
                assert!(left.read(cx).display_map().is_spacer_row(3));
                assert!(right.read(cx).display_map().is_spacer_row(1));
                assert_eq!(right.read(cx).language_name().as_ref(), "rust");
                [left, right]
            })
            .unwrap();
        for (src, dst, y) in [(&left, &right, -120.), (&right, &left, -260.)] {
            visual.update(|_, cx| src.update(cx, |state, cx| state.set_scroll_y_f64(y, cx)));
            for _ in 0..3 {
                draw(&mut visual);
            }
            visual.update(|_, cx| assert_eq!(dst.read(cx).scroll_y_f64(), y));
        }
        spec.mode = Some(DiffEditorMode::Unified);
        handle
            .update(&mut visual, |view, window, cx| {
                view.sync(&spec, window, cx);
                assert!(view.panes[1].bars.get_ranges(cx).contains(&(2..2)));
                right.update(cx, |state, cx| state.focus(window, cx));
            })
            .unwrap();
        draw(&mut visual);
        assert!(visual.debug_bounds("diff-original").is_none());
        visual.update(|_, cx| right.update(cx, |state, cx| state.set_scroll_y_f64(-420., cx)));
        draw(&mut visual);
        spec.mode = Some(DiffEditorMode::Split);
        handle
            .update(&mut visual, |view, window, cx| view.sync(&spec, window, cx))
            .unwrap();
        draw(&mut visual);
        visual.update(|_, cx| assert_eq!(left.read(cx).scroll_y_f64(), -420.));
        spec.mode = Some(DiffEditorMode::Unified);
        handle
            .update(&mut visual, |view, window, cx| view.sync(&spec, window, cx))
            .unwrap();
        draw(&mut visual);
        visual.simulate_keystrokes("cmd-a");
        visual.simulate_input("edited");
        visual
            .executor()
            .advance_clock(std::time::Duration::from_millis(120));
        visual.run_until_parked();
        spec.modified = "echo".into();
        handle
            .update(&mut visual, |view, window, cx| {
                assert!(view.dirty);
                assert_eq!(view.panes[1].words.get_ranges(cx), vec![0.."edited".len()]);
                let cursor = right.read(cx).cursor();
                view.sync(&spec, window, cx);
                assert_eq!(right.read(cx).value().as_ref(), "edited");
                assert_eq!(right.read(cx).cursor(), cursor);
                spec.mode = Some(DiffEditorMode::Split);
                view.sync(&spec, window, cx);
                assert!(!view.panes[1]
                    .bars
                    .get_ranges(cx)
                    .iter()
                    .any(|range| range.is_empty()));
                assert_eq!(right.read(cx).value().as_ref(), "edited");
                spec.mode = Some(DiffEditorMode::Unified);
                spec.revision = Some(2);
                view.sync(&spec, window, cx);
                assert_eq!(right.read(cx).value().as_ref(), "echo");
                spec.path = "deleted.py".into();
                spec.read_only = true;
                spec.modified.clear();
                view.sync(&spec, window, cx);
                assert_eq!(left.read(cx).value().as_ref(), spec.original);
            })
            .unwrap();
        visual.run_until_parked();
        handle
            .update(&mut visual, |view, window, cx| {
                view.command(super::DiffCommand::NextHunk, window, cx);
                assert_eq!(view.hunk, Some(0));
                assert_eq!(
                    view.panes[0].bars.get_ranges(cx),
                    vec![0..spec.original.len()]
                );
            })
            .unwrap();
        draw(&mut visual);
        assert!(visual.debug_bounds("diff-original").is_some());
        assert!(visual.debug_bounds("diff-modified").is_none());
    }

    #[gpui_kit::test]
    fn save_echo_preserves_typing_cursor_scroll_and_undo(cx: &mut TestAppContext) {
        use std::{cell::RefCell, rc::Rc};
        cx.update(gpui_kit::init);
        cx.update(crate::ui::bind_diff_keys);
        let text = "line\n".repeat(100);
        let mut spec: DiffEditor = serde_json::from_value(json!({
            "path":"test.txt", "original":text, "modified":text, "revision":1,
            "save_action_id":"save", "change_action_id":"change"
        }))
        .unwrap();
        let events = Rc::new(RefCell::new(Vec::new()));
        let handle = cx.open_window(size(px(820.), px(400.)), |window, cx| {
            let view = DiffView::new(&spec, window, cx);
            let events = events.clone();
            cx.subscribe_self(move |_, action: &super::DiffAction, _| {
                events
                    .borrow_mut()
                    .push((action.id.clone(), action.payload.clone()));
            })
            .detach();
            view
        });
        let mut visual = VisualTestContext::from_window(handle.into(), cx);
        let draw =
            |visual: &mut VisualTestContext| visual.update(|window, cx| window.draw(cx).clear(cx));
        visual.run_until_parked();
        let right = handle
            .update(&mut visual, |view, window, cx| {
                let right = view.panes[1].state.clone();
                right.update(cx, |state, cx| state.focus(window, cx));
                right
            })
            .unwrap();
        draw(&mut visual);
        assert_eq!(events.borrow()[0].1["reason"], "hunk");
        assert_eq!(events.borrow()[0].1["hunk_count"], 0);
        events.borrow_mut().clear();
        visual.simulate_input("x");
        // 不推进测试时钟。首次输入、撤销和重做必须立即翻转 dirty。
        visual.simulate_keystrokes("cmd-z");
        visual.simulate_keystrokes("cmd-shift-z");
        assert_eq!(
            events
                .borrow()
                .iter()
                .map(|(_, p)| p["dirty"].as_bool())
                .collect::<Vec<_>>(),
            [Some(true), Some(false), Some(true)]
        );
        visual.simulate_keystrokes("cmd-s cmd-s");
        assert_eq!(events.borrow()[3].0, "save");
        assert_eq!(events.borrow()[4].1["content"], format!("x{text}"));
        visual.simulate_input("y");
        draw(&mut visual);
        visual.update(|_, cx| right.update(cx, |state, cx| state.set_scroll_y_f64(-200., cx)));
        draw(&mut visual);
        draw(&mut visual);
        let mut stale = spec.clone();
        stale.mode = Some(DiffEditorMode::Unified);
        stale.path = "old.py".into();
        stale.original = "old".into();
        stale.modified = "wrong".into();
        stale.read_only = true;
        stale.sync_mode = super::DiffEditorSyncMode::Reset;
        spec.sync_mode = super::DiffEditorSyncMode::SaveAck;
        spec.payload = Some(json!({"workspace":"current","dirty":false,"revision":1}));
        spec.modified = format!("x{text}");
        spec.original = spec.modified.clone();
        for revision in [2, 3] {
            spec.revision = Some(revision);
            let before = events.borrow().len();
            handle
                .update(&mut visual, |view, window, cx| {
                    view.sync(&spec, window, cx);
                    view.sync(&spec, window, cx);
                    assert_eq!(view.spec.revision, Some(revision));
                    assert_eq!(view.saved_baseline, spec.modified);
                    assert_eq!(view.panes[0].state.read(cx).value().as_ref(), spec.original);
                    assert!(view.dirty);
                })
                .unwrap();
            visual.run_until_parked();
            draw(&mut visual);
            draw(&mut visual);
            visual.update(|_, cx| {
                assert_eq!(right.read(cx).value().as_ref(), format!("xy{text}"));
                assert_eq!(right.read(cx).cursor(), 2);
                assert_eq!(right.read(cx).scroll_y_f64(), -200.);
            });
            let events = events.borrow();
            let ack = &events[before].1;
            assert_eq!(
                *ack,
                json!({"workspace":"current","path":"test.txt","revision":revision,
                "dirty":true,"line":1,"column":3,"reason":"save_ack","hunk_index":null,
                "hunk_count":if revision == 2 {0} else {1}})
            );
            assert_eq!(
                events[before..]
                    .iter()
                    .filter(|(_, p)| p["reason"] == "save_ack")
                    .count(),
                1
            );
            if revision == 2 {
                let update = &events[before + 1].1;
                assert_eq!(update["reason"], "hunk");
                assert_eq!(update["hunk_count"], 1);
                assert_eq!(update["dirty"], true);
            }
        }
        handle
            .update(&mut visual, |view, window, cx| {
                view.sync(&stale, window, cx);
                assert!(!view.split());
                assert!(!view.spec.read_only);
                assert_eq!(view.spec.path, spec.path);
                assert_eq!(view.spec.revision, spec.revision);
                assert_eq!(view.spec.original, spec.original);
                assert_eq!(view.spec.modified, spec.modified);
                assert_eq!(view.spec.payload, spec.payload);
                assert_eq!(view.saved_baseline, spec.modified);
                assert!(view.dirty);
                assert_eq!(right.read(cx).cursor(), 2);
                assert_eq!(right.read(cx).value().as_ref(), format!("xy{text}"));
            })
            .unwrap();
        // 按钮保存没有对应的 Cmd+S，也必须确认并立即报告干净状态。
        let before = events.borrow().len();
        spec.revision = Some(4);
        spec.modified = format!("xy{text}");
        handle
            .update(&mut visual, |view, window, cx| view.sync(&spec, window, cx))
            .unwrap();
        assert_eq!(events.borrow().len(), before + 1);
        assert_eq!(
            events.borrow().last().unwrap().1,
            json!({"workspace":"current","path":"test.txt","revision":4,"dirty":false,"line":1,"column":3,"reason":"save_ack","hunk_count":1,"hunk_index":null})
        );
        visual.simulate_keystrokes("cmd-z");
        visual.update(|_, cx| assert_ne!(right.read(cx).value().as_ref(), spec.modified));
        assert_eq!(events.borrow().last().unwrap().1["dirty"], true);
        visual.simulate_keystrokes("cmd-s");
        // 保存失败后继续输入。显式重载的正文恰好等于失败请求，也必须丢弃后续草稿。
        spec.modified = events.borrow().last().unwrap().1["content"]
            .as_str()
            .unwrap()
            .to_owned();
        visual.simulate_input("z");
        spec.revision = Some(5);
        spec.sync_mode = super::DiffEditorSyncMode::Reset;
        handle
            .update(&mut visual, |view, window, cx| {
                assert_ne!(right.read(cx).value().as_ref(), spec.modified);
                view.sync(&spec, window, cx);
                assert!(!view.dirty);
                assert_eq!(right.read(cx).value().as_ref(), spec.modified);
            })
            .unwrap();
    }

    #[gpui_kit::test]
    fn large_replacements_are_async_and_presentation_reuses_the_result(cx: &mut TestAppContext) {
        use gpui_kit::component::{Theme, ThemeMode};
        use std::rc::Rc;
        cx.update(gpui_kit::init);
        let mut spec: DiffEditor = serde_json::from_value(json!({
            "path":"large.txt", "original":"before\n".repeat(20_000),
            "modified":"after\n".repeat(20_000),"revision":0
        }))
        .unwrap();
        let handle = cx.open_window(size(px(960.), px(400.)), |window, cx| {
            let view = DiffView::new(&spec, window, cx);
            assert!(view.changes.pairs.is_empty());
            view
        });
        let mut visual = VisualTestContext::from_window(handle.into(), cx);
        visual.run_until_parked();
        handle
            .update(&mut visual, |view, window, cx| {
                let computed = view.changes.clone();
                let generation = view.generation;
                for side in &computed.sides {
                    assert_eq!(side.lines.len(), 20_000);
                    assert!(side.words.is_empty());
                }
                spec.mode = Some(DiffEditorMode::Unified);
                view.sync(&spec, window, cx);
                let mode = if view.dark {
                    ThemeMode::Light
                } else {
                    ThemeMode::Dark
                };
                Theme::change(mode, None, cx);
                view.sync(&spec, window, cx);
                assert!(Rc::ptr_eq(&computed, &view.changes));
                assert_eq!(generation, view.generation);
                spec.original = "one\ntwo\n".into();
                spec.modified = "one\n".into();
                spec.revision = Some(1);
                view.sync(&spec, window, cx);
                assert!(view.changes.pairs.is_empty());
                spec.modified = spec.original.clone();
                spec.revision = Some(2);
                view.sync(&spec, window, cx);
            })
            .unwrap();
        visual.run_until_parked();
        handle
            .update(&mut visual, |view, _, _| {
                assert_eq!(view.changes.pairs.len(), 2);
                assert!(view.changes.sides[0].lines.is_empty());
            })
            .unwrap();
    }

    #[gpui_kit::test]
    fn sync_fast_path_and_idle_split_frames_skip_redundant_work(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let original = "alpha\n".repeat(1_000);
        let modified = "beta\n".repeat(1_000);
        let mut spec: DiffEditor = serde_json::from_value(json!({
            "path": "big.rs",
            "original": original,
            "modified": modified,
            "revision": 2,
            "soft_wrap": true
        }))
        .unwrap();
        let handle = cx.open_window(size(px(800.), px(360.)), |window, cx| {
            DiffView::new(&spec, window, cx)
        });
        let mut visual = VisualTestContext::from_window(handle.into(), cx);
        let draw =
            |visual: &mut VisualTestContext| visual.update(|window, cx| window.draw(cx).clear(cx));
        visual.run_until_parked();

        // 1. 首帧因 soft_wrap 初始宽度从 0 -> 实际宽度会触发一次同步；后续静止帧不再排队 cx.defer。
        draw(&mut visual);
        visual.run_until_parked();
        let after_first_draw = handle
            .update(&mut visual, |view, _, _| view.split_defer_count)
            .unwrap();
        assert!(
            after_first_draw >= 1,
            "首帧 soft_wrap 初始宽度变化应触发至少一次 split 同步 defer"
        );
        for _ in 0..5 {
            draw(&mut visual);
        }
        visual.run_until_parked();
        handle
            .update(&mut visual, |view, _, _| {
                assert_eq!(
                    view.split_defer_count, after_first_draw,
                    "静止帧不应无条件排队 split 同步 defer"
                );
            })
            .unwrap();

        // 2. sync 快路径：stale 与长度变化零整串 memcmp；未变更 sync 单次比较 original 且不重算 diff。
        handle
            .update(&mut visual, |view, window, cx| {
                let before_cmp = view.original_cmp_count;
                let before_gen = view.generation;
                view.sync(&spec, window, cx);
                assert_eq!(view.original_cmp_count, before_cmp + 1);
                assert_eq!(view.generation, before_gen);

                // 同路径同版本仅 modified 变化时，不触发重算或重载。
                let mut modified_only = spec.clone();
                modified_only.modified.push_str("extra\n");
                view.sync(&modified_only, window, cx);
                assert_eq!(view.generation, before_gen);

                // 旧 revision（stale）必须跳过 original 内容比较。
                let cmp_before_stale = view.original_cmp_count;
                let mut stale = spec.clone();
                stale.revision = Some(1);
                stale.original = "stale\n".repeat(1_000);
                view.sync(&stale, window, cx);
                assert_eq!(view.original_cmp_count, cmp_before_stale);

                // 同版本且 original 等长但内容不同时，必须仍能检测并更新左侧原文。
                let mut same_len_orig = spec.clone();
                same_len_orig.original.replace_range(0..5, "omega");
                view.sync(&same_len_orig, window, cx);
                assert!(view.panes[0]
                    .state
                    .read(cx)
                    .value()
                    .as_ref()
                    .starts_with("omega"));
                spec = same_len_orig;

                // original 长度变化时应直接走 O(1) 长度判断，不做整串比较。
                let cmp_before_len = view.original_cmp_count;
                spec.original.push_str("tail\n");
                view.sync(&spec, window, cx);
                assert_eq!(view.original_cmp_count, cmp_before_len);
            })
            .unwrap();
    }
}
