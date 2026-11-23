use gpui_kit::{base::v_flex, prelude::FluentBuilder, *};

use super::{
    layout::{Caption, Point as PlotPoint, Rect, Scene, Text, FONT_SIZE, LINE_HEIGHT},
    parser::{Line, Marker, Shape, Span},
};
use crate::ui::palette::Palette;

pub(super) struct Fonts {
    pub(super) body: Font,
    pub(super) mono: Font,
}

impl Fonts {
    pub(super) fn line(&self, line: &[Span], palette: Palette) -> (SharedString, Vec<TextRun>) {
        let mut text = String::new();
        let runs = line
            .iter()
            .map(|span| {
                let mut font = if span.code {
                    self.mono.clone()
                } else {
                    self.body.clone()
                };
                if span.bold {
                    font.weight = FontWeight::SEMIBOLD;
                }
                text.push_str(&span.text);
                let color = if span.code {
                    palette.md_code
                } else if span.bold {
                    palette.text_primary
                } else {
                    palette.text_body
                };
                TextRun {
                    len: span.text.len(),
                    font,
                    color,
                    ..TextRun::default()
                }
            })
            .collect();
        (text.into(), runs)
    }

    fn text(&self, text: Text, palette: Palette, centered: bool) -> Div {
        v_flex()
            .when(centered, |element| element.items_center())
            .text_size(px(FONT_SIZE))
            .line_height(px(LINE_HEIGHT))
            .whitespace_nowrap()
            .children(text.lines.iter().map(|line| {
                let (text, runs) = self.line(line, palette);
                div()
                    .h(px(LINE_HEIGHT))
                    .flex_shrink_0()
                    .when(!text.is_empty(), |row| {
                        row.child(StyledText::new(text).with_runs(runs))
                    })
            }))
    }
}

fn position(rect: Rect) -> Div {
    div()
        .absolute()
        .left(px(rect.x))
        .top(px(rect.y))
        .w(px(rect.w))
        .h(px(rect.h))
}

pub(super) fn render(scene: Scene, fonts: Fonts, palette: Palette, block_key: u64) -> AnyElement {
    let vectors: Vec<_> = scene
        .nodes
        .iter()
        .filter_map(|node| {
            matches!(
                node.shape,
                Shape::Diamond | Shape::Hexagon | Shape::Cylinder | Shape::Subroutine
            )
            .then_some((node.rect, node.shape))
        })
        .collect();
    let connectors = scene.connectors;
    let layer = canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let at = |p: PlotPoint| bounds.origin + point(px(p.x), px(p.y));
            for edge in &connectors {
                let mut path = PathBuilder::stroke(px(if edge.stroke.line == Line::Thick {
                    2.5
                } else {
                    1.4
                }));
                if edge.stroke.line == Line::Dashed {
                    path = path.dash_array(&[px(4.), px(4.)]);
                }
                let points: Vec<_> = edge.points.iter().map(|&p| at(p)).collect();
                path.move_to(points[0]);
                // 重复坐标没有切线，先去除再绘制圆角和端点。
                let mut points = points;
                points.dedup();
                for corner in points.windows(3) {
                    let [before, current, after] = [corner[0], corner[1], corner[2]];
                    let tangent = |next| {
                        let delta = next - current;
                        let length = distance(delta);
                        current + delta * (7. / length).min(0.45)
                    };
                    path.line_to(tangent(before));
                    path.curve_to(tangent(after), current);
                }
                let last = points.len() - 1;
                path.line_to(points[last]);
                paint(window, path, palette.text_secondary);
                if last > 0 {
                    marker(window, palette, edge.stroke.start, points[0], points[1]);
                    marker(
                        window,
                        palette,
                        edge.stroke.end,
                        points[last],
                        points[last - 1],
                    );
                }
            }
            for &(rect, shape) in &vectors {
                let origin = bounds.origin + point(px(rect.x), px(rect.y));
                vector_shape(window, origin, rect, shape, palette);
            }
        },
    )
    .absolute()
    .size_full();

    div()
        .id(("rich-diagram", block_key))
        .w_full()
        .min_w_0()
        .flex()
        .overflow_x_scroll()
        .border_t_1()
        .border_color(palette.hairline)
        .bg(palette.inset_bg)
        .child(
            div()
                .relative()
                .flex_shrink_0()
                .mx_auto()
                .w(px(scene.width))
                .h(px(scene.height))
                .debug_selector(|| "diagram-canvas".into())
                .children(scene.frames.into_iter().map(|frame| {
                    position(frame.rect)
                        .border_1()
                        .border_color(palette.control_border)
                        .rounded(px(9.))
                        .bg(palette.soft_bg.opacity(0.55))
                        .px(px(11.))
                        .pt(px(8.))
                        .child(fonts.text(frame.title, palette, false))
                }))
                .child(layer)
                .children(scene.nodes.into_iter().map(|node| {
                    let element = position(node.rect).flex().items_center().justify_center();
                    if matches!(node.shape, Shape::Start | Shape::End) {
                        return element
                            .rounded_full()
                            .border_1()
                            .border_color(palette.accent)
                            .child(
                                div()
                                    .size(px(if node.shape == Shape::Start { 16. } else { 10. }))
                                    .rounded_full()
                                    .bg(palette.accent),
                            );
                    }
                    element
                        .when(
                            !matches!(
                                node.shape,
                                Shape::Diamond
                                    | Shape::Hexagon
                                    | Shape::Cylinder
                                    | Shape::Subroutine
                            ),
                            |element| {
                                element
                                    .border_1()
                                    .border_color(palette.control_border)
                                    .bg(if node.note {
                                        palette.soft_bg
                                    } else {
                                        palette.canvas_bg
                                    })
                                    .when(
                                        matches!(node.shape, Shape::Pill | Shape::Circle),
                                        |element| element.rounded_full(),
                                    )
                                    .when(node.shape == Shape::Rounded, |element| {
                                        element.rounded(px(8.))
                                    })
                                    .when(node.shape == Shape::Rect, |element| {
                                        element.rounded(px(3.))
                                    })
                            },
                        )
                        .child(fonts.text(node.text, palette, true))
                }))
                .children(scene.captions.into_iter().map(
                    |Caption {
                         rect,
                         text,
                         background,
                     }| {
                        position(rect)
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(background, |element| {
                                element
                                    .bg(palette.soft_bg)
                                    .border_1()
                                    .border_color(palette.control_border)
                                    .rounded(px(8.))
                            })
                            .child(fonts.text(text, palette, true))
                    },
                )),
        )
        .into_any_element()
}

fn distance(delta: Point<Pixels>) -> f32 {
    f32::from(delta.x).hypot(f32::from(delta.y))
}

fn paint(window: &mut Window, path: PathBuilder, color: Hsla) {
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

fn marker(
    window: &mut Window,
    palette: Palette,
    marker: Marker,
    tip: Point<Pixels>,
    previous: Point<Pixels>,
) {
    if marker == Marker::None {
        return;
    }
    let delta = tip - previous;
    let inward = delta * (-1. / distance(delta));
    let perpendicular = point(-inward.y, inward.x);
    let at = |back, side| tip + inward * back + perpendicular * side;
    let ink = palette.text_secondary;
    let mut path = PathBuilder::stroke(px(1.4));
    match marker {
        Marker::None => {}
        Marker::Arrow | Marker::Open | Marker::Triangle => {
            let start = at(8., -4.);
            let end = at(8., 4.);
            if marker != Marker::Open {
                let mut fill = PathBuilder::fill();
                fill.move_to(tip);
                fill.line_to(start);
                fill.line_to(end);
                fill.close();
                paint(
                    window,
                    fill,
                    if marker == Marker::Arrow {
                        ink
                    } else {
                        palette.canvas_bg
                    },
                );
            }
            if marker != Marker::Arrow {
                path.move_to(start);
                path.line_to(tip);
                path.line_to(end);
                if marker == Marker::Triangle {
                    path.close();
                }
            }
        }
        Marker::Cross => {
            path.move_to(at(1., -4.));
            path.line_to(at(9., 4.));
            path.move_to(at(1., 4.));
            path.line_to(at(9., -4.));
        }
        Marker::Diamond | Marker::FilledDiamond => {
            for mut outline in [PathBuilder::fill(), PathBuilder::stroke(px(1.4))] {
                outline.move_to(tip);
                outline.line_to(at(6., 4.));
                outline.line_to(at(12., 0.));
                outline.line_to(at(6., -4.));
                outline.close();
                let filled = matches!(outline.style, PathStyle::Fill(_));
                paint(
                    window,
                    outline,
                    if filled && marker == Marker::Diamond {
                        palette.canvas_bg
                    } else {
                        ink
                    },
                );
            }
        }
        Marker::Cardinality { many, optional } => {
            if many {
                path.move_to(at(1., -5.));
                path.line_to(at(8., 0.));
                path.line_to(at(1., 5.));
            } else {
                path.move_to(at(3., -5.));
                path.line_to(at(3., 5.));
            }
            if optional {
                window.paint_quad(
                    fill(
                        Bounds::centered_at(at(13., 0.), size(px(7.), px(7.))),
                        palette.canvas_bg,
                    )
                    .corner_radii(px(3.5))
                    .border_widths(px(1.))
                    .border_color(ink),
                );
            } else {
                path.move_to(at(11., -5.));
                path.line_to(at(11., 5.));
            }
        }
    }
    paint(window, path, ink);
}

fn vector_shape(
    window: &mut Window,
    origin: Point<Pixels>,
    rect: Rect,
    shape: Shape,
    palette: Palette,
) {
    let (w, h) = (rect.w, rect.h);
    let at = |x, y| origin + point(px(x), px(y));
    for mut path in [PathBuilder::fill(), PathBuilder::stroke(px(1.))] {
        match shape {
            Shape::Diamond => {
                path.move_to(at(w / 2., 0.));
                path.line_to(at(w, h / 2.));
                path.line_to(at(w / 2., h));
                path.line_to(at(0., h / 2.));
            }
            Shape::Hexagon => {
                path.move_to(at(12., 0.));
                path.line_to(at(w - 12., 0.));
                path.line_to(at(w, h / 2.));
                path.line_to(at(w - 12., h));
                path.line_to(at(12., h));
                path.line_to(at(0., h / 2.));
            }
            Shape::Cylinder => {
                path.move_to(at(0., 8.));
                path.cubic_bezier_to(at(w, 8.), at(0., -2.), at(w, -2.));
                path.line_to(at(w, h - 8.));
                path.cubic_bezier_to(at(0., h - 8.), at(w, h + 2.), at(0., h + 2.));
            }
            Shape::Subroutine => {
                path.move_to(at(0., 0.));
                path.line_to(at(w, 0.));
                path.line_to(at(w, h));
                path.line_to(at(0., h));
            }
            _ => unreachable!("只有需要轮廓线的节点形状在画布中绘制"),
        }
        path.close();
        let filled = matches!(path.style, PathStyle::Fill(_));
        paint(
            window,
            path,
            if filled {
                palette.canvas_bg
            } else {
                palette.control_border
            },
        );
    }
    let mut detail = PathBuilder::stroke(px(1.));
    if shape == Shape::Cylinder {
        detail.move_to(at(0., 8.));
        detail.cubic_bezier_to(at(w, 8.), at(0., 18.), at(w, 18.));
    } else if shape == Shape::Subroutine {
        for x in [7., w - 7.] {
            detail.move_to(at(x, 0.));
            detail.line_to(at(x, h));
        }
    }
    paint(window, detail, palette.control_border);
}
