use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::{Rc, Weak},
    sync::Arc,
    time::{Duration, Instant},
};

use gpui_kit::{
    base::{
        h_flex,
        motion::{spring, transition, MotionReveal, Presence, PresenceSample, Spring, Transition},
        set_reduce_motion_preference, ReduceMotionPreference, StyledExt, TestTextExt,
    },
    component::{
        button::{Button, ButtonCustomVariant, ButtonVariants},
        label::Label,
        ActiveTheme,
    },
    *,
};

use super::palette::Palette;

use tether_plugins::{PluginSlot, PluginSnapshot, PluginState, SurfaceMode};

const MORPH_DURATION: Duration = Duration::from_millis(230);
const CONTENT_WAIT: Duration = Duration::from_millis(120);

struct Presented {
    snapshot: Arc<PluginSnapshot>,
    entry: String,
    mode: SurfaceMode,
    slot: PluginSlot,
    viewport: Size<Pixels>,
    resizing: bool,
}

#[derive(Default, Clone, Copy)]
pub(super) struct Geometry {
    pub bounds: Bounds<Pixels>,
    pub radius: f32,
    // 浮卡在主岛内占位，面板在主岛外占位。两者之和才是正文让出的宽度。
    pub inside: Pixels,
    pub outside: Pixels,
    pub header_inset: Pixels,
}

pub(super) fn full_modal_bounds(viewport: Size<Pixels>) -> Bounds<Pixels> {
    let width = (viewport.width * 0.9).min(px(1360.));
    let height = viewport.height * 0.88;
    Bounds::new(
        point(
            (viewport.width - width) * 0.5,
            (viewport.height - height) * 0.5,
        ),
        size(width, height),
    )
}

struct TransitionFrame {
    start: Instant,
    preview_until: Instant,
    grab: Option<Geometry>,
    remaining: f32,
    switching: bool,
    from: Geometry,
    preview: Option<(Arc<PluginSnapshot>, PluginSlot, Task<()>)>,
}

#[derive(Default)]
pub(super) struct SurfaceMorph {
    last: Option<Presented>,
    frame: Option<TransitionFrame>,
    measured: Rc<Cell<Bounds<Pixels>>>,
    pub card_height: Rc<Cell<Pixels>>,
    pub geometry: Geometry,
    pub reset: bool,
}

impl SurfaceMorph {
    pub fn active(&self) -> bool {
        self.frame.is_some()
    }

    pub fn remaining(&self) -> f32 {
        self.frame.as_ref().map_or(0., |frame| frame.remaining)
    }

    pub fn content_opacity(&self) -> f32 {
        self.frame
            .as_ref()
            .filter(|frame| frame.switching && frame.preview.is_none() && frame.grab.is_none())
            .map_or(1., |frame| 1. - 0.22 * frame.remaining)
    }

    pub fn tracks_tab(&self, plugin: &str, entry: &str) -> bool {
        self.last
            .as_ref()
            .is_some_and(|last| last.snapshot.manifest.id == plugin && last.entry == entry)
    }

    pub fn record(&self, border: f32) -> impl IntoElement {
        let measured = self.measured.clone();
        canvas(
            move |bounds, _, _| measured.set(bounds.dilate(px(border))),
            |_, _, _, _| (),
        )
        .absolute()
        .inset_0()
    }

    pub fn preview(&self, id: &str, slot: PluginSlot) -> Option<&tether_plugins::UiNode> {
        let last = self.last.as_ref()?;
        let (snapshot, source, _) = self.frame.as_ref()?.preview.as_ref()?;
        (last.slot == slot && snapshot.manifest.id == id)
            .then(|| snapshot.views.get(source))
            .flatten()
    }

    // 只比较草稿门禁确认后实际显示的相邻两帧，拖动和后台标签不会改变形态。
    pub fn begin(
        &mut self,
        current: Option<(Arc<PluginSnapshot>, String, SurfaceMode)>,
        worker: bool,
        drag: Option<&super::ShellDrag>,
        window: &mut Window,
        cx: &mut Context<super::TetherWindow>,
    ) {
        use SurfaceMode::{Card, Panel, Tab};
        let viewport = window.viewport_size();
        let now = cx.background_executor().now();
        let resizing = drag.is_some_and(|d| {
            matches!(d.edge, super::Edge::Card { .. } | super::Edge::Panel { .. })
        });
        let previous = self.last.take();
        self.last = current.map(|(snapshot, entry, mode)| Presented {
            slot: snapshot
                .manifest
                .entries
                .header_actions
                .iter()
                .find(|a| a.id == entry)
                .map_or(mode.slot(), |a| a.surface_slot(mode)),
            snapshot,
            entry,
            mode,
            viewport,
            resizing,
        });
        self.reset = self.active();
        let Some((old, new)) = previous.as_ref().zip(self.last.as_ref()) else {
            self.frame = None;
            return;
        };
        if old.snapshot.manifest.id != new.snapshot.manifest.id
            || old.entry != new.entry
            || old.snapshot.restart_count != new.snapshot.restart_count
        {
            self.frame = None;
            return;
        }
        let changed = old.mode != new.mode;
        self.reset |= changed;
        let bounds = self.measured.get();
        if cx.reduce_motion()
            || viewport != old.viewport
            || drag.is_some_and(|d| d.edge == super::Edge::Sidebar)
            || new.snapshot.state != PluginState::Running
            || !new.snapshot.enabled
            || bounds.size.width <= px(0.)
        {
            self.frame = None;
            return;
        }
        let rebound = drag.is_none()
            && old.resizing
            && old.mode == new.mode
            && matches!(new.mode, Panel | Card);
        if changed || rebound {
            let from = Geometry {
                bounds,
                ..self.geometry
            };
            self.reset = true;
            if changed {
                self.card_height.set(px(0.));
            }
            let wait = if new.mode == Tab {
                MORPH_DURATION
            } else {
                CONTENT_WAIT
            };
            let preview = if changed
                && worker
                && !new.snapshot.manifest.webview_owns(new.slot)
                && !new.snapshot.views.contains_key(&new.slot)
                && old.snapshot.views.contains_key(&old.slot)
            {
                let timer = cx.background_executor().timer(wait);
                let view = cx.weak_entity();
                let task = window.spawn(cx, async move |cx| {
                    timer.await;
                    let _ = view.update(cx, |_, cx| cx.notify());
                });
                Some((old.snapshot.clone(), old.slot, task))
            } else {
                None
            };
            self.frame = Some(TransitionFrame {
                start: now,
                preview_until: now + wait,
                switching: changed,
                grab: None,
                from,
                remaining: 1.,
                preview,
            });
        }
        if let Some(frame) = &mut self.frame {
            let slot = new.slot;
            if now >= frame.preview_until
                || !worker
                || new.snapshot.views.contains_key(&slot)
                || old.snapshot.render_generations.get(&slot)
                    != new.snapshot.render_generations.get(&slot)
            {
                frame.preview = None;
            }
            // 手柄接管最后一次实际绘制的壳体。位移始终相对按下时的几何，
            // 不叠加前一帧的位移，按住超过动画时长也不会自动跳到终点。
            if let Some(drag) = drag.filter(|_| new.mode != Tab) {
                let origin = *frame.grab.get_or_insert(Geometry {
                    bounds,
                    ..self.geometry
                });
                frame.from = origin;
                match drag.edge {
                    super::Edge::Card { .. } | super::Edge::Panel { .. } => {
                        let delta = px(drag.visual() - drag.initial);
                        frame.from.bounds.origin.x -= delta;
                        frame.from.bounds.size.width += delta;
                        // 卡片和面板切换的中间帧可能同时有内外占位，只分摊一次位移。
                        let reserved = origin.inside + origin.outside;
                        if reserved > px(0.) {
                            let scale = (reserved + delta).max(px(0.)) / reserved;
                            frame.from.outside = origin.outside * scale;
                            frame.from.inside = origin.inside * scale;
                        }
                        if origin.header_inset > px(0.) {
                            frame.from.header_inset = (origin.header_inset + delta).max(px(0.));
                        }
                    }
                    super::Edge::Morph { from, .. } => {
                        let delta = px(drag.visual());
                        frame.from.bounds.size.height = if from == Card {
                            origin.bounds.size.height + delta
                        } else {
                            (origin.bounds.size.height - delta).max(px(18.))
                        };
                    }
                    super::Edge::Sidebar => unreachable!(),
                }
                frame.remaining = 1.;
                return;
            }
            if frame.grab.take().is_some() {
                frame.from = Geometry {
                    bounds,
                    ..self.geometry
                };
                frame.start = now;
            }
            let elapsed = now.saturating_duration_since(frame.start);
            if elapsed >= MORPH_DURATION {
                self.frame = None;
            } else {
                let t = elapsed.as_secs_f32() / MORPH_DURATION.as_secs_f32();
                // 起止速度都为零，松手和反向切换从实绘矩形连续过渡。
                frame.remaining = (1. - t).powi(5) * (1. + 5. * t);
                window.request_animation_frame();
            }
        }
    }

    pub fn sample(&mut self, target: Geometry) {
        let Some(frame) = &self.frame else {
            self.geometry = target;
            return;
        };
        if !frame.switching
            && frame.grab.is_none()
            && frame.from.bounds == target.bounds
            && frame.from.inside == target.inside
            && frame.from.outside == target.outside
        {
            self.frame = None;
            self.geometry = target;
            return;
        }
        if frame.remaining == 1. {
            self.geometry = frame.from;
            return;
        }
        let remaining = frame.remaining;
        let mix = |a: Pixels, b: Pixels| b + (a - b) * remaining;
        let a = frame.from;
        let b = target.bounds;
        self.geometry = Geometry {
            bounds: Bounds::new(
                point(mix(a.bounds.left(), b.left()), mix(a.bounds.top(), b.top())),
                size(
                    mix(a.bounds.size.width, b.size.width),
                    mix(a.bounds.size.height, b.size.height),
                ),
            ),
            radius: target.radius + (a.radius - target.radius) * remaining,
            inside: mix(a.inside, target.inside),
            outside: mix(a.outside, target.outside),
            header_inset: mix(a.header_inset, target.header_inset),
        };
    }
}

pub(super) const HOVER: Duration = Duration::from_millis(120);
const LOOP_INTERVAL: Duration = Duration::from_nanos(1_000_000_000 / 24 + 1);

pub(super) fn apply_preference(reduced: bool, cx: &mut App) {
    if reduced {
        for clock in cx
            .default_global::<WindowLoopClocks>()
            .0
            .drain()
            .filter_map(|(_, clock)| clock.upgrade())
        {
            clock.cancel();
        }
    }
    set_reduce_motion_preference(
        if reduced {
            ReduceMotionPreference::Reduce
        } else {
            ReduceMotionPreference::Allow
        },
        cx,
    );
}

pub(super) fn press_offset(
    id: impl Into<ElementId>,
    down: bool,
    window: &mut Window,
    cx: &mut App,
) -> Pixels {
    if cx.reduce_motion() {
        return px(0.);
    }
    spring(
        id.into(),
        if down { px(1.5) } else { px(0.) },
        Spring::new(Duration::from_millis(190)).with_damping(0.72),
        window,
        cx,
    )
}

pub(super) fn shake(el: Div, id: impl Into<ElementId>, cx: &App) -> AnyElement {
    if cx.reduce_motion() {
        return el.into_any_element();
    }
    el.with_animation(id, Animation::new(Duration::from_millis(250)), |el, t| {
        let x = (t * std::f32::consts::TAU * 3.).sin() * (1. - t) * 4.;
        el.relative().left(px(x))
    })
    .into_any_element()
}

pub(super) fn surface_color(
    id: impl Into<ElementId>,
    target: Hsla,
    window: &mut Window,
    cx: &mut App,
) -> Hsla {
    if cx.reduce_motion() {
        return target;
    }
    transition(
        id.into(),
        target,
        Transition::new(HOVER).easing(cx.theme().motion_tokens().easing_move.clone()),
        window,
        cx,
    )
}

pub(super) fn presence(
    id: impl Into<ElementId>,
    visible: bool,
    duration: Duration,
    window: &mut Window,
    cx: &mut App,
) -> PresenceSample {
    let id = id.into();
    let mounted = window.use_keyed_state((id.clone(), "mounted"), cx, |_, _| false);
    let was_mounted = *mounted.read(cx);
    let easing = cx.theme().motion_tokens().easing_enter.clone();
    let duration = if cx.reduce_motion() || (!visible && !was_mounted) {
        Duration::ZERO
    } else {
        duration
    };
    let sample = Presence::new(id, visible)
        .transition(Transition::new(duration).easing(easing))
        .sample(window, cx);
    if was_mounted != sample.should_render() {
        mounted.update(cx, |mounted, _| *mounted = sample.should_render());
    }
    sample
}

pub(super) fn reveal(
    id: impl Into<ElementId>,
    progress: f32,
    child: impl IntoElement,
) -> AnyElement {
    if progress >= 1. {
        child.into_any_element()
    } else {
        MotionReveal::new(id, progress, child.into_any_element()).into_any_element()
    }
}

pub(super) fn moving_surface<T: Styled>(el: T, progress: f32) -> T {
    // GPUI 在绘制时还会乘一次元素透明度。
    let shadow_alpha = if progress > 0. {
        0.22 * progress.powi(3) / progress
    } else {
        0.
    };
    let shadow = BoxShadow::new(px(0.), px(8.), black().opacity(shadow_alpha)).blur_radius(px(24.));
    el.opacity(progress).shadow(vec![shadow])
}

pub(super) fn enter<T: IntoElement + Styled + 'static>(
    el: T,
    id: impl Into<ElementId>,
    duration: Duration,
    offset: Point<Pixels>,
    shadow: bool,
    cx: &App,
) -> AnyElement {
    if cx.reduce_motion() {
        return if shadow { moving_surface(el, 1.) } else { el }.into_any_element();
    }
    let easing = cx.theme().motion_tokens().easing_enter.clone();
    el.with_animation(
        id,
        Animation::new(duration).with_easing(move |delta| easing.sample(delta)),
        move |el, progress| {
            let el = el
                .relative()
                .left(offset.x * (1. - progress))
                .top(offset.y * (1. - progress));
            if shadow {
                moving_surface(el, progress)
            } else {
                el.opacity(progress)
            }
        },
    )
    .into_any_element()
}

pub(super) fn chevron(
    id: impl Into<ElementId>,
    expanded: bool,
    window: &mut Window,
    cx: &mut App,
) -> Svg {
    rotate_chevron(id, if expanded { 90. } else { 0. }, window, cx)
}

pub(super) fn rotate_chevron(
    id: impl Into<ElementId>,
    target: f32,
    window: &mut Window,
    cx: &mut App,
) -> Svg {
    use gpui_kit::assets::IconNamed;

    let angle = transition(
        id.into(),
        target,
        Transition::new(cx.theme().motion_tokens().duration_fast)
            .easing(cx.theme().motion_tokens().easing_move.clone()),
        window,
        cx,
    );
    svg()
        .path(crate::icons::AppIcon::ChevronRight.path())
        .with_transformation(Transformation::rotate(radians(
            angle * std::f32::consts::PI / 180.,
        )))
}

#[derive(Default)]
struct WindowLoopClocks(HashMap<WindowId, Weak<LoopClock>>);

impl Global for WindowLoopClocks {}

pub(super) struct LoopClock {
    start: Instant,
    sample: Cell<Duration>,
    needed: Cell<bool>,
    last_refresh: Cell<Option<Instant>>,
    pending: RefCell<Option<Task<()>>>,
    #[cfg(test)]
    refreshes: Cell<usize>,
}

impl LoopClock {
    pub fn begin_frame(window: &mut Window, cx: &mut App) -> Option<Rc<Self>> {
        if cx.reduce_motion() {
            return None;
        }
        let now = cx.background_executor().now();
        let clock = window
            .use_keyed_state("window-loop-clock", cx, |_, _| {
                Rc::new(Self {
                    start: now,
                    sample: Cell::default(),
                    needed: Cell::default(),
                    last_refresh: Cell::default(),
                    pending: RefCell::default(),
                    #[cfg(test)]
                    refreshes: Cell::default(),
                })
            })
            .read(cx)
            .clone();
        let clocks = &mut cx.default_global::<WindowLoopClocks>().0;
        clocks.retain(|_, clock| clock.strong_count() > 0);
        clocks.insert(window.window_handle().window_id(), Rc::downgrade(&clock));
        clock.needed.set(false);
        let elapsed = now.saturating_duration_since(clock.start);
        let since_tick = elapsed.as_nanos() % LOOP_INTERVAL.as_nanos();
        clock
            .sample
            .set(elapsed - Duration::from_nanos(since_tick as u64));
        Some(clock)
    }

    fn current(window: &Window, cx: &App) -> Option<Rc<Self>> {
        if cx.reduce_motion() {
            return None;
        }
        cx.try_global::<WindowLoopClocks>()?
            .0
            .get(&window.window_handle().window_id())?
            .upgrade()
    }

    pub fn register(window: &Window, cx: &App) -> bool {
        let Some(clock) = Self::current(window, cx) else {
            return false;
        };
        clock.needed.set(true);
        true
    }

    fn cancel(&self) {
        self.pending.borrow_mut().take();
        self.last_refresh.set(None);
    }

    pub fn finish_frame(self: &Rc<Self>, window: &Window, cx: &App) {
        if !self.needed.get() || cx.reduce_motion() {
            self.cancel();
        } else if self.pending.borrow().is_none() {
            let now = cx.background_executor().now();
            let delay = self.last_refresh.get().map_or(LOOP_INTERVAL, |last| {
                LOOP_INTERVAL.saturating_sub(now.saturating_duration_since(last))
            });
            let clock = Rc::downgrade(self);
            let timer = cx.background_executor().timer(delay);
            *self.pending.borrow_mut() = Some(window.spawn(cx, async move |cx| {
                timer.await;
                let Some(clock) = clock.upgrade() else { return };
                let _ = cx.update(|window, cx| {
                    // 把任务保留到本次刷新完成，下一帧才允许安排后续 tick。
                    let _completed = clock.pending.borrow_mut().take();
                    if clock.needed.get() && !cx.reduce_motion() {
                        clock.last_refresh.set(Some(cx.background_executor().now()));
                        #[cfg(test)]
                        clock.refreshes.set(clock.refreshes.get() + 1);
                        window.refresh();
                    }
                });
            }));
        }
    }
}

#[derive(IntoElement)]
struct LoopAnimation<F: FnOnce(f32) -> AnyElement + 'static> {
    restart: Option<ElementId>,
    duration: Duration,
    render: F,
}

impl<F> RenderOnce for LoopAnimation<F>
where
    F: FnOnce(f32) -> AnyElement + 'static,
{
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let clock = LoopClock::current(window, cx);
        let phase = clock.as_ref().map_or(0., |clock| {
            let sample = clock.sample.get();
            let elapsed = if let Some(id) = self.restart {
                let start = window.use_keyed_state(id, cx, |_, _| sample);
                sample.saturating_sub(*start.read(cx))
            } else {
                sample
            };
            (elapsed.as_nanos() % self.duration.as_nanos()) as f32 / self.duration.as_nanos() as f32
        });
        LoopElement {
            child: (self.render)(phase),
            clock,
        }
    }
}

struct LoopElement {
    child: AnyElement,
    clock: Option<Rc<LoopClock>>,
}

impl Element for LoopElement {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(clock) = &self.clock {
            if window.content_mask().bounds.intersects(&bounds) && !bounds.is_empty() {
                clock.needed.set(true);
            }
        }
        self.child.prepaint(window, cx);
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.paint(window, cx);
    }
}

pub(super) fn looping(
    restart: Option<ElementId>,
    duration: Duration,
    render: impl FnOnce(f32) -> AnyElement + 'static,
) -> AnyElement {
    LoopAnimation {
        restart,
        duration,
        render,
    }
    .into_any_element()
}

pub(super) fn pulse(el: Div, cx: &App) -> AnyElement {
    if cx.reduce_motion() {
        el.into_any_element()
    } else {
        looping(None, Duration::from_millis(1800), move |phase| {
            el.opacity(0.58 + 0.42 * (0.5 - 0.5 * (phase * std::f32::consts::TAU).cos()))
                .into_any_element()
        })
    }
}

#[derive(Default)]
struct SegmentGeometry {
    origin: Cell<Point<Pixels>>,
    target: Cell<Option<(Pixels, Pixels)>>,
}

pub(super) struct SegmentSlider {
    geometry: Option<Rc<SegmentGeometry>>,
    indicator: Option<(Pixels, Pixels)>,
}

impl SegmentSlider {
    pub fn new(
        id: impl Into<ElementId>,
        has_selection: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> Self {
        let id = id.into();
        let geometry = window
            .use_keyed_state((id.clone(), "segment-geometry"), cx, |_, _| {
                Rc::new(SegmentGeometry::default())
            })
            .read(cx)
            .clone();
        if !has_selection || cx.reduce_motion() {
            geometry.target.set(None);
            return Self {
                geometry: None,
                indicator: None,
            };
        }
        let spring = cx.theme().motion_tokens().spring_move;
        let indicator = geometry.target.get().map(|(left, width)| {
            (
                gpui_kit::base::motion::spring(
                    (id.clone(), "segment-left"),
                    left,
                    spring,
                    window,
                    cx,
                ),
                gpui_kit::base::motion::spring((id, "segment-width"), width, spring, window, cx),
            )
        });
        Self {
            geometry: Some(geometry),
            indicator,
        }
    }

    pub fn paints_selection(&self) -> bool {
        self.indicator.is_some()
    }

    pub fn track<T: ParentElement + Styled>(&self, mut track: T, palette: Palette) -> T {
        if let Some(geometry) = self.geometry.clone() {
            track = track.relative().child(
                canvas(
                    move |bounds, _, _| geometry.origin.set(bounds.origin),
                    |_, (), _, _| {},
                )
                .absolute()
                .inset_0(),
            );
        }
        if let Some((left, width)) = self.indicator {
            track = track.child(
                div()
                    .debug_selector(|| "segment-selection".into())
                    .absolute()
                    .left(left)
                    .top(px(2.))
                    .bottom(px(2.))
                    .w(width.max(px(0.)))
                    .rounded(super::palette::RADIUS_CONTROL)
                    .bg(palette.surface_bg)
                    .border_1()
                    .border_color(palette.segment_border()),
            );
        }
        track
    }

    pub fn segment<T: ParentElement + Styled>(&self, mut segment: T, selected: bool) -> T {
        if let Some(geometry) = self.geometry.clone().filter(|_| selected) {
            segment = segment.relative().child(
                canvas(
                    move |bounds, window, _| {
                        let target = (bounds.left() - geometry.origin.get().x, bounds.size.width);
                        if geometry.target.replace(Some(target)) != Some(target) {
                            window.request_animation_frame();
                        }
                    },
                    |_, (), _, _| {},
                )
                .absolute()
                .inset_0(),
            );
        }
        segment
    }
}

pub(super) fn pointer_state(
    id: ElementId,
    window: &mut Window,
    cx: &mut App,
) -> Entity<(bool, bool)> {
    window.use_keyed_state((id, "pointer"), cx, |_, _| (false, false))
}

pub(super) fn interactive_surface(
    el: Stateful<Div>,
    id: impl Into<ElementId>,
    idle: Hsla,
    hovered: Hsla,
    window: &mut Window,
    cx: &mut App,
) -> Stateful<Div> {
    let id = id.into();
    let state = pointer_state(id.clone(), window, cx);
    let (over, down) = *state.read(cx);
    let target = if down {
        hovered.blend(Palette::current(cx).hover())
    } else if over {
        hovered
    } else {
        idle
    };
    let color = surface_color((id, "surface-color"), target, window, cx);
    el.bg(color)
        .cursor_pointer()
        .on_hover({
            let state = state.clone();
            move |over, window, cx| {
                state.update(cx, |pointer, _| {
                    pointer.0 = *over;
                    if !over {
                        pointer.1 = false;
                    }
                });
                window.refresh();
            }
        })
        .on_mouse_down(MouseButton::Left, {
            let state = state.clone();
            move |_, window, cx| {
                state.update(cx, |pointer, _| pointer.1 = true);
                window.refresh();
            }
        })
        .on_mouse_up(MouseButton::Left, move |_, window, cx| {
            state.update(cx, |pointer, _| pointer.1 = false);
            window.refresh();
        })
}

pub(super) fn shimmer_text(
    value: SharedString,
    style: StyleRefinement,
    color: Hsla,
    cx: &App,
) -> AnyElement {
    if cx.reduce_motion() || value.is_empty() {
        return Label::new(value).refine_style(&style).into_any_element();
    }
    let highlight = color.blend(Palette::current(cx).text_primary.opacity(0.52));
    let length = value.chars().count() as f32;
    looping(None, Duration::from_millis(1700), move |progress| {
        let center = progress * (length + 4.) - 2.;
        let marks: Vec<_> = value
            .char_indices()
            .enumerate()
            .filter_map(|(index, (offset, ch))| {
                let amount = (1_f32 - (index as f32 - center).abs() / 2.).max(0.);
                (amount > 0.).then(|| {
                    (
                        offset..offset + ch.len_utf8(),
                        HighlightStyle {
                            color: Some(color.blend(highlight.opacity(amount))),
                            ..Default::default()
                        },
                    )
                })
            })
            .collect();
        div()
            .refine_style(&style)
            .test_text(value.clone())
            .child(StyledText::new(value).with_highlights(marks))
            .into_any_element()
    })
}

/// 由原生按钮处理键盘焦点、触发和无障碍语义。
pub(super) fn quiet_button(
    button: Button,
    key: impl Into<ElementId>,
    colors: (Hsla, Hsla),
    window: &mut Window,
    cx: &mut App,
) -> Stateful<Div> {
    let key = key.into();
    let palette = Palette::current(cx);
    let hovered = window.use_keyed_state(key.clone(), cx, |_, _| false);
    let (background, foreground) =
        window.with_element_namespace(("hover-motion", hovered.entity_id()), |window| {
            let target = if *hovered.read(cx) {
                // blend 保留底色透明度，透明按钮直接使用悬停色。
                if colors.0.is_transparent() {
                    palette.hover()
                } else {
                    colors.0.blend(palette.hover())
                }
            } else {
                colors.0
            };
            let policy =
                Transition::new(HOVER).easing(cx.theme().motion_tokens().easing_move.clone());
            (
                transition("background", target, policy.clone(), window, cx),
                transition("foreground", colors.1, policy, window, cx),
            )
        });
    div()
        .id(key)
        .flex()
        .min_w_0()
        .on_hover(move |next, _, cx| {
            hovered.update(cx, |current, cx| {
                if *current != *next {
                    *current = *next;
                    cx.notify();
                }
            });
        })
        .child(
            button
                .custom(
                    ButtonCustomVariant::new(cx)
                        .foreground(foreground)
                        .hover(background)
                        .active(background.blend(palette.hover())),
                )
                .bg(background),
        )
}

pub(super) fn running_dot(color: Hsla, cx: &App) -> AnyElement {
    let dot = h_flex()
        .size(px(13.))
        .flex_shrink_0()
        .justify_center()
        .rounded_full()
        .bg(color.opacity(0.20))
        .child(super::status_dot(color));

    pulse(dot, cx)
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, rc::Rc, time::Duration};

    use gpui_kit::{
        base::h_flex, canvas, div, px, size, Context, IntoElement, ParentElement, Render, Styled,
        TestAppContext, VisualTestContext, Window,
    };

    use super::{apply_preference, looping, LoopClock};

    #[derive(Default)]
    struct ClockWindow {
        count: usize,
        clock: Option<Rc<LoopClock>>,
        phases: Rc<RefCell<Vec<f32>>>,
    }

    impl Render for ClockWindow {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let clock = LoopClock::begin_frame(window, cx);
            self.clock = clock.clone();
            self.phases.borrow_mut().clear();
            h_flex()
                .children((0..self.count).map(|_| {
                    let phases = self.phases.clone();
                    looping(None, Duration::from_secs(1), move |phase| {
                        phases.borrow_mut().push(phase);
                        div().size(px(8.)).into_any_element()
                    })
                }))
                .child(canvas(
                    |_, _, _| (),
                    move |_, (), window, cx| {
                        if let Some(clock) = clock {
                            clock.finish_frame(window, cx)
                        }
                    },
                ))
        }
    }

    #[gpui_kit::test]
    fn staggered_loops_share_ticks_and_cancel_when_reduced_or_unmounted(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let handle = cx.open_window(size(px(200.), px(100.)), |_, _| ClockWindow {
            count: 1,
            ..Default::default()
        });
        let mut visual = VisualTestContext::from_window(handle.into(), cx);
        let draw =
            |visual: &mut VisualTestContext| visual.update(|window, cx| window.draw(cx).clear(cx));
        draw(&mut visual);
        let clock = handle
            .read_with(&visual, |view, _| view.clock.clone().unwrap())
            .unwrap();
        assert!(clock.pending.borrow().is_some());

        visual.executor().advance_clock(Duration::from_millis(20));
        handle
            .update(&mut visual, |view, _, _| view.count = 3)
            .unwrap();
        draw(&mut visual);
        assert_eq!(clock.refreshes.get(), 0);
        visual.executor().advance_clock(Duration::from_millis(23));
        visual.run_until_parked();
        assert_eq!(clock.refreshes.get(), 1);
        draw(&mut visual);
        handle
            .read_with(&visual, |view, _| {
                let phases = view.phases.borrow();
                assert_eq!(phases.len(), 3);
                assert!(phases[0] > 0.);
                assert!(phases.iter().all(|phase| *phase == phases[0]));
            })
            .unwrap();
        visual.executor().advance_clock(Duration::from_millis(20));
        visual.run_until_parked();
        assert_eq!(clock.refreshes.get(), 1);
        assert!(clock.pending.borrow().is_some());

        visual.update(|_, cx| apply_preference(true, cx));
        assert!(
            clock.pending.borrow().is_none(),
            "切档时直接取消，早于下一次渲染"
        );
        visual.executor().advance_clock(Duration::from_millis(100));
        visual.run_until_parked();
        assert_eq!(clock.refreshes.get(), 1);

        draw(&mut visual);
        assert!(handle
            .read_with(&visual, |view, _| view.clock.is_none())
            .unwrap());
        visual.update(|_, cx| apply_preference(false, cx));
        draw(&mut visual);
        let resumed = handle
            .read_with(&visual, |view, _| view.clock.clone().unwrap())
            .unwrap();
        assert!(resumed.pending.borrow().is_some());
        handle
            .update(&mut visual, |view, _, _| view.count = 0)
            .unwrap();
        draw(&mut visual);
        assert!(
            resumed.pending.borrow().is_none(),
            "卸载循环组件的帧直接取消任务"
        );
        visual.executor().advance_clock(Duration::from_millis(100));
        visual.run_until_parked();
        assert_eq!(clock.refreshes.get(), 1);
        assert_eq!(resumed.refreshes.get(), 0);
    }
}
