use std::{cell::RefCell, rc::Rc, time::Duration};

use gpui_kit::{
    base::{h_flex, v_flex, StyledExt},
    component::{
        button::{Button, ButtonVariants},
        label::Label,
        Disableable, Icon, IconName,
    },
    prelude::FluentBuilder as _,
    *,
};
use tether_core::RunnerInfo;

use crate::{
    icons::{has_runner_icon, runner_icon_path, AppIcon},
    state::ConsoleState,
};

use super::{
    new_session::DraftOptions,
    palette::{Palette, RADIUS_CARD, RADIUS_CONTROL, RADIUS_MICRO},
    plugin::{OverlayTrigger, OverlayTriggers},
    TetherWindow,
};

const MARGIN: f32 = 8.;
const GAP: f32 = 5.;
const COLUMNS: [f32; 3] = [152., 224., 208.];

#[derive(Clone, Default)]
pub(super) struct PickerState(Rc<RefCell<Option<PickerMenu>>>);

// 每个窗口同一时间只打开一个选择器，便于统一清理浮层和焦点。
pub(super) struct OpenModelPicker {
    key: SharedString,
    state: PickerState,
    composer: Option<String>,
}

struct PickerMenu {
    key: SharedString,
    focus: FocusHandle,
    previous_focus: Option<FocusHandle>,
    runner: String,
    model: Option<String>,
    column: usize,
    option: usize,
    scroll: [ScrollHandle; 3],
    hovered: Option<(Choice, Task<()>)>,
    rendered: bool,
}

#[derive(Clone, PartialEq, Eq)]
enum Choice {
    Runner(String),
    Model(Option<String>),
    Thinking(Option<String>),
    Speed(Option<String>),
}

impl Choice {
    fn column(&self) -> usize {
        match self {
            Self::Runner(_) => 0,
            Self::Model(_) => 1,
            Self::Thinking(_) | Self::Speed(_) => 2,
        }
    }
}

type Change = Rc<dyn Fn(&mut TetherWindow, DraftOptions, &mut Context<TetherWindow>)>;

pub(super) struct ModelPicker<'a> {
    pub key: SharedString,
    pub selection: DraftOptions,
    pub state: PickerState,
    pub console: &'a ConsoleState,
    pub allow_runner_switch: bool,
    pub allow_default: bool,
    pub disabled: bool,
    pub full_width: bool,
    pub placeholder: &'a str,
    pub composer: Option<&'a str>,
    pub right_panel_triggers: Option<&'a OverlayTriggers>,
    pub popover_triggers: Option<&'a OverlayTriggers>,
}

impl ModelPicker<'_> {
    pub(super) fn render(
        self,
        on_change: impl Fn(&mut TetherWindow, DraftOptions, &mut Context<TetherWindow>) + 'static,
        window: &mut Window,
        cx: &mut Context<TetherWindow>,
    ) -> AnyElement {
        let current = self.selection.runner_id.as_deref();
        let runners: Vec<_> = self
            .console
            .runners
            .iter()
            .filter(|runner| {
                runner.available
                    && (self.allow_runner_switch || current.is_none_or(|id| id == runner.id))
            })
            .collect();
        let runner = runners
            .iter()
            .copied()
            .find(|runner| current == Some(runner.id.as_str()))
            .or_else(|| runners.first().copied());
        let model = self.selection.model.as_deref();
        // 未指定执行器和模型时，菜单的初始焦点不代表已选执行器。
        let branding = if self.allow_default && model.is_none() {
            current
        } else {
            current.or_else(|| runner.map(|runner| runner.id.as_str()))
        };
        let model_title = model
            .map(|model| runner.map_or(model, |runner| runner.model_display_name(model)))
            .unwrap_or(self.placeholder);
        let effort = self.selection.thinking_level.as_deref().map(thinking_label);
        let speed = runner.and_then(|runner| {
            speed_label(
                runner,
                model,
                self.selection.service_tier.as_deref(),
                self.allow_default,
            )
        });
        let title = [Some(model_title), effort, speed]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" · ");
        let accessible = format!("选择模型，{title}");
        let palette = Palette::current(cx);
        let disabled = self.disabled
            || runner.is_none()
            || (!self.allow_default
                && runners
                    .iter()
                    .all(|runner| runner.detected_models.is_empty()));
        let is_open = self
            .state
            .0
            .borrow()
            .as_ref()
            .is_some_and(|menu| menu.key == self.key);
        let key = self.key.clone();
        let chevron = super::motion::rotate_chevron(
            (ElementId::from("model-picker-chevron"), key.clone()),
            if is_open { 270. } else { 90. },
            window,
            cx,
        );
        let tone = if is_open && !disabled {
            palette.accent
        } else {
            palette.text_secondary
        };
        let trigger = Button::new(key.clone())
            .debug_selector(|| "model-picker".into())
            .ghost()
            .h(px(28.))
            .px_2()
            .min_w_0()
            .when(self.full_width, |el| el.w_full())
            .rounded(RADIUS_CONTROL)
            .border_1()
            .border_color(palette.hairline)
            .bg(palette.soft_bg)
            .when(is_open && !disabled, |button| {
                button
                    .bg(palette.selected_bg())
                    .border_color(palette.accent)
                    .text_color(palette.accent)
            })
            .disabled(disabled)
            .tooltip(accessible.clone())
            .accessibility_label(accessible)
            .child(
                h_flex()
                    .min_w_0()
                    .gap_1()
                    .children(branding.map(|id| runner_icon(self.console, id, px(13.), cx)))
                    .child(
                        Label::new(model_title.to_owned())
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.))
                            .text_color(if disabled || is_open {
                                tone
                            } else {
                                palette.text_primary
                            }),
                    )
                    .children(effort.map(|level| {
                        Label::new(format!("· {level}"))
                            .flex_shrink_0()
                            .text_size(px(11.))
                            .text_color(tone)
                    }))
                    .children(speed.map(|label| {
                        Label::new(format!("· {label}"))
                            .flex_shrink_0()
                            .text_size(px(11.))
                            .text_color(tone)
                    }))
                    .child(chevron.size(px(11.)).flex_shrink_0().text_color(tone)),
            );
        let container = div()
            .relative()
            .min_w_0()
            .max_w_full()
            .when(self.full_width, |el| el.w_full())
            .when(!self.full_width, |el| el.max_w(px(280.)).self_start());
        if disabled {
            return container.child(trigger).into_any_element();
        }

        let runner = runner.expect("选择器可用时存在可用执行器");
        let switch_runner = self.allow_runner_switch && runners.len() > 1;
        let controller = PickerController {
            key,
            state: self.state,
            view: cx.weak_entity(),
            selection: self.selection,
            allow_default: self.allow_default,
            change: Rc::new(on_change),
            runners: Rc::new(runners.into_iter().cloned().collect()),
        };
        let opening = controller.clone();
        let initial_runner = runner.id.clone();
        let initial_model = controller.preview_model(runner);
        let composer = self.composer.map(str::to_owned);
        let trigger = trigger.on_click(cx.listener(move |view, _, window, cx| {
            if view
                .model_picker
                .as_ref()
                .is_some_and(|open| open.key == opening.key)
            {
                view.close_model_picker(window, cx, true);
                return;
            }
            view.close_model_picker(window, cx, false);
            let previous_focus = window.focused(cx);
            let focus = cx.focus_handle();
            focus.focus(window, cx);
            let mut menu = PickerMenu {
                key: opening.key.clone(),
                focus,
                previous_focus,
                runner: initial_runner.clone(),
                model: initial_model.clone(),
                column: usize::from(!switch_runner),
                option: 0,
                scroll: Default::default(),
                hovered: None,
                rendered: false,
            };
            menu.option = opening.selected_option(&menu);
            let first = menu.column;
            for column in first..=2 {
                menu.column = column;
                opening.scroll_to_cursor(&mut menu);
            }
            menu.column = first;
            *opening.state.0.borrow_mut() = Some(menu);
            view.model_picker = Some(OpenModelPicker {
                key: opening.key.clone(),
                state: opening.state.clone(),
                composer: composer.clone(),
            });
            view.set_overlay_open(opening.key.clone(), true, cx);
            cx.notify();
        }));
        let mut element = container.child(trigger);
        if let Some(menu) = controller
            .state
            .0
            .borrow_mut()
            .as_mut()
            .filter(|menu| menu.key == controller.key)
        {
            menu.rendered = true;
            let Some(runner) = controller.runner(&menu.runner) else {
                menu.rendered = false;
                return element.into_any_element();
            };
            let model = menu.model.as_deref().filter(|model| {
                runner
                    .detected_models
                    .iter()
                    .any(|candidate| candidate == model)
            });
            let popup = controller.popup(
                self.console,
                runner,
                model,
                menu,
                switch_runner,
                palette,
                [
                    self.right_panel_triggers.cloned(),
                    self.popover_triggers.cloned(),
                ],
                cx,
            );
            element = element.child(popup);
        }
        element.into_any_element()
    }
}

#[derive(Clone)]
struct PickerController {
    key: SharedString,
    state: PickerState,
    view: WeakEntity<TetherWindow>,
    selection: DraftOptions,
    allow_default: bool,
    change: Change,
    runners: Rc<Vec<RunnerInfo>>,
}

impl PickerController {
    fn runner(&self, id: &str) -> Option<&RunnerInfo> {
        self.runners.iter().find(|runner| runner.id == id)
    }

    fn preview_model(&self, runner: &RunnerInfo) -> Option<String> {
        if self
            .selection
            .runner_id
            .as_deref()
            .is_none_or(|id| id == runner.id)
        {
            if let Some(model) = self
                .selection
                .model
                .as_ref()
                .filter(|model| runner.detected_models.contains(model))
            {
                return Some(model.clone());
            }
            if self.allow_default && self.selection.model.is_none() {
                return None;
            }
        }
        runner
            .default_model
            .as_ref()
            .filter(|model| runner.detected_models.contains(model))
            .or_else(|| runner.detected_models.first())
            .cloned()
    }

    fn choices(&self, menu: &PickerMenu, column: usize) -> Vec<Choice> {
        let Some(runner) = self.runner(&menu.runner) else {
            return Vec::new();
        };
        match column {
            0 => self
                .runners
                .iter()
                .map(|runner| Choice::Runner(runner.id.clone()))
                .collect(),
            1 => self
                .allow_default
                .then_some(Choice::Model(None))
                .into_iter()
                .chain(
                    runner
                        .detected_models
                        .iter()
                        .cloned()
                        .map(|model| Choice::Model(Some(model))),
                )
                .collect(),
            _ => {
                let model = menu.model.as_deref();
                if model.is_none() && !self.allow_default {
                    return Vec::new();
                }
                let levels = runner.thinking_levels_for(model);
                let tiers = runner.service_tiers_for(model);
                (self.allow_default && !levels.is_empty())
                    .then_some(Choice::Thinking(None))
                    .into_iter()
                    .chain(
                        levels
                            .iter()
                            .cloned()
                            .map(|level| Choice::Thinking(Some(level))),
                    )
                    .chain((self.allow_default && !tiers.is_empty()).then_some(Choice::Speed(None)))
                    .chain(
                        tiers
                            .iter()
                            .map(|tier| Choice::Speed(Some(tier.id.clone()))),
                    )
                    .collect()
            }
        }
    }

    fn index(&self, menu: &PickerMenu, choices: &[Choice]) -> usize {
        match menu.column {
            0 => choices
                .iter()
                .position(|choice| matches!(choice, Choice::Runner(id) if *id == menu.runner))
                .unwrap_or(0),
            1 => choices
                .iter()
                .position(|choice| matches!(choice, Choice::Model(model) if *model == menu.model))
                .unwrap_or(0),
            _ => menu.option.min(choices.len().saturating_sub(1)),
        }
    }

    fn scroll_to_cursor(&self, menu: &mut PickerMenu) {
        let choices = self.choices(menu, menu.column);
        if let Some(choice) = choices.get(self.index(menu, &choices)) {
            let mut index = self.index(menu, &choices);
            if menu.column == 2 {
                // 档位栏的每个分组标题也占据一个滚动子项。
                index += usize::from(
                    matches!(choice, Choice::Speed(_))
                        && matches!(choices.first(), Some(Choice::Thinking(_))),
                ) + 1;
            }
            menu.scroll[menu.column].scroll_to_item(index);
        }
    }

    fn highlight(&self, menu: &mut PickerMenu, choice: &Choice) {
        menu.column = choice.column();
        match choice {
            Choice::Runner(id) if menu.runner != *id => {
                menu.runner = id.clone();
                menu.model = self
                    .runner(id)
                    .and_then(|runner| self.preview_model(runner));
                menu.scroll[1] = ScrollHandle::new();
                menu.scroll[2] = ScrollHandle::new();
                let column = menu.column;
                menu.column = 1;
                self.scroll_to_cursor(menu);
                menu.column = column;
            }
            Choice::Model(model) if menu.model != *model => {
                menu.model = model.clone();
                menu.scroll[2] = ScrollHandle::new();
            }
            Choice::Thinking(_) | Choice::Speed(_) => {
                if let Some(index) = self.choices(menu, 2).iter().position(|item| item == choice) {
                    menu.option = index;
                }
            }
            _ => {}
        }
        if menu.column != 2 {
            menu.option = self.selected_option(menu);
        }
    }

    fn selected_option(&self, menu: &PickerMenu) -> usize {
        let Some(runner) = self.runner(&menu.runner) else {
            return 0;
        };
        let selection = self.for_model(runner, menu.model.as_deref(), false);
        self.choices(menu, 2)
            .iter()
            .position(|choice| match choice {
                Choice::Thinking(level) => *level == selection.thinking_level,
                Choice::Speed(tier) => *tier == selection.service_tier,
                _ => false,
            })
            .unwrap_or(0)
    }

    fn for_model(
        &self,
        runner: &RunnerInfo,
        model: Option<&str>,
        confirm_model: bool,
    ) -> DraftOptions {
        if let Some(model) = model {
            let same = self
                .selection
                .runner_id
                .as_deref()
                .is_none_or(|id| id == runner.id)
                && self.selection.model.as_deref() == Some(model);
            if same && !confirm_model {
                return DraftOptions {
                    runner_id: Some(runner.id.clone()),
                    ..self.selection.clone()
                };
            }
            let mut selection = DraftOptions {
                model: Some(model.to_owned()),
                ..self.selection.clone()
            }
            .for_runner(runner);
            if selection.thinking_level.is_none() {
                selection.thinking_level = runner
                    .default_thinking_level_for(Some(model))
                    .map(str::to_owned)
                    .or_else(|| runner.thinking_levels_for(Some(model)).first().cloned());
            }
            if selection.service_tier.is_none() {
                selection.service_tier = runner
                    .service_tiers_for(Some(model))
                    .first()
                    .map(|tier| tier.id.clone());
            }
            selection
        } else {
            DraftOptions {
                runner_id: Some(runner.id.clone()),
                model: None,
                thinking_level: self
                    .selection
                    .thinking_level
                    .as_ref()
                    .filter(|level| runner.thinking_levels_for(None).contains(level))
                    .cloned(),
                service_tier: self
                    .selection
                    .service_tier
                    .as_ref()
                    .filter(|id| {
                        runner
                            .service_tiers_for(None)
                            .iter()
                            .any(|tier| &tier.id == *id)
                    })
                    .cloned(),
            }
        }
    }

    fn accept(&self, choice: &Choice, window: &mut Window, cx: &mut App) {
        let (selection, close) = {
            let mut state = self.state.0.borrow_mut();
            let Some(menu) = state.as_mut() else { return };
            menu.hovered = None;
            self.highlight(menu, choice);
            let Some(runner) = self.runner(&menu.runner) else {
                return;
            };
            match choice {
                Choice::Runner(_) => {
                    menu.column = 1;
                    self.scroll_to_cursor(menu);
                    drop(state);
                    let _ = self.view.update(cx, |_, cx| cx.notify());
                    return;
                }
                Choice::Model(model) => (self.for_model(runner, model.as_deref(), true), true),
                Choice::Thinking(level) => {
                    let mut selection = self.for_model(runner, menu.model.as_deref(), false);
                    selection.thinking_level = level.clone();
                    (selection, true)
                }
                Choice::Speed(tier) => {
                    let mut selection = self.for_model(runner, menu.model.as_deref(), false);
                    selection.service_tier = tier.clone();
                    (selection, false)
                }
            }
        };
        let _ = self.view.update(cx, |view, cx| {
            if close {
                view.close_model_picker(window, cx, true);
            }
            (self.change)(view, selection, cx);
            cx.notify();
        });
    }

    fn keyboard(&self, key: &str, geometry: MenuGeometry, window: &mut Window, cx: &mut App) {
        if !matches!(key, "up" | "down" | "left" | "right" | "enter") {
            return;
        }
        let choice = {
            let mut state = self.state.0.borrow_mut();
            let Some(menu) = state.as_mut() else { return };
            menu.hovered = None;
            match key {
                "enter" => {
                    let choices = self.choices(menu, menu.column);
                    choices.get(self.index(menu, &choices)).cloned()
                }
                "up" | "down" => {
                    let choices = self.choices(menu, menu.column);
                    let index = self.index(menu, &choices);
                    if !choices.is_empty() {
                        let next = if key == "up" {
                            index + choices.len() - 1
                        } else {
                            index + 1
                        };
                        self.highlight(menu, &choices[next % choices.len()]);
                        self.scroll_to_cursor(menu);
                    }
                    None
                }
                _ => {
                    let forward = (key == "right") != geometry.left;
                    let next = if forward {
                        (menu.column + 1).min(2)
                    } else {
                        menu.column.saturating_sub(1)
                    };
                    if next >= geometry.first && next <= geometry.last {
                        menu.column = next;
                        self.scroll_to_cursor(menu);
                    }
                    None
                }
            }
        };
        if let Some(choice) = choice {
            self.accept(&choice, window, cx);
        } else {
            let _ = self.view.update(cx, |_, cx| cx.notify());
        }
        cx.stop_propagation();
        window.prevent_default();
    }

    fn hover(&self, choice: &Choice, entered: bool, cx: &mut App) {
        let mut state = self.state.0.borrow_mut();
        let Some(menu) = state.as_mut() else { return };
        if !entered {
            if menu
                .hovered
                .as_ref()
                .is_some_and(|(pending, _)| pending == choice)
            {
                menu.hovered = None;
            }
            return;
        }
        let controller = self.clone();
        let choice = choice.clone();
        // 跨栏时短暂经过的行在指针离开后取消预览，保留原下级栏。
        let timer = cx.background_executor().timer(Duration::from_millis(110));
        menu.hovered = Some((
            choice.clone(),
            cx.spawn(async move |cx| {
                timer.await;
                let _ = controller.view.update(cx, |_, cx| {
                    if let Some(menu) = controller.state.0.borrow_mut().as_mut() {
                        controller.highlight(menu, &choice);
                        cx.notify();
                    }
                });
            }),
        ));
    }

    #[allow(clippy::too_many_arguments)]
    fn popup(
        &self,
        console: &ConsoleState,
        runner: &RunnerInfo,
        model: Option<&str>,
        menu: &PickerMenu,
        switch_runner: bool,
        palette: Palette,
        triggers: [Option<OverlayTriggers>; 2],
        cx: &App,
    ) -> AnyElement {
        let first = usize::from(!switch_runner);
        let choices = self.choices(menu, 2);
        let last = if choices.is_empty() { 1 } else { 2 };
        let focus = menu.focus.clone();
        let controller = self.clone();
        let selected = self.for_model(runner, model, false);
        // 用整个目录估算共同高度，让向上展开时的父栏也不随下级内容跳动。
        let model_count = self
            .runners
            .iter()
            .map(|runner| runner.detected_models.len())
            .max()
            .unwrap_or(0)
            + usize::from(self.allow_default);
        let option_height = self
            .runners
            .iter()
            .flat_map(|runner| {
                self.allow_default
                    .then_some(None)
                    .into_iter()
                    .chain(
                        runner
                            .detected_models
                            .iter()
                            .map(|model| Some(model.as_str())),
                    )
                    .map(|model| {
                        let effort = runner.thinking_levels_for(model).len();
                        let speed = runner.service_tiers_for(model);
                        let mut height = 0.;
                        if effort > 0 {
                            height +=
                                24. + ((effort + usize::from(self.allow_default)) as f32) * 30.;
                        }
                        if !speed.is_empty() {
                            height += 26. + if self.allow_default { 30. } else { 0. };
                            height += speed
                                .iter()
                                .map(|tier| if tier.description.is_some() { 48. } else { 30. })
                                .sum::<f32>();
                        }
                        height
                    })
            })
            .fold(0., f32::max);
        let height = px(10.
            + option_height
                .max(46. * model_count as f32)
                .max(30. * self.runners.len() as f32));
        let columns: Vec<_> = (first..=last)
            .map(|column| {
                let entries = self.choices(menu, column);
                let cursor = (menu.column == column).then(|| self.index(menu, &entries));
                let rows = entries
                    .into_iter()
                    .map(|choice| {
                        let row = match &choice {
                            Choice::Runner(id) => {
                                let item = self.runner(id).unwrap();
                                PickerRow {
                                    label: item.display_name.clone(),
                                    icon: Some(runner_icon(console, id, px(14.), cx)),
                                    selected: id == &menu.runner,
                                    child_menu: true,
                                    ..PickerRow::default()
                                }
                            }
                            Choice::Model(model_id) => {
                                let row_model = model_id.as_deref();
                                let selection = self.for_model(runner, row_model, false);
                                let levels = runner.thinking_levels_for(row_model);
                                let tiers = runner.service_tiers_for(row_model);
                                let tier = selection
                                    .service_tier
                                    .as_deref()
                                    .or_else(|| runner.default_service_tier_for(row_model));
                                let show_explicit = self.allow_default
                                    && self
                                        .selection
                                        .runner_id
                                        .as_deref()
                                        .is_none_or(|id| id == runner.id)
                                    && self.selection.model.as_deref() == row_model
                                    && self.selection.service_tier.is_some();
                                let badge = speed_label(runner, row_model, tier, show_explicit);
                                let detail = selection
                                    .thinking_level
                                    .as_deref()
                                    .or_else(|| runner.default_thinking_level_for(row_model))
                                    .or_else(|| levels.first().map(String::as_str))
                                    .map(thinking_label)
                                    .or_else(|| {
                                        if row_model.is_none() && badge.is_none() {
                                            tiers
                                                .iter()
                                                .find(|option| Some(option.id.as_str()) == tier)
                                                .or_else(|| tiers.first())
                                                .map(|option| option.label.as_str())
                                        } else {
                                            None
                                        }
                                    });
                                PickerRow {
                                    label: row_model
                                        .map_or("使用默认模型", |id| {
                                            runner.model_display_name(id)
                                        })
                                        .to_owned(),
                                    detail: detail.map(str::to_owned),
                                    badge: badge.map(str::to_owned),
                                    selected: row_model == model,
                                    child_menu: !levels.is_empty() || !tiers.is_empty(),
                                    ..PickerRow::default()
                                }
                            }
                            Choice::Thinking(level) => PickerRow {
                                label: level
                                    .as_deref()
                                    .map_or("使用默认值", thinking_label)
                                    .to_owned(),
                                checked: selected.thinking_level == *level,
                                ..PickerRow::default()
                            },
                            Choice::Speed(tier) => {
                                let item = runner
                                    .service_tiers_for(model)
                                    .iter()
                                    .find(|option| Some(&option.id) == tier.as_ref());
                                PickerRow {
                                    label: item.map_or("使用默认值", |item| &item.label).to_owned(),
                                    detail: item.and_then(|item| item.description.clone()),
                                    checked: selected.service_tier == *tier,
                                    ..PickerRow::default()
                                }
                            }
                        };
                        (choice, row)
                    })
                    .collect::<Vec<_>>();
                (rows, cursor, menu.scroll[column].clone())
            })
            .collect();

        canvas(
            move |bounds, window, cx| {
                let viewport = window.viewport_size();
                let geometry = MenuGeometry::new(bounds, viewport, first, last, height);
                let keyboard = controller.clone();
                let outside = controller.clone();
                let column_count = columns.len();
                let popup = h_flex()
                    .id("model-picker-menu")
                    .debug_selector(|| "model-picker-menu".into())
                    .track_focus(&focus)
                    .items_stretch()
                    .when(geometry.left, |el| el.flex_row_reverse())
                    .rounded(RADIUS_CARD)
                    .bg(palette.surface_bg)
                    .h(geometry.height + px(2.))
                    .occlude()
                    .on_key_down(move |event, window, cx| {
                        keyboard.keyboard(&event.keystroke.key, geometry, window, cx)
                    })
                    .on_mouse_down_out(move |event, window, cx| {
                        if !bounds.contains(&event.position) {
                            let _ = outside.view.update(cx, |view, cx| {
                                if view
                                    .model_picker
                                    .as_ref()
                                    .is_some_and(|open| open.key == outside.key)
                                {
                                    view.close_model_picker(window, cx, true);
                                }
                            });
                        }
                    })
                    .children(columns.into_iter().enumerate().map(
                        |(i, (rows, cursor, scroll))| {
                            let column = first + i;
                            let selector = [
                                "model-picker-runners",
                                "model-picker-models",
                                "model-picker-options",
                            ][column];
                            let empty = rows.is_empty();
                            let mut heading = None;
                            let rows =
                                rows.into_iter()
                                    .enumerate()
                                    .flat_map(|(index, (choice, row))| {
                                        let section = match choice {
                                            Choice::Thinking(_) => Some("思考程度"),
                                            Choice::Speed(_) => Some("速度档位"),
                                            _ => None,
                                        };
                                        let header =
                                            section.filter(|_| section != heading).map(|section| {
                                                let header = v_flex()
                                                    .flex_shrink_0()
                                                    .when(heading.is_some(), |el| {
                                                        el.mt_1()
                                                            .pt_1()
                                                            .border_t_1()
                                                            .border_color(palette.hairline)
                                                    })
                                                    .child(
                                                        Label::new(section)
                                                            .id(section)
                                                            .px_2()
                                                            .py_1()
                                                            .text_xs()
                                                            .text_color(palette.text_secondary),
                                                    );
                                                heading = Some(section);
                                                header.into_any_element()
                                            });
                                        let hover = controller.clone();
                                        let hover_choice = choice.clone();
                                        let click = controller.clone();
                                        let row = row
                                            .render(
                                                &choice,
                                                index,
                                                cursor == Some(index),
                                                geometry.left,
                                                palette,
                                            )
                                            .on_hover(move |entered, _, cx| {
                                                hover.hover(&hover_choice, *entered, cx)
                                            })
                                            .on_click(move |_, window, cx| {
                                                click.accept(&choice, window, cx)
                                            })
                                            .into_any_element();
                                        header.into_iter().chain([row])
                                    });
                            v_flex()
                                .id(("model-picker-column", column))
                                .debug_selector(move || selector.into())
                                .role(Role::ListBox)
                                .aria_label(["执行器", "模型", "模型选项"][column])
                                .w(geometry.widths[column])
                                .max_h(geometry.height)
                                .min_h_0()
                                .flex_shrink_0()
                                .overflow_y_scroll()
                                .track_scroll(&scroll)
                                .p_1()
                                .children(rows)
                                .when(empty, |el| {
                                    el.child(
                                        Label::new("暂无可用模型")
                                            .text_sm()
                                            .text_color(palette.text_secondary)
                                            .p_2(),
                                    )
                                })
                                .when(i + 1 < column_count, |column| {
                                    column
                                        .border_color(palette.hairline)
                                        .when(geometry.left, |el| el.border_l_1())
                                        .when(!geometry.left, |el| el.border_r_1())
                                })
                        },
                    ));
                let above = geometry.origin.y <= bounds.top();
                let distance = if above {
                    bounds.top() - geometry.origin.y
                } else {
                    geometry.origin.y - bounds.bottom()
                };
                let offset = distance.min(px(6.)) * if above { 1. } else { -1. };
                let mut popup = super::motion::enter(
                    popup,
                    (
                        ElementId::from("model-picker-entrance"),
                        controller.key.clone(),
                    ),
                    std::time::Duration::from_millis(140),
                    point(px(0.), offset),
                    true,
                    cx,
                );
                for trigger in triggers.into_iter().flatten() {
                    popup = OverlayTrigger::wrap(popup, &trigger);
                }
                let mut overlay = deferred(
                    anchored()
                        .position(geometry.origin)
                        .anchor(geometry.anchor)
                        .snap_to_window_with_margin(px(MARGIN))
                        .child(popup),
                )
                .with_priority(4)
                .into_any_element();
                overlay.layout_as_root(viewport.map(AvailableSpace::Definite), window, cx);
                overlay.prepaint_at(Point::default(), window, cx);
            },
            |_, (), _, _| {},
        )
        .absolute()
        .inset_0()
        .into_any_element()
    }
}

#[derive(Clone, Copy)]
struct MenuGeometry {
    first: usize,
    last: usize,
    left: bool,
    origin: Point<Pixels>,
    anchor: Anchor,
    widths: [Pixels; 3],
    height: Pixels,
}

impl MenuGeometry {
    fn new(
        bounds: Bounds<Pixels>,
        viewport: Size<Pixels>,
        first: usize,
        last: usize,
        height: Pixels,
    ) -> Self {
        // 为可出现的档位栏预留宽度，悬停不同模型时前两栏保持原位。
        let preferred: f32 = COLUMNS[first..].iter().sum();
        let margin = px(MARGIN);
        let gap = px(GAP);
        let available = (viewport.width - margin * 2. - px(2.)).max(px(1.));
        let width: f32 = available.into();
        let scale = (width / preferred).min(1.);
        let width = px(preferred * scale) + px(2.);
        let left = viewport.width - bounds.left() - margin < width;
        let x = if left {
            bounds
                .right()
                .max(margin + width)
                .min(viewport.width - margin)
        } else {
            bounds
                .left()
                .max(margin)
                .min(viewport.width - margin - width)
        };
        let below = viewport.height - bounds.bottom() - margin - gap - px(2.);
        let above = bounds.top() - margin - gap - px(2.);
        let height = height.min(px(372.));
        let up = below < height && above > below;
        Self {
            first,
            last,
            left,
            widths: COLUMNS.map(|width| px(width * scale)),
            anchor: match (left, up) {
                (false, false) => Anchor::TopLeft,
                (true, false) => Anchor::TopRight,
                (false, true) => Anchor::BottomLeft,
                (true, true) => Anchor::BottomRight,
            },
            origin: point(
                x,
                if up {
                    bounds.top() - gap
                } else {
                    bounds.bottom() + gap
                },
            ),
            height: height.min(if up { above } else { below }).max(px(1.)),
        }
    }
}

#[derive(Default)]
struct PickerRow {
    label: String,
    detail: Option<String>,
    badge: Option<String>,
    icon: Option<AnyElement>,
    selected: bool,
    checked: bool,
    child_menu: bool,
}

impl PickerRow {
    fn render(
        self,
        choice: &Choice,
        index: usize,
        cursor: bool,
        left: bool,
        palette: Palette,
    ) -> Stateful<Div> {
        let selector = match choice {
            Choice::Runner(id) => format!("model-picker-runner:{id}"),
            Choice::Model(id) => format!("model-picker-model:{}", id.as_deref().unwrap_or("")),
            Choice::Thinking(id) => {
                format!("model-picker-thinking:{}", id.as_deref().unwrap_or(""))
            }
            Choice::Speed(id) => format!("model-picker-speed:{}", id.as_deref().unwrap_or("")),
        };
        // 档位的说明可换行，模型行的摘要保持一行。
        let wraps = matches!(choice, Choice::Speed(_));
        h_flex()
            .id(("model-picker-row", index))
            .debug_selector(|| selector)
            .role(Role::ListBoxOption)
            .aria_selected(self.selected || self.checked)
            .min_h(px(30.))
            .flex_shrink_0()
            .gap_1()
            .px_2()
            .py_1()
            .rounded(RADIUS_CONTROL)
            .cursor_pointer()
            .when(self.selected || cursor, |el| {
                el.bg(palette.selected_bg()).text_color(palette.accent)
            })
            .hover(|el| el.bg(palette.hover()))
            .children(self.icon)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(Label::new(self.label).text_sm().truncate())
                    .children(self.detail.map(|detail| {
                        Label::new(detail)
                            .text_xs()
                            .text_color(palette.text_secondary)
                            .when(!wraps, |label| label.truncate())
                    })),
            )
            .children(self.badge.map(|badge| speed_badge(&badge, palette)))
            .when(self.checked, |el| {
                el.child(
                    Icon::new(AppIcon::Check)
                        .size(px(13.))
                        .flex_shrink_0()
                        .text_color(palette.accent),
                )
            })
            .when(self.child_menu, |el| {
                el.child(
                    Icon::new(if left {
                        IconName::ChevronLeft
                    } else {
                        IconName::ChevronRight
                    })
                    .size(px(12.))
                    .flex_shrink_0()
                    .text_color(palette.text_secondary),
                )
            })
    }
}

fn speed_label<'a>(
    runner: &'a RunnerInfo,
    model: Option<&str>,
    tier: Option<&str>,
    show_explicit: bool,
) -> Option<&'a str> {
    let tier = tier?;
    if !show_explicit
        && matches!(tier, "default" | "standard")
        && runner.default_service_tier_for(model) == Some(tier)
    {
        return None;
    }
    runner
        .service_tiers_for(model)
        .iter()
        .find(|option| option.id == tier)
        .map(|option| option.label.as_str())
}

fn speed_badge(label: &str, palette: Palette) -> Div {
    div()
        .flex_shrink_0()
        .rounded(RADIUS_MICRO)
        .px_1()
        .bg(palette.soft_bg)
        .text_size(px(10.))
        .font_medium()
        .text_color(palette.text_secondary)
        .child(label.to_owned())
}

pub(super) fn thinking_label(level: &str) -> &str {
    match level {
        "low" => "低",
        "medium" => "中",
        "high" => "高",
        "xhigh" => "极高",
        "max" => "最高",
        "ultra" => "极限",
        level => level,
    }
}

pub(super) fn runner_icon(console: &ConsoleState, id: &str, size: Pixels, cx: &App) -> AnyElement {
    let palette = Palette::current(cx);
    if let Some(brand) = console.runner_brand(id).filter(|_| has_runner_icon(id)) {
        svg()
            .path(runner_icon_path(id))
            .size(size)
            .flex_shrink_0()
            .text_color(palette.runner_brand_color(brand))
            .into_any_element()
    } else {
        Icon::new(AppIcon::SquareTerminal)
            .size(size)
            .flex_shrink_0()
            .text_color(palette.text_secondary)
            .into_any_element()
    }
}

impl OpenModelPicker {
    pub(super) fn begin_frame(&self) {
        if let Some(menu) = self.state.0.borrow_mut().as_mut() {
            menu.rendered = false;
        }
    }

    pub(super) fn rendered(&self) -> bool {
        self.state
            .0
            .borrow()
            .as_ref()
            .is_some_and(|menu| menu.rendered)
    }
}

impl TetherWindow {
    pub(super) fn close_model_picker(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        restore: bool,
    ) -> bool {
        let Some(open) = self.model_picker.take() else {
            return false;
        };
        let menu = open.state.0.borrow_mut().take();
        self.set_overlay_open(open.key, false, cx);
        if let Some(PickerMenu {
            focus,
            previous_focus,
            ..
        }) = menu.filter(|_| restore)
        {
            let view = cx.weak_entity();
            window.defer(cx, move |window, cx| {
                let _ = view.update(cx, |view, cx| {
                    if view.model_picker.is_some() {
                        return;
                    }
                    if let Some(id) = &open.composer {
                        if view.composer_id() == Some(id.as_str()) {
                            view.focus_composer(window, cx);
                        }
                    } else if focus.is_focused(window) {
                        if let Some(previous) = previous_focus {
                            previous.focus(window, cx);
                        } else {
                            window.blur(cx);
                        }
                    }
                });
            });
        }
        cx.notify();
        true
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{point, px, size, Anchor, Bounds, Pixels};
    use std::collections::BTreeMap;
    use tether_core::{RunnerInfo, ServiceTierOption};

    use super::{speed_label, MenuGeometry, MARGIN};

    #[test]
    fn speed_labels_distinguish_explicit_standard_from_model_defaults() {
        let runner = RunnerInfo {
            default_model: Some("fast-model".into()),
            default_service_tier: Some("default".into()),
            model_default_service_tiers: BTreeMap::from([("fast-model".into(), "priority".into())]),
            service_tiers: vec![
                ServiceTierOption {
                    id: "default".into(),
                    label: "标准".into(),
                    description: None,
                },
                ServiceTierOption {
                    id: "priority".into(),
                    label: "Fast".into(),
                    description: None,
                },
            ],
            ..RunnerInfo::default()
        };
        assert_eq!(
            speed_label(&runner, None, Some("default"), false),
            Some("标准")
        );
        assert_eq!(
            speed_label(&runner, None, Some("priority"), false),
            Some("Fast")
        );
        assert_eq!(speed_label(&runner, None, None, true), None);
        assert_eq!(
            speed_label(&runner, Some("standard-model"), Some("default"), false),
            None
        );
        assert_eq!(
            speed_label(&runner, Some("standard-model"), Some("default"), true),
            Some("标准")
        );
    }

    #[test]
    fn menu_flips_as_a_chain_and_keeps_columns_stable_when_options_hide() {
        let viewport = size(px(820.), px(520.));
        let trigger = |x, y| Bounds::new(point(px(x), px(y)), size(px(120.), px(28.)));
        let top_left = MenuGeometry::new(trigger(56., 60.), viewport, 0, 2, px(260.));
        assert!(!top_left.left);
        assert_eq!(top_left.anchor, Anchor::TopLeft);
        assert_eq!(top_left.origin, point(px(56.), px(93.)));

        let bottom_right = trigger(680., 460.);
        let expanded = MenuGeometry::new(bottom_right, viewport, 0, 2, px(260.));
        let collapsed = MenuGeometry::new(bottom_right, viewport, 0, 1, px(260.));
        assert!(expanded.left);
        assert_eq!(expanded.anchor, Anchor::BottomRight);
        assert_eq!(expanded.origin, point(px(800.), px(455.)));
        assert_eq!(expanded.origin, collapsed.origin);
        assert_eq!(expanded.height, collapsed.height);

        let narrow =
            MenuGeometry::new(trigger(125., 95.), size(px(280.), px(220.)), 1, 2, px(260.));
        assert!(
            narrow.widths[1..].iter().copied().sum::<Pixels>() + px(2. + 2. * MARGIN) <= px(280.1)
        );
        assert!(narrow.height < px(100.));
    }
}
