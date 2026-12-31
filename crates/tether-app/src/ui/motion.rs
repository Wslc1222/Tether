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
            .values()
            .filter_map(Weak::upgrade)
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
    visible: RefCell<HashMap<EntityId, WeakEntity<LoopView>>>,
    thumbnail: Cell<bool>,
    pending: RefCell<Option<Task<()>>>,
    #[cfg(test)]
    refreshes: Cell<usize>,
}

impl LoopClock {
    pub fn install<T: 'static>(window: &mut Window, cx: &mut Context<T>) {
        let clock = Rc::new(Self {
            start: cx.background_executor().now(),
            sample: Cell::default(),
            visible: RefCell::default(),
            thumbnail: Cell::default(),
            pending: RefCell::default(),
            #[cfg(test)]
            refreshes: Cell::default(),
        });
        let clocks = &mut cx.default_global::<WindowLoopClocks>().0;
        clocks.retain(|_, clock| clock.strong_count() > 0);
        clocks.insert(window.window_handle().window_id(), Rc::downgrade(&clock));
        let activation = clock.clone();
        cx.observe_window_activation(window, move |_, window, cx| {
            activation.cancel();
            activation.schedule(window, cx);
        })
        .detach();
        window
            .observe_window_visibility(move |_, window, cx| {
                clock.cancel();
                clock.schedule(window, cx);
            })
            .detach();
    }

    #[cfg(test)]
    pub fn ticks(window: &Window, cx: &App) -> usize {
        Self::current(window, cx).unwrap().refreshes.get()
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

    pub fn register_thumbnail(window: &Window, cx: &App) -> bool {
        let Some(clock) = Self::current(window, cx) else {
            return false;
        };
        clock.thumbnail.set(true);
        clock.schedule(window, cx);
        true
    }

    fn cancel(&self) {
        self.pending.borrow_mut().take();
    }

    fn remove(&self, id: EntityId) {
        self.visible.borrow_mut().remove(&id);
        if self.visible.borrow().is_empty() && !self.thumbnail.get() {
            self.cancel();
        }
    }

    fn schedule(self: &Rc<Self>, window: &Window, cx: &App) {
        if self.pending.borrow().is_some()
            || !window.is_visible()
            || cx.reduce_motion()
            || (self.visible.borrow().is_empty() && !self.thumbnail.get())
        {
            return;
        }
        let delay = if window.is_window_active() {
            LOOP_INTERVAL
        } else {
            Duration::from_millis(250)
        };
        let clock = Rc::downgrade(self);
        let timer = cx.background_executor().timer(delay);
        *self.pending.borrow_mut() = Some(window.spawn(cx, async move |cx| {
            timer.await;
            let Some(clock) = clock.upgrade() else { return };
            let _ = cx.update(|window, cx| {
                let _completed = clock.pending.borrow_mut().take();
                if !window.is_visible() || cx.reduce_motion() {
                    return;
                }
                clock.sample.set(
                    cx.background_executor()
                        .now()
                        .saturating_duration_since(clock.start),
                );
                #[cfg(test)]
                clock.refreshes.set(clock.refreshes.get() + 1);
                if clock.thumbnail.replace(false) {
                    // 缩略图在画布预绘制时重新登记，仅这一帧需要刷新窗口。
                    window.refresh();
                } else {
                    clock.visible.borrow_mut().retain(|id, view| {
                        if view.upgrade().is_none() {
                            return false;
                        }
                        cx.notify(*id);
                        true
                    });
                }
                clock.schedule(window, cx);
            });
        }));
    }
}

type DrawLoop = Box<dyn Fn(f32) -> AnyElement>;

#[derive(IntoElement)]
struct LoopAnimation {
    key: ElementId,
    duration: Duration,
    draw: DrawLoop,
}

impl RenderOnce for LoopAnimation {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Some(clock) = LoopClock::current(window, cx) else {
            return (self.draw)(0.);
        };
        // use_keyed_state 会自动观察子实体并通知父视图。这里只保留身份，不转发通知。
        window.with_global_id(self.key, |id, window| {
            window.with_element_state(id, |previous: Option<Entity<LoopView>>, _| {
                let view = if let Some(view) = previous {
                    view.update(cx, |view, _| {
                        view.draw = self.draw;
                        view.duration = self.duration;
                    });
                    view
                } else {
                    cx.new(|cx| LoopView {
                        id: cx.entity_id(),
                        clock,
                        duration: self.duration,
                        draw: self.draw,
                    })
                };
                (view.clone().into_any_element(), view)
            })
        })
    }
}

struct LoopView {
    id: EntityId,
    clock: Rc<LoopClock>,
    duration: Duration,
    draw: DrawLoop,
}

impl Drop for LoopView {
    fn drop(&mut self) {
        self.clock.remove(self.id);
    }
}

impl Render for LoopView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let phase = (self.clock.sample.get().as_nanos() % self.duration.as_nanos()) as f32
            / self.duration.as_nanos() as f32;
        LoopElement {
            child: (self.draw)(phase),
            clock: self.clock.clone(),
            view: cx.weak_entity(),
        }
    }
}

struct LoopElement {
    child: AnyElement,
    clock: Rc<LoopClock>,
    view: WeakEntity<LoopView>,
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
        let id = self.view.entity_id();
        if window.content_mask().bounds.intersects(&bounds) && !bounds.is_empty() {
            self.clock
                .visible
                .borrow_mut()
                .insert(id, self.view.clone());
            self.clock.schedule(window, cx);
        } else {
            self.clock.remove(id);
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
    key: impl Into<ElementId>,
    duration: Duration,
    render: impl Fn(f32) -> AnyElement + 'static,
) -> AnyElement {
    LoopAnimation {
        key: key.into(),
        duration,
        draw: Box::new(render),
    }
    .into_any_element()
}

pub(super) fn pulse(
    key: impl Into<ElementId>,
    el: impl Fn() -> Div + 'static,
    cx: &App,
) -> AnyElement {
    if cx.reduce_motion() {
        el().into_any_element()
    } else {
        looping(key, Duration::from_millis(1800), move |phase| {
            el().opacity(0.58 + 0.42 * (0.5 - 0.5 * (phase * std::f32::consts::TAU).cos()))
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
    key: impl Into<ElementId>,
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
    looping(key, Duration::from_millis(1700), move |progress| {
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
            .child(StyledText::new(value.clone()).with_highlights(marks))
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
    pulse("running-dot", move || halo_dot(color), cx)
}

pub(super) fn halo_dot(color: Hsla) -> Div {
    h_flex()
        .size(px(13.))
        .flex_shrink_0()
        .justify_center()
        .rounded_full()
        .bg(color.opacity(0.20))
        .child(super::status_dot(color))
}

#[cfg(test)]
mod tests {
    use super::{apply_preference, looping, LoopClock};
    use gpui_kit::{
        base::h_flex, div, px, size, Context, IntoElement, ParentElement, Render, Styled,
        TestAppContext, VisualTestContext, Window, WindowVisibility,
    };
    use std::{cell::RefCell, rc::Rc, time::Duration};

    #[derive(Default)]
    struct ClockWindow {
        count: usize,
        renders: usize,
        phases: Rc<RefCell<Vec<f32>>>,
    }

    impl Render for ClockWindow {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            self.renders += 1;
            h_flex()
                .children((0..self.count).map(|index| {
                    let phases = self.phases.clone();
                    looping(("test-loop", index), Duration::from_secs(1), move |phase| {
                        phases.borrow_mut().push(phase);
                        div().size(px(8.)).into_any_element()
                    })
                }))
                .children((self.count > 0).then(|| {
                    super::shimmer_text(
                        "test-shimmer",
                        "思考中".into(),
                        Default::default(),
                        super::Palette::current(cx).text_secondary,
                        cx,
                    )
                }))
        }
    }

    #[gpui_kit::test]
    fn staggered_loops_share_ticks_and_cancel_when_reduced_or_unmounted(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let handle = cx.open_window(size(px(200.), px(100.)), |window, cx| {
            LoopClock::install(window, cx);
            ClockWindow {
                count: 1,
                ..Default::default()
            }
        });
        let mut visual = VisualTestContext::from_window(handle.into(), cx);
        visual.update(|window, _| window.activate_window());
        visual.run_until_parked();
        let draw =
            |visual: &mut VisualTestContext| visual.update(|window, cx| window.draw(cx).clear(cx));
        draw(&mut visual);
        let clock = visual.update(|window, cx| LoopClock::current(window, cx).unwrap());
        assert!(clock.pending.borrow().is_some());
        visual.executor().advance_clock(Duration::from_millis(20));
        handle
            .update(&mut visual, |view, _, cx| {
                view.count = 3;
                cx.notify();
            })
            .unwrap();
        draw(&mut visual);
        let renders = handle
            .read_with(&visual, |view, _| {
                view.phases.borrow_mut().clear();
                view.renders
            })
            .unwrap();
        assert_eq!(clock.refreshes.get(), 0);
        visual.executor().advance_clock(Duration::from_millis(23));
        visual.run_until_parked();
        assert_eq!(clock.refreshes.get(), 1);
        handle
            .read_with(&visual, |view, _| {
                if gpui_kit::GPUI_FAST {
                    assert_eq!(view.renders, renders);
                }
                let phases = view.phases.borrow();
                assert_eq!(phases.len(), 3);
                assert!(phases[0] > 0.);
                assert!(phases.iter().all(|phase| *phase == phases[0]));
            })
            .unwrap();
        visual.simulate_visibility_change(WindowVisibility::Hidden);
        assert!(clock.pending.borrow().is_none());
        visual.executor().advance_clock(Duration::from_secs(1));
        visual.run_until_parked();
        assert_eq!(clock.refreshes.get(), 1);
        visual.simulate_visibility_change(WindowVisibility::Visible);
        assert!(clock.pending.borrow().is_some());
        visual.deactivate_window();
        visual.executor().advance_clock(Duration::from_millis(249));
        visual.run_until_parked();
        assert_eq!(clock.refreshes.get(), 1);
        visual.executor().advance_clock(Duration::from_millis(1));
        visual.run_until_parked();
        assert_eq!(clock.refreshes.get(), 2);
        visual.update(|window, _| window.activate_window());
        visual.run_until_parked();
        visual.executor().advance_clock(Duration::from_millis(42));
        visual.run_until_parked();
        assert_eq!(clock.refreshes.get(), 3);
        visual.update(|_, cx| apply_preference(true, cx));
        assert!(clock.pending.borrow().is_none());
        draw(&mut visual);
        visual.update(|_, cx| apply_preference(false, cx));
        draw(&mut visual);
        assert!(clock.pending.borrow().is_some());
        handle
            .update(&mut visual, |view, _, cx| {
                view.count = 0;
                cx.notify();
            })
            .unwrap();
        draw(&mut visual);
        assert!(clock.pending.borrow().is_none());
    }
}
