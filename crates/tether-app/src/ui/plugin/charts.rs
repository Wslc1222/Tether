use super::{style::resolve_color_ref, *};
use tether_plugins::ui::{BarGroup, Bounded, ChartData, Vector, VectorShape};

fn plot(paint: impl FnOnce(Bounds<Pixels>, &mut Window) + 'static) -> impl IntoElement + Styled {
    canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            if bounds.size.width > px(0.) && bounds.size.height > px(0.) {
                window.with_content_mask(Some(ContentMask { bounds }), |window| {
                    paint(bounds, window)
                });
            }
        },
    )
    .w_full()
}

fn draw_path(
    window: &mut Window,
    points: &[Point<Pixels>],
    closed: bool,
    fill: Option<Hsla>,
    stroke: Option<Hsla>,
    width: Pixels,
) {
    if let Some(color) = fill.filter(|_| points.len() >= 3) {
        let mut path = PathBuilder::fill();
        path.add_polygon(points, true);
        if let Ok(path) = path.build() {
            window.paint_path(path, color);
        }
    }
    if let Some(color) = stroke.filter(|_| width > px(0.) && points.len() >= 2) {
        let mut path = PathBuilder::stroke(width);
        path.add_polygon(points, closed);
        if let Ok(path) = path.build() {
            window.paint_path(path, color);
        }
    }
}

fn arc(center: Point<Pixels>, radius: Pixels, start: f32, end: f32) -> Vec<Point<Pixels>> {
    let sweep = (end - start).clamp(-360., 360.);
    if sweep == 0. || radius <= px(0.) {
        return Vec::new();
    }
    let steps = (sweep.abs() / 3.).ceil() as usize;
    (0..=steps)
        .map(|i| {
            let (sin, cos) = (start + sweep * i as f32 / steps as f32)
                .to_radians()
                .sin_cos();
            center + point(radius * cos, radius * sin)
        })
        .collect()
}

fn bar_max(groups: &[BarGroup], stacked: bool) -> f32 {
    groups
        .iter()
        .map(|g| {
            let values = g.series.iter().map(|v| v.value.0);
            if stacked {
                values.sum()
            } else {
                values.fold(0., f32::max)
            }
        })
        .fold(0., f32::max)
        .max(f32::MIN_POSITIVE)
}

fn trend(
    points: &[Bounded<-1000000000, 1000000000>],
    bounds: Bounds<Pixels>,
) -> Vec<Point<Pixels>> {
    let low = points.iter().map(|v| v.0).fold(f32::INFINITY, f32::min);
    let high = points.iter().map(|v| v.0).fold(f32::NEG_INFINITY, f32::max);
    let pad = px(1.).min(bounds.size.height * 0.5);
    points
        .iter()
        .enumerate()
        .map(|(i, n)| {
            let y = if high == low {
                0.5
            } else {
                (high - n.0) / (high - low)
            };
            bounds.origin
                + point(
                    bounds.size.width * (i as f32 / (points.len() - 1) as f32),
                    pad + (bounds.size.height - pad * 2.) * y,
                )
        })
        .collect()
}

impl PluginRenderer<'_, '_> {
    pub(super) fn render_chart(
        &mut self,
        node: &UiNode,
        data: &ChartData,
        path: SharedString,
    ) -> AnyElement {
        let p = Palette::current(self.cx);
        // Label 默认以调用位置为 ID。按图表、数据项和字段区分重复标签，数值刷新时保留身份。
        let field = |i, name: &'static str| (ElementId::named_usize(path.clone(), i), name);
        let root = v_flex()
            .id(path.clone())
            .min_w_0()
            .max_w_full()
            .overflow_hidden();
        let root = match data {
            ChartData::Ring {
                value,
                color,
                ring_width,
                size,
                value_label,
                subtitle,
            } => {
                let value = value.0;
                let color = resolve_color_ref(color, &p);
                let diameter = px(size.map_or(96., |v| v.0));
                let width = px(ring_width.map_or(8., |v| v.0));
                root.items_center().child(
                    div()
                        .id(field(0, "ring"))
                        .relative()
                        .size(diameter)
                        .max_w_full()
                        .child(
                            plot(move |bounds, window| {
                                let d = bounds.size.width.min(bounds.size.height);
                                let width = width.min(d * 0.5);
                                let radius = (d - width) * 0.5;
                                for (ratio, tint) in [(1., p.inset_bg), (value, color)] {
                                    let points =
                                        arc(bounds.center(), radius, -90., ratio * 360. - 90.);
                                    draw_path(
                                        window,
                                        &points,
                                        ratio == 1.,
                                        None,
                                        Some(tint),
                                        width,
                                    );
                                }
                            })
                            .h_full(),
                        )
                        .child(
                            v_flex()
                                .id(field(0, "ring-labels"))
                                .absolute()
                                .inset_0()
                                .items_center()
                                .justify_center()
                                .child(
                                    Label::new(
                                        value_label
                                            .clone()
                                            .unwrap_or_else(|| format!("{:.0}%", value * 100.)),
                                    )
                                    .id(field(0, "ring-value"))
                                    .font_semibold()
                                    .when_some(self.frame.foreground, |el, c| el.text_color(c))
                                    .font_features(tabular_numbers())
                                    .max_w_full()
                                    .truncate(),
                                )
                                .children(subtitle.clone().map(|s| {
                                    Label::new(s)
                                        .id(field(0, "ring-subtitle"))
                                        .text_xs()
                                        .text_color(
                                            self.frame.foreground.unwrap_or(p.text_secondary),
                                        )
                                        .max_w_full()
                                        .truncate()
                                })),
                        ),
                )
            }
            ChartData::Bar {
                groups,
                stacked,
                height,
                max_value,
            } => {
                let stacked = stacked.unwrap_or(false);
                let max = max_value.map_or_else(|| bar_max(groups, stacked), |v| v.0);
                let height = px(height.map_or(112., |v| v.0));
                root.flex_row()
                    .items_end()
                    .children(groups.iter().enumerate().map(|(i, group)| {
                        let series = group.series.clone();
                        let tip = series
                            .iter()
                            .map(|v| {
                                format!(
                                    "{} {}",
                                    v.label.as_deref().unwrap_or(&group.label),
                                    v.value.0
                                )
                            })
                            .collect::<Vec<_>>()
                            .join("\n");
                        v_flex()
                            .id(field(i, "bar-group"))
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .gap_1()
                            .child(
                                plot(move |bounds, window| {
                                    let count = if stacked { 1 } else { series.len() };
                                    let step = bounds.size.width * (0.8 / count as f32);
                                    let mut bottom = bounds.bottom();
                                    for (i, v) in series.iter().enumerate() {
                                        let h = (bounds.size.height * (v.value.0 / max).min(1.))
                                            .min(bottom - bounds.top());
                                        if h <= px(0.) {
                                            continue;
                                        }
                                        let x = bounds.left()
                                            + bounds.size.width * 0.1
                                            + if stacked { px(0.) } else { step * i as f32 };
                                        let rect =
                                            Bounds::new(point(x, bottom - h), size(step * 0.94, h));
                                        window.paint_quad(fill(
                                            rect,
                                            resolve_color_ref(&v.color, &p),
                                        ));
                                        if stacked {
                                            bottom -= h;
                                        }
                                    }
                                })
                                .h(height),
                            )
                            .child(
                                Label::new(group.label.clone())
                                    .id(field(i, "bar-label"))
                                    .when_some(self.frame.foreground, |el, c| el.text_color(c))
                                    .text_xs()
                                    .max_w_full()
                                    .truncate(),
                            )
                            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                    }))
            }
            ChartData::Sparkline {
                points,
                color,
                height,
                area,
            } => {
                let points = points.clone();
                let color = resolve_color_ref(color, &p);
                let area = area.unwrap_or(false);
                root.h(px(height.map_or(48., |v| v.0))).child(
                    plot(move |bounds, window| {
                        let points = trend(&points, bounds);
                        if area {
                            let mut polygon = points.clone();
                            polygon.extend([bounds.bottom_right(), bounds.bottom_left()]);
                            draw_path(
                                window,
                                &polygon,
                                true,
                                Some(color.opacity(0.16)),
                                None,
                                px(0.),
                            );
                        }
                        draw_path(window, &points, false, None, Some(color), px(1.75));
                    })
                    .h_full(),
                )
            }
            ChartData::Meter { items } => {
                root.gap_2()
                    .children(items.iter().enumerate().map(|(i, item)| {
                        let color = resolve_color_ref(&item.color, &p);
                        let value = item.value.0;
                        v_flex()
                            .id(field(i, "meter-row"))
                            .min_w_0()
                            .gap_1()
                            .child(
                                h_flex()
                                    .id(field(i, "meter-header"))
                                    .min_w_0()
                                    .gap_1()
                                    .child(
                                        Label::new(item.title.clone())
                                            .id(field(i, "meter-title"))
                                            .when_some(self.frame.foreground, |el, c| {
                                                el.text_color(c)
                                            })
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_sm(),
                                    )
                                    .children(item.reset.clone().map(|reset| {
                                        Label::new(reset)
                                            .id(field(i, "meter-reset"))
                                            .text_xs()
                                            .text_color(
                                                self.frame.foreground.unwrap_or(p.text_secondary),
                                            )
                                            .min_w_0()
                                            .max_w(relative(0.5))
                                            .truncate()
                                    }))
                                    .child(
                                        Label::new(
                                            item.value_label
                                                .clone()
                                                .unwrap_or_else(|| format!("{:.0}%", value * 100.)),
                                        )
                                        .id(field(i, "meter-value"))
                                        .text_xs()
                                        .flex_shrink_0()
                                        .font_bold()
                                        .text_color(self.frame.foreground.unwrap_or(color))
                                        .font_features(tabular_numbers()),
                                    ),
                            )
                            .child(
                                plot(move |bounds, window| {
                                    window
                                        .paint_quad(fill(bounds, p.inset_bg).corner_radii(px(3.)));
                                    if value > 0. {
                                        let bar = Bounds::new(
                                            bounds.origin,
                                            size(bounds.size.width * value, bounds.size.height),
                                        );
                                        window.paint_quad(
                                            fill(bar, color)
                                                .corner_radii(px(3.).min(bar.size.width * 0.5)),
                                        );
                                    }
                                })
                                .h(px(6.)),
                            )
                    }))
            }
        };
        self.styled_node(root, node).into_any_element()
    }

    pub(super) fn render_vector(
        &mut self,
        node: &UiNode,
        vector: &Vector,
        path: SharedString,
    ) -> AnyElement {
        let palette = Palette::current(self.cx);
        let (w, h) = (vector.width.0, vector.height.0);
        let (x, y, vw, vh) = vector
            .view_box
            .map_or((0., 0., w, h), |(x, y, w, h)| (x.0, y.0, w.0, h.0));
        let commands = vector.commands.clone();
        let root = div().id(path).w(px(w)).h(px(h)).max_w_full().child(
            plot(move |bounds, window| {
                let scale = (bounds.size.width / vw).min(bounds.size.height / vh);
                let origin = bounds.center() - point(scale * (x + vw / 2.), scale * (y + vh / 2.));
                let at = |x: f32, y: f32| origin + point(scale * x, scale * y);
                for command in commands {
                    let alpha = command.opacity.map_or(1., |a| a.0);
                    let tint = |c| resolve_color_ref(&c, &palette).opacity(alpha);
                    let bg = command.fill.map(tint);
                    let stroke = command.stroke.map(tint);
                    let width = scale * command.stroke_width.map_or(1., |w| w.0);
                    let mut rect = |bounds: Bounds<Pixels>, radius: Pixels| {
                        let limit = bounds.size.width.min(bounds.size.height) * 0.5;
                        window.paint_quad(
                            fill(bounds, bg.unwrap_or_else(transparent_black))
                                .corner_radii(radius.min(limit))
                                .border_color(stroke.unwrap_or_else(transparent_black))
                                .border_widths(if stroke.is_some() {
                                    width.min(limit)
                                } else {
                                    px(0.)
                                }),
                        );
                    };
                    use VectorShape::*;
                    match command.shape {
                        Rect {
                            x,
                            y,
                            width,
                            height,
                        }
                        | RoundRect {
                            x,
                            y,
                            width,
                            height,
                            ..
                        } => {
                            let r = match command.shape {
                                RoundRect { radius, .. } => scale * radius.0,
                                _ => px(0.),
                            };
                            rect(
                                Bounds::new(at(x.0, y.0), size(scale * width.0, scale * height.0)),
                                r,
                            );
                        }
                        Circle { cx, cy, r } => rect(
                            Bounds::new(
                                at(cx.0 - r.0, cy.0 - r.0),
                                size(scale * (2. * r.0), scale * (2. * r.0)),
                            ),
                            scale * r.0,
                        ),
                        Arc {
                            cx,
                            cy,
                            r,
                            start_deg,
                            end_deg,
                        } => {
                            let points = arc(at(cx.0, cy.0), scale * r.0, start_deg.0, end_deg.0);
                            draw_path(
                                window,
                                &points,
                                (end_deg.0 - start_deg.0).abs() >= 360.,
                                bg,
                                stroke,
                                width,
                            );
                        }
                        Line { x1, y1, x2, y2 } => draw_path(
                            window,
                            &[at(x1.0, y1.0), at(x2.0, y2.0)],
                            false,
                            None,
                            stroke,
                            width,
                        ),
                        Polyline { ref points } | Polygon { ref points } => {
                            let points =
                                points.iter().map(|[x, y]| at(x.0, y.0)).collect::<Vec<_>>();
                            draw_path(
                                window,
                                &points,
                                matches!(command.shape, Polygon { .. }),
                                bg,
                                stroke,
                                width,
                            );
                        }
                    }
                }
            })
            .h_full(),
        );
        self.styled_node(root, node).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{
        arc, bar_max, base, json, point, px, size, trend, AppContext, BarGroup, Bounded, Bounds,
        Context, Entity, FileSource, IntoElement, Modifiers, MouseButton, Palette, PluginRenderer,
        PluginSlot, PluginWidgets, Render, Surface, TestAppContext, TetherWindow, UiNode, View,
        VisualTestContext, Window,
    };

    #[test]
    fn bounded_arcs_handle_empty_reverse_and_full_sweeps() {
        let center = point(px(10.), px(10.));
        assert!(arc(center, px(5.), 90., 90.).is_empty());
        let reverse = arc(center, px(5.), 0., -90.);
        assert_eq!(reverse[0], point(px(15.), px(10.)));
        assert_eq!(reverse.last().unwrap().y, px(5.));
        let full = arc(center, px(5.), -360., 360.);
        assert_eq!(full.len(), 121);
        assert!((full[0].y - full.last().unwrap().y).abs() < px(0.001));
    }

    #[test]
    fn bar_domains_account_for_stacking_and_all_zero_groups() {
        let mut groups: Vec<BarGroup> = serde_json::from_value(json!([
            {"label":"a","series":[{"value":3,"color":"$accent"},{"value":4,"color":"$status.ok"}]},
            {"label":"b","series":[{"value":6,"color":"$accent"}]}
        ]))
        .unwrap();
        assert_eq!(bar_max(&groups, false), 6.);
        assert_eq!(bar_max(&groups, true), 7.);
        for g in &mut groups {
            for segment in &mut g.series {
                segment.value = Bounded(0.);
            }
        }
        assert!((0. / bar_max(&groups, true)).is_finite());
    }

    #[test]
    fn trend_normalizes_signed_and_constant_data_in_tiny_bounds() {
        let bounds = Bounds::new(point(px(4.), px(6.)), size(px(20.), px(8.)));
        let path = trend(&[Bounded(-4.), Bounded(0.), Bounded(4.)], bounds);
        assert_eq!(path[0], point(px(4.), px(13.)));
        assert_eq!(path[1], bounds.center());
        assert_eq!(path[2], point(px(24.), px(7.)));
        let tiny = Bounds::new(bounds.origin, size(px(1.), px(1.)));
        for p in trend(&[Bounded(3.); 256], tiny) {
            assert_eq!(p.y, tiny.center().y);
            assert!(p.x >= tiny.left() && p.x <= tiny.right());
        }
    }

    struct Fixture(Entity<TetherWindow>, UiNode);
    impl Render for Fixture {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            self.0.update(cx, |view, cx| {
                PluginRenderer {
                    plugin: "native-graphics",
                    slot: Surface::Slot(PluginSlot::MainView),
                    fixed_main: false,
                    markdown_workspace: None,
                    file_source: FileSource::Focus,
                    thumbnails: &view.thumbnails,
                    console: &view.state,
                    right_panel_triggers: &view.plugins.right_panel_triggers,
                    popover_triggers: &view.plugins.popover_triggers,
                    header_tabs: None,
                    context_actions: &mut None,
                    shared_diffs: None,
                    widgets: &mut PluginWidgets::default(),
                    window,
                    surface_background: Palette::current(cx).canvas_bg,
                    cx,
                    primary_foreground: None,
                    frame: Default::default(),
                    stretch_width: true,
                }
                .root(&self.1)
            })
        }
    }

    #[gpui_kit::test]
    fn usage_cards_fit_the_shortest_desktop_popover(cx: &mut TestAppContext) {
        // 540px 窗口扣掉 103px 顶栏、19px 下沿、20px 内边距、2px 描边和 18px 把手。
        let output = std::process::Command::new("python3")
            .current_dir(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/usage-panel"))
            .args(["-B", "-c", r#"
import main
p=main.UsagePanel()
p.popover_visible=True
ids=["alpha","beta","gamma"]
p.runners={r:dict(display_name="Example Runner" if r=="alpha" else r) for r in ids}
p.accounts={r:dict(state="ok",plan=dict(label="Plus"),limits=[
    dict(label="窗口 "+str(i),used_percent=1+i*10) for i in range(4)]) for r in ids}
p.sessions={
    "current":dict(id="current",title="当前会话",workspace_id="ws",runner_id="alpha",updated_at_ms=3,
        usage=dict(context=dict(used_tokens=50000,window_tokens=200000),
            last_turn=dict(input_tokens=5000,cached_input_tokens=2000,output_tokens=1800),
            last_turn_metrics=dict(startup_ms=300,generation_ms=1800,tool_and_wait_ms=130,output_tps=100.5,ttft_ms=300),
            session_total=dict(total_tokens=24500))),
    "s2":dict(id="s2",title="热度会话二",workspace_id="ws",runner_id="beta",status="running",updated_at_ms=2,
        usage=dict(context=dict(used_tokens=80000,window_tokens=100000))),
    "s3":dict(id="s3",title="热度会话三",workspace_id="ws",runner_id="gamma",updated_at_ms=1,
        usage=dict(context=dict(used_tokens=20000,window_tokens=100000))),
}
for focus in (
    dict(view="command",workspace_id="ws",session_id="current",runner_ids=ids),
    dict(view="command",workspace_id="ws",session_id=None,runner_ids=ids),
):
    p.focus=focus
    p.render_popover()
"#]).output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        cx.update(gpui_kit::init);
        let frames = String::from_utf8(output.stdout).unwrap();
        assert_eq!(frames.lines().count(), 2);
        for (state, frame) in ["active_session", "workspace_heat"]
            .into_iter()
            .zip(frames.lines())
        {
            let frame: serde_json::Value = serde_json::from_str(frame).unwrap();
            let node = serde_json::from_value(frame["params"]["root"].clone()).unwrap();
            let handle = cx.open_window(size(px(318.), px(600.)), |window, cx| {
                Fixture(
                    cx.new(|cx| TetherWindow::loading(window, cx, View::Command, false)),
                    node,
                )
            });
            let mut visual = VisualTestContext::from_window(handle.into(), cx);
            visual.update(|window, cx| {
                window.draw(cx).clear(cx);
                let labels = base::test_support::texts(window);
                let end = labels
                    .iter()
                    .find(|t| t.text().ends_with(" 更新"))
                    .expect("更新时间");
                assert!(
                    end.bounds().bottom() <= px(378.),
                    "{state} 超高 {:?}",
                    end.bounds()
                );
            });
        }
    }

    #[gpui_kit::test]
    fn runner_icons_keep_requested_size_with_or_without_a_brand(cx: &mut TestAppContext) {
        use tether_core::{SqliteStore, TetherRuntime};
        let runtime =
            TetherRuntime::with_default_runners(SqliteStore::open_in_memory().unwrap()).unwrap();
        let console = crate::state::ConsoleState::load(&runtime).unwrap();
        let id = console.runner_brands.keys().next().unwrap().clone();
        assert!(crate::icons::has_runner_icon(&id));
        cx.update(gpui_kit::init);
        let icon = |id: &str, size| {
            serde_json::from_value(
                json!({"kind":"row","align":"center","children":[{"kind":"icon", "name":format!("runner:{id}"),"size":size}]}),
            )
            .unwrap()
        };
        let handle = cx.open_window(size(px(300.), px(120.)), |window, cx| {
            Fixture(
                cx.new(|cx| {
                    let mut view = TetherWindow::loading(window, cx, View::Command, false);
                    view.state = console;
                    view
                }),
                icon(&id, 18),
            )
        });
        let mut visual = VisualTestContext::from_window(handle.into(), cx);
        for (name, pixels) in [(id.as_str(), 18), ("missing-runner", 24)] {
            handle
                .update(&mut visual, |fixture, _, cx| {
                    fixture.1 = icon(name, pixels);
                    cx.notify();
                })
                .unwrap();
            visual.update(|window, cx| window.draw(cx).clear(cx));
            assert_eq!(
                visual.debug_bounds("plugin-node:icon").unwrap().size.height,
                px(pixels as f32)
            );
        }
    }

    #[gpui_kit::test]
    fn repeated_chart_labels_are_accessible_and_keep_ids_when_values_change(
        cx: &mut TestAppContext,
    ) {
        cx.update(gpui_kit::init);
        let charts = |value| {
            let items = vec![
                json!({"title":"额度","value":value,"color":"$accent","reset":"明日重置"});
                6
            ];
            let groups = vec![
                json!({"label":"本周","series":[
                    {"value":2,"color":"$accent"},{"value":3,"color":"$status.ok"}
                ]});
                3
            ];
            serde_json::from_value(json!({"kind":"column","children":[
                {"kind":"chart","key":"quota","variant":"meter","items":items},
                {"kind":"chart","key":"weekly","variant":"bar","groups":groups},
                {"kind":"chart","key":"stacked","variant":"bar","groups":groups,"stacked":true},
                {"kind":"chart","key":"ratio","variant":"ring","value":value,"subtitle":"占比","color":"$accent"}
            ]})).unwrap()
        };
        let handle = cx.open_window(size(px(600.), px(1000.)), |window, cx| {
            Fixture(
                cx.new(|cx| TetherWindow::loading(window, cx, View::Command, false)),
                charts(0.5),
            )
        });
        let mut visual = VisualTestContext::from_window(handle.into(), cx);
        visual.simulate_accessibility_activation();
        let snapshot = |visual: &mut VisualTestContext, percentage: &str| {
            visual.update(|window, cx| {
                window.draw(cx).clear(cx);
                let tree: serde_json::Value = serde_json::from_str(
                    &window.debug_a11y_tree_json().expect("辅助功能树应已激活"),
                )
                .unwrap();
                let nodes = tree["nodes"].as_object().unwrap();
                [
                    ("额度", 6),
                    ("明日重置", 6),
                    ("本周", 6),
                    (percentage, 7),
                    ("占比", 1),
                ]
                .map(|(label, count)| {
                    let ids = nodes
                        .values()
                        .filter(|node| node["aria"]["value"] == label)
                        .map(|node| node["accesskit_id"].as_str().unwrap().to_owned())
                        .collect::<std::collections::BTreeSet<_>>();
                    assert_eq!(ids.len(), count, "{label}");
                    ids
                })
            })
        };
        let before = snapshot(&mut visual, "50%");
        visual.update(|window, _| {
            let labels = base::test_support::texts(window);
            let bounds = |name: &str| labels.iter().find(|t| t.text() == name).unwrap().bounds();
            let title = bounds("额度");
            let reset = bounds("明日重置");
            let value = bounds("50%");
            assert!(title.right() <= reset.left() && reset.right() <= value.left());
            assert!((title.center().y - reset.center().y).abs() <= px(1.));
            assert_eq!(reset.center().y, value.center().y);
        });
        handle
            .update(&mut visual, |fixture, _, cx| {
                fixture.1 = charts(0.75);
                cx.notify();
            })
            .unwrap();
        assert_eq!(snapshot(&mut visual, "75%"), before);
    }

    #[gpui_kit::test]
    fn native_canvas_and_interactive_styles_share_a_clipped_tree(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let node=serde_json::from_value(json!({
            "kind":"box","width":300,"height":500,"node_style":{"width":240,"padding":6,"hover":{"bg":"$surface.soft"},"active":{"opacity":0.6},"transition":{"duration":"normal","easing":"spring"}},
            "action_id":"open","children":[
              {"kind":"text","value":"趋势","style":"heading","node_style":{"text_color":"$accent.text"}},
              {"kind":"chart","variant":"ring","value":1,"color":"$status.ok","value_label":"已满","ring_width":128},
              {"kind":"chart","variant":"bar","stacked":true,"max_value":2,"groups":[{"label":"今天","series":[{"value":2,"color":"$status.ok"},{"value":3,"color":"$status.error"}]}]},
              {"kind":"chart","variant":"meter","items":[{"title":"额度","value":0,"color":"$accent","reset":"明日重置"}]},
              {"kind":"chart","variant":"sparkline","color":"$accent","area":true,"points":[0,0,0]},
              {"kind":"button","label":"操作","action_id":"go","node_style":{"bg":"$accent","text_color":"$accent.fg","hover":{"bg":"$status.ok"}}},
              {"kind":"vector","width":48,"height":48,"view_box":[0,0,12,12],"node_style":{"position":"absolute","right":-12,"top":8},"commands":[
                 {"kind":"rect","x":0,"y":0,"width":12,"height":12,"fill":"$canvas"},
                 {"kind":"round_rect","x":1,"y":1,"width":10,"height":10,"radius":10,"stroke":"$border.hairline"},
                 {"kind":"circle","cx":6,"cy":6,"r":4,"fill":"$accent"},
                 {"kind":"arc","cx":6,"cy":6,"r":5,"start_deg":0,"end_deg":180,"stroke":"$status.ok"},
                 {"kind":"line","x1":0,"y1":0,"x2":0,"y2":0,"stroke":"$accent"},
                 {"kind":"polyline","points":[[1,4],[5,8],[9,3]],"stroke":"$accent.fg"},
                 {"kind":"polygon","points":[[0,0],[0,2],[2,2]],"fill":"$status.warning"}
              ]}
            ]
        })).unwrap();
        let handle = cx.open_window(size(px(400.), px(560.)), |window, cx| {
            Fixture(
                cx.new(|cx| TetherWindow::loading(window, cx, View::Command, false)),
                node,
            )
        });
        let mut visual = VisualTestContext::from_window(handle.into(), cx);
        visual.simulate_accessibility_activation();
        visual.update(|window, cx| window.draw(cx).clear(cx));
        let bounds = visual.debug_bounds("plugin-node:box").unwrap();
        assert_eq!(bounds.size.width, px(240.));
        visual.simulate_mouse_move(bounds.center(), None, Modifiers::default());
        visual.simulate_mouse_down(bounds.center(), MouseButton::Left, Modifiers::default());
        visual.update(|window, cx| {
            window.draw(cx).clear(cx);
            let texts = base::test_support::texts(window);
            for expected in ["趋势", "已满", "今天", "明日重置"] {
                assert!(texts.iter().any(|t| t.text() == expected), "{expected}");
            }
        });
    }
}
