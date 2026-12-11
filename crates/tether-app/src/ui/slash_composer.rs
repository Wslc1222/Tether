use std::ops::Range;

use gpui_kit::{
    base::{h_flex, v_flex},
    component::{input::TextareaState, label::Label, Icon},
    prelude::FluentBuilder,
    *,
};
use tether_core::{slash_completion_range, RunnerSlashCommand, RunnerSlashCommandKind};

use crate::icons::AppIcon;

use super::{
    palette::{Palette, RADIUS_CARD, RADIUS_CONTROL},
    TetherWindow,
};

#[derive(PartialEq, Eq, Clone)]
struct CatalogKey {
    runner_id: String,
    workspace_id: String,
    session_id: Option<String>,
    external_session_id: Option<String>,
}

struct Catalog {
    key: CatalogKey,
    commands: Option<Result<Vec<RunnerSlashCommand>, String>>,
}

#[derive(PartialEq, Eq)]
struct Token {
    range: Range<usize>,
    query: String,
}

impl Token {
    fn at_input(input: &TextareaState) -> Option<Self> {
        if !input.selected_range().is_empty() {
            return None;
        }
        let text = input.value();
        let cursor = input.cursor();
        let range = slash_completion_range(&text, cursor)?;
        let query = text[range.start + 1..cursor].to_lowercase();
        Some(Self { range, query })
    }
}

#[derive(Default)]
pub(super) struct SlashComposer {
    catalog: Option<Catalog>,
    token: Option<Token>,
    dismissed: Option<Token>,
    selected: usize,
    scroll: ScrollHandle,
}

pub(super) enum SlashAction {
    MoveUp,
    MoveDown,
    Accept,
    Dismiss,
}

impl SlashComposer {
    pub(super) fn is_open(&self) -> bool {
        self.token.is_some() && self.token != self.dismissed
    }

    fn matches(&self) -> Vec<&RunnerSlashCommand> {
        let Some(token) = &self.token else {
            return Vec::new();
        };
        let Some(Ok(commands)) = self.catalog.as_ref().and_then(|c| c.commands.as_ref()) else {
            return Vec::new();
        };
        let mut matches: Vec<_> = commands
            .iter()
            .filter_map(|command| {
                let name = command.name.to_lowercase();
                let score = if name == token.query {
                    0
                } else if name.starts_with(&token.query) {
                    1
                } else {
                    let mut chars = name.chars();
                    if !token
                        .query
                        .chars()
                        .all(|ch| chars.any(|letter| letter == ch))
                    {
                        return None;
                    }
                    2
                };
                Some((score, command))
            })
            .collect();
        matches.sort_by(|(a, left), (b, right)| a.cmp(b).then_with(|| left.name.cmp(&right.name)));
        matches.into_iter().map(|(_, command)| command).collect()
    }
}

impl TetherWindow {
    pub(super) fn refresh_slash_composer(&mut self, window: &Window, cx: &mut Context<Self>) {
        let candidate = self.composer_id().and_then(|id| {
            let input = self.drafts.get(id)?.read(cx);
            if !input.focus_handle(cx).is_focused(window) {
                return None;
            }
            let token = Token::at_input(input)?;
            let runner = self.composer_runner(id)?;
            let session = self.state.active().map(|row| &row.session);
            let workspace_id = match session {
                Some(session) => &session.workspace_id,
                None => &self.draft_workspace()?.id,
            };
            let key = CatalogKey {
                runner_id: runner.id.clone(),
                workspace_id: workspace_id.clone(),
                session_id: session.map(|session| session.id.clone()),
                external_session_id: session
                    .and_then(|session| session.external_session_id.clone()),
            };
            Some((key, token))
        });
        let composer = &mut self.slash_composer;
        let Some((key, token)) = candidate else {
            composer.token = None;
            composer.dismissed = None;
            composer.catalog = None;
            return;
        };
        if composer.token.as_ref() != Some(&token) {
            if composer.dismissed.as_ref() != Some(&token) {
                composer.dismissed = None;
            }
            composer.selected = 0;
            composer.scroll.set_offset(point(px(0.), px(0.)));
            composer.token = Some(token);
        }
        if composer
            .catalog
            .as_ref()
            .is_some_and(|catalog| catalog.key == key)
        {
            return;
        }
        composer.dismissed = None;
        composer.selected = 0;
        composer.catalog = Some(Catalog {
            key: key.clone(),
            commands: None,
        });
        let Some(runtime) = self.runtime.clone() else {
            return;
        };
        let query = key.clone();
        let task = cx.background_spawn(async move {
            runtime
                .list_runner_commands(
                    &query.runner_id,
                    &query.workspace_id,
                    query.session_id.as_deref(),
                )
                .map_err(|error| error.to_string())
        });
        cx.spawn(async move |view, cx| {
            let commands = task.await;
            let _ = view.update(cx, |view, cx| {
                if let Some(catalog) = &mut view.slash_composer.catalog {
                    if catalog.key == key {
                        catalog.commands = Some(commands);
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    pub(super) fn slash_action(
        &mut self,
        action: SlashAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.slash_composer.is_open() {
            return;
        }
        let composer = &mut self.slash_composer;
        match action {
            SlashAction::Dismiss => composer.dismissed = composer.token.take(),
            SlashAction::MoveUp | SlashAction::MoveDown => {
                let len = composer.matches().len();
                if len == 0 {
                    return;
                }
                composer.selected = if matches!(action, SlashAction::MoveUp) {
                    (composer.selected + len - 1) % len
                } else {
                    (composer.selected + 1) % len
                };
                composer.scroll.scroll_to_item(composer.selected);
            }
            SlashAction::Accept => {
                if !self.accept_slash_command(self.slash_composer.selected, window, cx) {
                    return;
                }
            }
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn accept_slash_command(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(command) = self.slash_composer.matches().get(index).map(|c| &c.name) else {
            return false;
        };
        let Some(input) = self
            .composer_id()
            .and_then(|id| self.drafts.get(id))
            .cloned()
        else {
            return false;
        };
        let expected = self.slash_composer.token.as_ref().unwrap();
        let accepted = input.update(cx, |input, cx| {
            if input.marked_text_range(window, cx).is_some()
                || Token::at_input(input).as_ref() != Some(expected)
            {
                return false;
            }
            let value = input.value();
            let start = value[..expected.range.start].encode_utf16().count();
            let len = value[expected.range.clone()].encode_utf16().count();
            let suffix = if expected.range.end == value.len() {
                " "
            } else {
                ""
            };
            input.replace_text_in_range(
                Some(start..start + len),
                &format!("/{command}{suffix}"),
                window,
                cx,
            );
            true
        });
        if accepted {
            self.slash_composer.dismissed = Token::at_input(input.read(cx));
            self.slash_composer.token = None;
            cx.notify();
        }
        accepted
    }

    pub(super) fn slash_popup(&self, window: &Window, cx: &Context<Self>) -> Option<Deferred> {
        let composer = &self.slash_composer;
        if !composer.is_open() {
            return None;
        }
        let palette = Palette::current(cx);
        let matches = composer.matches();
        let max_height = px(230.).min(window.viewport_size().height * 0.45);
        let mut list = v_flex()
            .id("slash-completions")
            .debug_selector(|| "slash-completions".into())
            .max_h(max_height)
            .overflow_y_scroll()
            .track_scroll(&composer.scroll)
            .rounded(RADIUS_CARD)
            .border_1()
            .border_color(palette.control_border)
            .bg(palette.surface_bg)
            .occlude()
            .p(px(4.));
        if matches.is_empty() {
            let status = match composer.catalog.as_ref().and_then(|c| c.commands.as_ref()) {
                None => "正在查找命令…",
                Some(Ok(_)) => "没有匹配的命令",
                Some(Err(_)) => "暂时无法查找命令",
            };
            list = list.child(
                Label::new(status)
                    .px_2()
                    .py_1()
                    .text_sm()
                    .text_color(palette.text_secondary),
            );
        } else {
            list = list.children(matches.into_iter().enumerate().map(|(index, command)| {
                let icon = match command.kind {
                    RunnerSlashCommandKind::Skill => AppIcon::Sparkles,
                    RunnerSlashCommandKind::Command => AppIcon::SquareTerminal,
                };
                h_flex()
                    .id(("slash-command", index))
                    .debug_selector(|| format!("slash-command:{}", command.name))
                    .h(px(28.))
                    .flex_shrink_0()
                    .gap(px(8.))
                    .px(px(8.))
                    .rounded(RADIUS_CONTROL)
                    .cursor_pointer()
                    .when(index == composer.selected, |row| {
                        row.bg(palette.selection())
                    })
                    .hover(|row| row.bg(palette.selection()))
                    .child(
                        Icon::new(icon)
                            .size(px(13.))
                            .text_color(palette.accent)
                            .flex_shrink_0(),
                    )
                    .child(
                        Label::new(format!("/{}", command.name))
                            .min_w_0()
                            .max_w(relative(0.48))
                            .truncate()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(palette.text_primary),
                    )
                    .child(
                        Label::new(command.description.clone())
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.))
                            .text_color(palette.text_secondary),
                    )
                    .child(
                        Label::new(command.source.clone())
                            .max_w(relative(0.25))
                            .truncate()
                            .text_size(px(11.))
                            .text_color(palette.text_secondary),
                    )
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |view, _, window, cx| {
                        view.accept_slash_command(index, window, cx);
                    }))
            }));
        }
        Some(deferred(
            div()
                .absolute()
                .bottom_full()
                .left_0()
                .right_0()
                .mb(px(6.))
                .max_w(px(super::READING_WIDTH))
                .mx_auto()
                .child(super::motion::enter(
                    list,
                    "slash-popup-entrance",
                    std::time::Duration::from_millis(140),
                    point(px(0.), px(6.)),
                    true,
                    cx,
                )),
        ))
    }
}

#[cfg(test)]
mod tests {
    use std::{
        sync::{mpsc, Arc},
        time::Duration,
    };

    use gpui_kit::{
        component::{Theme, ThemeMode},
        px, size, EntityInputHandler, TestAppContext, VisualTestContext,
    };
    use tether_core::{AccessMode, AgentRunner, SessionOrigin, SqliteStore, TetherRuntime};

    use crate::{
        state::ConsoleState,
        ui::{new_session::tests::TestRunner, TetherWindow, View},
    };

    #[gpui_kit::test]
    fn slash_popup_filters_and_completes_at_the_caret_with_keyboard_and_mouse(
        cx: &mut TestAppContext,
    ) {
        let runtime = Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
        let directory = tempfile::tempdir().unwrap();
        let workspace = runtime
            .add_workspace(directory.path(), AccessMode::ReadOnly)
            .unwrap();
        let (send, calls) = mpsc::channel();
        let runner = Arc::new(TestRunner(send));
        let runner_id = runner.id().to_owned();
        runtime.register_runner(runner);
        runtime.detect_runners();
        let session = runtime
            .create_session(
                &workspace.id,
                &runner_id,
                SessionOrigin::Local,
                "输入测试",
                Some("test-model".into()),
                Some("high".into()),
            )
            .unwrap();
        cx.update(gpui_kit::init);
        let handle = cx.open_window(size(px(800.), px(520.)), |window, cx| {
            let mut view = TetherWindow::loading(window, cx, View::Command, false);
            view.state = ConsoleState::load(&runtime).unwrap();
            view.state.runners = runtime.runners();
            view.runtime = Some(runtime.clone());
            view.select_session(&session.id, window, cx);
            view.focus_composer(window, cx);
            view
        });
        let mut visual = VisualTestContext::from_window(handle.into(), cx);
        let draw = |visual: &mut VisualTestContext| {
            visual.update(|window, cx| window.draw(cx).clear(cx));
            visual.run_until_parked();
            visual.update(|window, cx| window.draw(cx).clear(cx));
        };
        let set = |visual: &mut VisualTestContext, text: &str, caret: usize| {
            handle
                .update(visual, |view, window, cx| {
                    view.drafts[&session.id].update(cx, |input, cx| {
                        input.set_value(text, window, cx);
                        let offset = text[..caret].encode_utf16().count();
                        input.set_selected_text_range(offset..offset, window, cx);
                    });
                })
                .unwrap();
            draw(visual);
        };
        let value = |visual: &mut VisualTestContext| {
            handle
                .update(visual, |view, _, cx| {
                    view.drafts[&session.id].read(cx).value()
                })
                .unwrap()
        };
        for text in [
            "/plan",
            "/Users/example/file.txt",
            "看 src/main.rs",
            "看 /Users/example/file.txt",
        ] {
            set(&mut visual, text, text.len());
            assert!(visual.debug_bounds("slash-completions").is_none(), "{text}");
        }
        for mode in [ThemeMode::Light, ThemeMode::Dark] {
            visual.update(|_, cx| Theme::change(mode, None, cx));
            set(&mut visual, "", 0);
            visual.simulate_input("帮我 /");
            draw(&mut visual);
            let completion = visual.debug_bounds("slash-completions").unwrap();
            let composer = visual.debug_bounds("composer").unwrap();
            assert!(completion.bottom() <= composer.top());
            assert!(visual.debug_bounds("slash-command:code-review").is_some());
            assert!(visual.debug_bounds("slash-command:compact").is_some());
            visual.simulate_keystrokes("escape");
            draw(&mut visual);
            assert!(visual.debug_bounds("slash-completions").is_none());
        }
        set(&mut visual, "帮我 /cr 参数", "帮我 /cr".len());
        assert!(visual.debug_bounds("slash-command:compact").is_none());
        visual.simulate_keystrokes("tab");
        assert_eq!(value(&mut visual), "帮我 /code-review 参数");
        set(&mut visual, " /", 2);
        visual.simulate_keystrokes("down up down enter");
        assert_eq!(value(&mut visual), " /compact ");
        assert!(calls.try_recv().is_err());
        set(&mut visual, " /co 请保留", " /co".len());
        let row = visual.debug_bounds("slash-command:code-review").unwrap();
        visual.simulate_click(row.center(), Default::default());
        assert_eq!(value(&mut visual), " /code-review 请保留");
        visual.simulate_keystrokes("enter");
        assert_eq!(
            calls.recv_timeout(Duration::from_secs(2)).unwrap().prompt,
            " /code-review 请保留"
        );
    }
}
