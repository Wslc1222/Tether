use std::time::Duration;

use super::*;
use crate::ui::palette::Elevation;
use gpui_kit::base::motion::{spring, transition, Interpolate, Spring, Transition};
use tether_plugins::ui::{
    Bounded, ColorRef, ColorToken, Insets, NodeElevation, NodeOverflow, NodePosition, NodeStyle,
    Radius, TransitionDuration, TransitionEasing,
};

pub(super) fn resolve_color_ref(color: &ColorRef, p: &Palette) -> Hsla {
    use ColorToken::*;
    match color {
        ColorRef::Pair { light, dark } => rgba(if p.is_dark { dark.0 } else { light.0 }).into(),
        ColorRef::Token(token) => match token {
            Canvas => p.canvas_bg,
            SurfaceIsland => p.island_bg,
            SurfaceElevated => p.surface_bg,
            SurfaceInset => p.inset_bg,
            SurfaceSoft | TintSoft => p.soft_bg,
            TintSelected => p.selected_bg(),
            Accent => p.accent,
            AccentFg => p.accent_foreground,
            AccentText => p.accent_text,
            BorderHairline => p.hairline,
            BorderHighlight => p.highlight_border,
            TextPrimary => p.text_primary,
            TextSecondary => p.text_secondary,
            StatusOk => p.status_ok,
            StatusWarning => p.status_warning,
            StatusError => p.status_error,
        },
    }
}

fn edges<const MIN: i32, const MAX: i32>(v: Insets<Bounded<MIN, MAX>>) -> [Pixels; 4] {
    match v {
        Insets::All(n) => [n; 4],
        Insets::Axes([y, x]) => [y, x, y, x],
        Insets::Edges(values) => values,
    }
    .map(|n| px(n.0))
}

fn duration(s: &NodeStyle, reduced: bool) -> Duration {
    if reduced {
        return Duration::ZERO;
    }
    Duration::from_millis(match s.transition.map(|t| t.duration) {
        None => 0,
        Some(TransitionDuration::Fast) => 120,
        Some(TransitionDuration::Normal) => 200,
        Some(TransitionDuration::Slow) => 320,
    })
}

/// 在原控件上细化样式，保留已有布局、焦点、命中区域和动作。
fn apply_node_style<E: Styled + IntoElement>(
    mut el: E,
    s: &NodeStyle,
    p: &Palette,
    hover: f32,
    active: f32,
) -> E {
    if let Some(padding) = s.padding {
        let [t, r, b, l] = edges(padding);
        el = el.pt(t).pr(r).pb(b).pl(l);
    }
    if let Some(margin) = s.margin {
        let [t, r, b, l] = edges(margin);
        el = el.mt(t).mr(r).mb(b).ml(l);
    }
    el = el
        .when_some(s.gap, |e, n| e.gap(px(n.0)))
        .when_some(s.width, |e, n| e.w(px(n.0)))
        .when_some(s.height, |e, n| e.h(px(n.0)))
        .when_some(s.min_width, |e, n| e.min_w(px(n.0)))
        .when_some(s.max_width, |e, n| e.max_w(px(n.0)))
        .when_some(s.min_height, |e, n| e.min_h(px(n.0)))
        .when_some(s.max_height, |e, n| e.max_h(px(n.0)))
        .when_some(s.flex_grow, |e, n| e.flex_grow(n.0))
        .when_some(s.flex_shrink, |e, n| e.flex_shrink(n.0))
        .when_some(s.border_width, |e, n| e.border(px(n.0)))
        .when_some(s.position, |e, pos| match pos {
            NodePosition::Absolute => e.absolute(),
            NodePosition::Relative => e.relative(),
        });
    if let Some(overflow) = s.overflow {
        let overflow = match overflow {
            NodeOverflow::Visible => Overflow::Visible,
            NodeOverflow::Hidden => Overflow::Hidden,
        };
        el.style().overflow.x = Some(overflow);
        el.style().overflow.y = Some(overflow);
    }
    if let Some(radius) = s.radius {
        let [tl, tr, br, bl] = match radius {
            Radius::All(n) => [n; 4],
            Radius::Corners(values) => values,
        }
        .map(|n| px(n.0));
        el = el
            .rounded_tl(tl)
            .rounded_tr(tr)
            .rounded_br(br)
            .rounded_bl(bl);
    }
    let resolve = |c: ColorRef| resolve_color_ref(&c, p);
    let mut bg = s.bg.map(resolve);
    let mut gradient = s
        .gradient
        .map(|g| (resolve(g.from), resolve(g.to), g.angle_deg.0));
    let mut border = s.border_color.map(resolve);
    let mut text = s.text_color.map(resolve);
    let mut opacity = s.opacity.map(|v| v.0);
    let mut elevation = s.elevation;
    let mut x = 0.;
    let mut y = 0.;
    for (state, t) in [(s.hover.as_deref(), hover), (s.active.as_deref(), active)] {
        let Some(state) = state.filter(|_| t > 0.) else {
            continue;
        };
        let mix = |base: Hsla, target: Hsla| {
            if t <= 0. {
                base
            } else if t >= 1. {
                target
            } else {
                base.interpolate(&target, t)
            }
        };
        if let Some(color) = state.bg.map(resolve) {
            if t >= 1. {
                gradient = None;
                bg = Some(color);
            } else if let Some((a, b, angle)) = gradient {
                gradient = Some((mix(a, color), mix(b, color), angle));
            } else {
                let base = bg
                    .or_else(|| el.style().background.as_ref()?.color()?.as_solid())
                    .unwrap_or(color.alpha(0.));
                bg = Some(mix(base, color));
            }
        }
        if let Some(color) = state.border_color.map(resolve) {
            border = Some(mix(
                border.or(el.style().border_color).unwrap_or(p.hairline),
                color,
            ));
        }
        if let Some(color) = state.text_color.map(resolve) {
            text = Some(mix(
                text.or(el.text_style().color).unwrap_or(p.text_primary),
                color,
            ));
        }
        if let Some(v) = state.opacity {
            opacity = Some(
                opacity
                    .or(el.style().opacity)
                    .unwrap_or(1.)
                    .interpolate(&v.0, t.min(1.)),
            );
        }
        if t >= 0.5 {
            elevation = state.elevation.or(elevation);
        }
        if let Some(n) = state.translate_x {
            x = x.interpolate(&n.0, t);
        }
        if let Some(n) = state.translate_y {
            y = y.interpolate(&n.0, t);
        }
    }
    if s.top.is_some() || (s.bottom.is_none() && y != 0.) {
        el = el.top(px(s.top.map_or(0., |v| v.0) + y));
    }
    if s.left.is_some() || (s.right.is_none() && x != 0.) {
        el = el.left(px(s.left.map_or(0., |v| v.0) + x));
    }
    if let Some(r) = s.right {
        el = el.right(px(r.0 - x));
    }
    if let Some(b) = s.bottom {
        el = el.bottom(px(b.0 - y));
    }
    if let Some((a, b, angle)) = gradient {
        el = el.bg(linear_gradient(
            angle,
            linear_color_stop(a, 0.),
            linear_color_stop(b, 1.),
        ));
    } else if let Some(color) = bg {
        el = el.bg(color);
    }
    if let Some(level) = elevation {
        let level = match level {
            NodeElevation::None => Elevation::None,
            NodeElevation::Card => Elevation::Card,
            NodeElevation::Raised => Elevation::Raised,
            NodeElevation::Floating => Elevation::Floating,
        };
        el = el.shadow(level.shadows(p.is_dark));
    }
    if s.inner_highlight == Some(true) {
        let glow = p.highlight_border.alpha(p.highlight_border.a.min(0.04));
        el.style().box_shadow.get_or_insert_default().push(
            BoxShadow::new(px(0.), px(1.), glow)
                .blur_radius(px(2.))
                .inset(),
        );
    }
    el.when_some(border, |e, c| e.border_color(c))
        .when_some(text, |e, c| e.text_color(c))
        .when_some(opacity, |e, a| e.opacity(a))
}

pub(super) fn interactive(node: &UiNode) -> bool {
    node.node_style()
        .is_some_and(|s| s.hover.is_some() || s.active.is_some())
}

#[derive(Default)]
pub(super) struct NodeFrame {
    pointer: Option<Entity<(bool, bool)>>,
    hover: f32,
    active: f32,
    pub(super) foreground: Option<Hsla>,
}

impl PluginRenderer<'_, '_> {
    // 递归渲染前采样一次。复合节点的标签需显式设置前景色，不能仅依赖 GPUI 继承。
    pub(super) fn sample_style(&mut self, node: &UiNode, path: &SharedString) -> NodeFrame {
        let Some(s) = node.node_style() else {
            return NodeFrame::default();
        };
        let palette = Palette::current(self.cx);
        let mut frame = NodeFrame {
            foreground: s.text_color.map(|c| resolve_color_ref(&c, &palette)),
            ..Default::default()
        };
        if !interactive(node)
            || matches!(
                node,
                UiNode::Button {
                    disabled: Some(true),
                    ..
                }
            )
        {
            return frame;
        }
        // 与 reveal_on_hover 共用同一个指针状态，每个节点只注册一次 hover。
        let state = motion::pointer_state(path.clone().into(), self.window, self.cx);
        let (over, down) = *state.read(self.cx);
        let ms = duration(s, palette.reduce_motion);
        let mut sample = |channel: &'static str, on: bool| {
            let target = if on { 1.0_f32 } else { 0. };
            let id = (ElementId::from(path.clone()), channel);
            if ms.is_zero() {
                target
            } else if s
                .transition
                .is_some_and(|t| t.easing == TransitionEasing::Spring)
            {
                spring(
                    id,
                    target,
                    Spring::new(ms).with_damping(0.78),
                    self.window,
                    self.cx,
                )
            } else {
                transition(
                    id,
                    target,
                    Transition::new(ms).ease(|v| v * v * (3. - 2. * v)),
                    self.window,
                    self.cx,
                )
            }
        };

        frame.hover = sample("node-hover", over);
        frame.active = sample("node-active", down);
        frame.pointer = Some(state);
        for (state, t) in [
            (s.hover.as_deref(), frame.hover),
            (s.active.as_deref(), frame.active),
        ] {
            if let Some(color) = state.filter(|_| t > 0.).and_then(|v| v.text_color) {
                let base = frame
                    .foreground
                    .or(self.primary_foreground)
                    .unwrap_or(palette.text_primary);
                frame.foreground =
                    Some(base.interpolate(&resolve_color_ref(&color, &palette), t.min(1.)));
            }
        }
        frame
    }

    pub(super) fn styled_node<E: Styled + InteractiveElement + IntoElement>(
        &self,
        el: E,
        node: &UiNode,
    ) -> E {
        let Some(s) = node.node_style() else {
            return el;
        };
        let mut el = apply_node_style(
            el,
            s,
            &Palette::current(self.cx),
            self.frame.hover,
            self.frame.active,
        );
        let Some(state) = self.frame.pointer.clone() else {
            return el;
        };
        el.interactivity().on_hover({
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
        });
        el.on_mouse_down(MouseButton::Left, {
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
}

#[cfg(test)]
mod tests {
    use super::{
        apply_node_style, div, duration, json, linear_color_stop, linear_gradient, px,
        resolve_color_ref, rgba, ColorRef, Duration, Hsla, NodeStyle, Overflow, Palette, Styled,
    };
    use tether_plugins::ui::ColorToken::*;

    #[test]
    fn ink_inverts_and_pairs_preserve_alpha() {
        let pair: ColorRef =
            serde_json::from_value(json!({"light":"#102030","dark":"#77889980"})).unwrap();
        for dark in [true, false] {
            let p = Palette::new(dark);
            let accent = resolve_color_ref(&ColorRef::Token(Accent), &p);
            assert_eq!(accent, p.accent);
            assert_eq!(accent.l > 0.5, dark);
            let expected = if dark { 0x77889980 } else { 0x102030ff };
            assert_eq!(resolve_color_ref(&pair, &p), Hsla::from(rgba(expected)));
            let tinted = Palette::with_accent(dark, 0x0D9488);
            assert_eq!(
                resolve_color_ref(&ColorRef::Token(TintSelected), &tinted),
                tinted.selected_bg()
            );
            assert_eq!(
                resolve_color_ref(&ColorRef::Token(SurfaceIsland), &tinted),
                tinted.island_bg
            );
        }
    }

    #[test]
    fn layout_overrides_preserve_axis_and_corner_order() {
        let style: NodeStyle = serde_json::from_value(json!({
            "padding":[3,7],"margin":[1,2,3,-4],"radius":[2,4,6,8],
            "width":42,"min_width":12,"max_width":64,"height":16,"min_height":8,"max_height":32,
            "flex_grow":2,"flex_shrink":0,"gap":6,"overflow":"visible","border_width":2,
            "position":"absolute","right":4,"bottom":5
        }))
        .unwrap();
        let mut el = apply_node_style(
            div().p_0().w_full().overflow_hidden(),
            &style,
            &Palette::new(false),
            0.,
            0.,
        );
        let actual = el.style();
        let mut expected = div()
            .pt(px(3.))
            .pb(px(3.))
            .pr(px(7.))
            .pl(px(7.))
            .mt(px(1.))
            .mr(px(2.))
            .mb(px(3.))
            .ml(px(-4.))
            .rounded_tl(px(2.))
            .rounded_tr(px(4.))
            .rounded_br(px(6.))
            .rounded_bl(px(8.))
            .w(px(42.))
            .min_w(px(12.))
            .max_w(px(64.))
            .h(px(16.))
            .min_h(px(8.))
            .max_h(px(32.))
            .flex_grow(2.)
            .flex_shrink_0()
            .gap(px(6.))
            .border(px(2.))
            .absolute()
            .right(px(4.))
            .bottom(px(5.));
        expected.style().overflow.x = Some(Overflow::Visible);
        expected.style().overflow.y = Some(Overflow::Visible);
        assert_eq!(actual, expected.style());
    }

    #[test]
    fn active_overrides_hover_without_losing_gradient_or_highlight() {
        let p = Palette::new(true);
        let s:NodeStyle=serde_json::from_value(json!({
            "gradient":{"from":"$surface.island","to":"$tint.soft","angle_deg":90},
            "inner_highlight":true,"elevation":"card","opacity":0.8,"right":8,
            "hover":{"text_color":"$status.warning","translate_x":2,"opacity":0.6},
            "active":{"text_color":"$status.error","border_color":"$accent","elevation":"none","translate_y":3}
        })).unwrap();
        let mut el = apply_node_style(div().bg(p.accent), &s, &p, 1., 1.);
        let style = el.style();
        assert_eq!(
            style.background.as_ref().unwrap().color(),
            Some(linear_gradient(
                90.,
                linear_color_stop(p.island_bg, 0.),
                linear_color_stop(p.soft_bg, 1.)
            ))
        );
        assert_eq!(style.border_color, Some(p.accent));
        assert_eq!(style.text.color, Some(p.status_error));
        assert_eq!(style.opacity, Some(0.6));
        assert_eq!(style.inset.right, Some(px(6.).into()));
        assert_eq!(style.inset.top, Some(px(3.).into()));
        let shadows = style.box_shadow.as_ref().unwrap();
        assert_eq!(shadows.len(), 1);
        assert!(shadows[0].inset);
        assert!(shadows[0].color.a <= 0.04);
        assert!(shadows[0].blur_radius > px(0.));
    }

    #[test]
    fn crisp_snaps_every_transition() {
        for (speed, ms) in [("fast", 120), ("normal", 200), ("slow", 320)] {
            for easing in ["ease", "spring"] {
                let style: NodeStyle = serde_json::from_value(
                    json!({"transition":{"duration":speed,"easing":easing}}),
                )
                .unwrap();
                assert_eq!(duration(&style, false), Duration::from_millis(ms));
                assert_eq!(duration(&style, true), Duration::ZERO);
            }
        }
    }
}
