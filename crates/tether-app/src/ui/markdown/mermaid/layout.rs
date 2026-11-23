use std::collections::{BTreeMap, HashSet, VecDeque};

use super::parser::{
    Diagram, Direction, Event, Graph, Kind, Label, Line, NoteSide, Sequence, Shape, Span, Stroke,
};

pub(super) const FONT_SIZE: f32 = 13.;
pub(super) const LINE_HEIGHT: f32 = 19.;
const MAX_TEXT: f32 = 240.;
const COMPACT_FLOW_TEXT: f32 = 166.;
const NODE_GAP: f32 = 24.;
const GROUP_PAD: f32 = 12.;

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Point {
    pub(super) x: f32,
    pub(super) y: f32,
}

pub(super) fn point(x: f32, y: f32) -> Point {
    Point { x, y }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Rect {
    pub(super) x: f32,
    pub(super) y: f32,
    pub(super) w: f32,
    pub(super) h: f32,
}

impl Rect {
    fn centered(center: Point, w: f32, h: f32) -> Self {
        Self {
            x: center.x - w / 2.,
            y: center.y - h / 2.,
            w,
            h,
        }
    }

    pub(super) fn right(self) -> f32 {
        self.x + self.w
    }
    pub(super) fn bottom(self) -> f32 {
        self.y + self.h
    }

    fn union(self, other: Self) -> Self {
        let x = self.x.min(other.x);
        let y = self.y.min(other.y);
        Self {
            x,
            y,
            w: self.right().max(other.right()) - x,
            h: self.bottom().max(other.bottom()) - y,
        }
    }
}

pub(super) struct Text {
    pub(super) lines: Label,
    width: f32,
}

fn estimated_char_width(ch: char) -> f32 {
    FONT_SIZE * if ch.is_ascii() { 0.62 } else { 1.05 }
}

impl Text {
    fn new(source: &Label, measure: &impl Fn(&[Span]) -> f32) -> Self {
        Self::with_width(source, MAX_TEXT, measure)
    }

    fn with_width(source: &Label, max_width: f32, measure: &impl Fn(&[Span]) -> f32) -> Self {
        let mut lines = vec![];
        for source_line in source {
            let actual = measure(source_line);
            if actual <= max_width {
                lines.push(source_line.clone());
                continue;
            }
            let wrap_width = if max_width == COMPACT_FLOW_TEXT {
                // 将超宽行分得均衡一些，为行尾相邻的粗体或代码留出正文。
                let estimated = source_line
                    .iter()
                    .flat_map(|span| span.text.chars())
                    .map(estimated_char_width)
                    .sum::<f32>();
                (estimated / (actual / max_width).ceil() + FONT_SIZE).min(max_width)
            } else {
                max_width
            };
            let mut line: Vec<Span> = vec![];
            let mut width = 0.;
            for span in source_line {
                // ASCII 尽量按词换行，CJK 逐字换行，超长单词也允许折行。
                for token in span
                    .text
                    .split_inclusive(|ch: char| ch.is_whitespace() || !ch.is_ascii())
                {
                    let token_width = token.chars().map(estimated_char_width).sum::<f32>();
                    if width > 0. && token_width <= wrap_width && width + token_width > wrap_width {
                        lines.push(std::mem::take(&mut line));
                        width = 0.;
                    }
                    for ch in token.chars() {
                        let char_width = estimated_char_width(ch);
                        if width + char_width > wrap_width {
                            lines.push(std::mem::take(&mut line));
                            width = 0.;
                        }
                        if let Some(last) = line
                            .last_mut()
                            .filter(|last| last.bold == span.bold && last.code == span.code)
                        {
                            last.text.push(ch);
                        } else {
                            line.push(Span {
                                text: ch.to_string(),
                                bold: span.bold,
                                code: span.code,
                            });
                        }
                        width += char_width;
                    }
                }
            }
            lines.push(line);
        }
        // 字形明显宽于估算时按真实宽度再折行，并保留每个片段的样式。
        let mut pending: Vec<_> = lines.into_iter().rev().collect();
        let mut lines = vec![];
        let mut width = 0.0f32;
        while let Some(mut line) = pending.pop() {
            let actual = measure(&line);
            if actual > max_width {
                let count = line
                    .iter()
                    .map(|span| span.text.chars().count())
                    .sum::<usize>();
                if count > 1 {
                    let mut take =
                        ((count as f32 * max_width / actual).floor() as usize).clamp(1, count - 1);
                    let (run, offset) = line
                        .iter()
                        .enumerate()
                        .find_map(|(run, span)| {
                            if let Some((offset, _)) = span.text.char_indices().nth(take) {
                                Some((run, offset))
                            } else {
                                take -= span.text.chars().count();
                                None
                            }
                        })
                        .expect("折行位置位于已测量的文本内");
                    let mut rest = line.split_off(run);
                    if offset > 0 {
                        let mut first = rest[0].clone();
                        rest[0].text = first.text.split_off(offset);
                        line.push(first);
                    }
                    pending.push(rest);
                    pending.push(line);
                    continue;
                }
            }
            width = width.max(actual);
            lines.push(line);
        }
        Self {
            lines,
            width: width.ceil() + 2.,
        }
    }

    fn height(&self) -> f32 {
        self.lines.len() as f32 * LINE_HEIGHT
    }
}

pub(super) struct BoxNode {
    pub(super) rect: Rect,
    pub(super) shape: Shape,
    pub(super) text: Text,
    pub(super) note: bool,
}

pub(super) struct Frame {
    pub(super) rect: Rect,
    pub(super) title: Text,
}

pub(super) struct Connector {
    pub(super) points: Vec<Point>,
    pub(super) stroke: Stroke,
}

pub(super) struct Caption {
    pub(super) rect: Rect,
    pub(super) text: Text,
    pub(super) background: bool,
}

#[derive(Default)]
pub(super) struct Scene {
    pub(super) width: f32,
    pub(super) height: f32,
    pub(super) frames: Vec<Frame>,
    pub(super) nodes: Vec<BoxNode>,
    pub(super) connectors: Vec<Connector>,
    pub(super) captions: Vec<Caption>,
}

impl Scene {
    fn caption(&mut self, center: Point, text: Text, background: bool) {
        if text.lines.iter().all(Vec::is_empty) {
            return;
        }
        self.captions.push(Caption {
            rect: Rect::centered(center, text.width + 14., text.height() + 4.),
            text,
            background,
        });
    }

    fn fit(&mut self) {
        let mut bounds = self.nodes[0].rect;
        let rects = self
            .frames
            .iter()
            .map(|frame| frame.rect)
            .chain(self.nodes.iter().map(|node| node.rect))
            .chain(self.captions.iter().map(|caption| caption.rect));
        for rect in rects {
            bounds = bounds.union(rect);
        }
        for p in self.connectors.iter().flat_map(|edge| &edge.points) {
            bounds = bounds.union(Rect::centered(*p, 0., 0.));
        }
        let padding = 18.;
        self.width = (bounds.w + 2. * padding).ceil();
        self.height = (bounds.h + 2. * padding).ceil();
        let translate = |x: &mut f32, y: &mut f32| {
            *x += padding - bounds.x;
            *y += padding - bounds.y;
        };
        for rect in self
            .frames
            .iter_mut()
            .map(|frame| &mut frame.rect)
            .chain(self.nodes.iter_mut().map(|node| &mut node.rect))
            .chain(self.captions.iter_mut().map(|caption| &mut caption.rect))
        {
            translate(&mut rect.x, &mut rect.y);
        }
        for p in self.connectors.iter_mut().flat_map(|edge| &mut edge.points) {
            translate(&mut p.x, &mut p.y);
        }
    }
}

pub(super) fn layout(diagram: Diagram, measure: impl Fn(&[Span]) -> f32) -> Scene {
    let mut scene = match diagram {
        Diagram::Graph(kind, graph) => graph_layout(graph, kind, &measure),
        Diagram::Sequence(sequence) => sequence_layout(sequence, &measure),
    };
    scene.fit();
    scene
}

fn ranks(graph: &Graph) -> Vec<usize> {
    let mut outgoing = vec![vec![]; graph.nodes.len()];
    for edge in &graph.edges {
        if edge.from != edge.to {
            outgoing[edge.from].push(edge.to);
        }
    }
    // 迭代 DFS，临时反向指向当前路径上祖先的回边。
    let mut dag = vec![vec![]; graph.nodes.len()];
    let mut incoming = vec![0; graph.nodes.len()];
    let mut marks = vec![0; graph.nodes.len()];
    for root in 0..graph.nodes.len() {
        if marks[root] != 0 {
            continue;
        }
        marks[root] = 1;
        let mut stack = vec![(root, outgoing[root].iter())];
        while let Some((node, children)) = stack.last_mut() {
            let Some(&child) = children.next() else {
                marks[*node] = 2;
                stack.pop();
                continue;
            };
            let (from, to) = if marks[child] == 1 {
                (child, *node)
            } else {
                (*node, child)
            };
            dag[from].push(to);
            incoming[to] += 1;
            if marks[child] == 0 {
                marks[child] = 1;
                stack.push((child, outgoing[child].iter()));
            }
        }
    }
    let mut queue: VecDeque<_> = incoming
        .iter()
        .enumerate()
        .filter_map(|(node, &count)| (count == 0).then_some(node))
        .collect();
    let mut rank = vec![0; graph.nodes.len()];
    while let Some(node) = queue.pop_front() {
        for &child in &dag[node] {
            rank[child] = rank[child].max(rank[node] + 1);
            incoming[child] -= 1;
            if incoming[child] == 0 {
                queue.push_back(child);
            }
        }
    }
    rank
}

struct Axis {
    horizontal: bool,
    sign: f32,
}

impl Axis {
    fn point(&self, p: Point) -> Point {
        if self.horizontal {
            point(p.x * self.sign, p.y)
        } else {
            point(p.y, p.x * self.sign)
        }
    }

    fn size(&self, w: f32, h: f32) -> (f32, f32) {
        if self.horizontal {
            (w, h)
        } else {
            (h, w)
        }
    }

    fn rect(&self, rect: Rect) -> Rect {
        let (w, h) = self.size(rect.w, rect.h);
        Rect::centered(
            self.point(point(rect.x + rect.w / 2., rect.y + rect.h / 2.)),
            w,
            h,
        )
    }
}

fn node_size(shape: Shape, text: &Text, padding: f32) -> (f32, f32) {
    let (w, h) = (
        (text.width + padding).max(60.),
        (text.height() + 22.).max(42.),
    );
    match shape {
        Shape::Start | Shape::End => (18., 18.),
        Shape::Circle => {
            let diameter = w.hypot(h);
            (diameter, diameter)
        }
        Shape::Diamond => (w * 1.68, h * 2.5),
        Shape::Hexagon => (w + 24., h),
        Shape::Cylinder => (w, h + 16.),
        Shape::Subroutine => (w + 14., h),
        _ => (w, h),
    }
}

fn graph_layout(graph: Graph, kind: Kind, measure: &impl Fn(&[Span]) -> f32) -> Scene {
    let axis = Axis {
        horizontal: matches!(graph.direction, Direction::LeftRight | Direction::RightLeft),
        sign: if matches!(graph.direction, Direction::RightLeft | Direction::BottomTop) {
            -1.
        } else {
            1.
        },
    };
    let compact = kind == Kind::Flow && axis.horizontal;
    let rank = ranks(&graph);
    let count = rank.iter().max().unwrap() + 1;
    let texts: Vec<_> = graph
        .nodes
        .iter()
        .map(|node| {
            if matches!(kind, Kind::Class | Kind::Er) {
                let mut text = node.text.clone();
                for span in &mut text[0] {
                    span.bold = true;
                }
                Text::new(&text, measure)
            } else if compact {
                Text::with_width(&node.text, COMPACT_FLOW_TEXT, measure)
            } else {
                Text::new(&node.text, measure)
            }
        })
        .collect();
    let dimensions: Vec<_> = graph
        .nodes
        .iter()
        .zip(&texts)
        .map(|(node, text)| {
            let (w, h) = node_size(node.shape, text, if compact { 22. } else { 28. });
            axis.size(w, h)
        })
        .collect();
    let mut layer_sizes = vec![0.0f32; count];
    let root = graph.groups.len();
    let mut tracks = vec![BTreeMap::<usize, Vec<usize>>::new(); root + 1];
    for (index, node) in graph.nodes.iter().enumerate() {
        layer_sizes[rank[index]] = layer_sizes[rank[index]].max(dimensions[index].0);
        tracks[node.group.unwrap_or(root)]
            .entry(rank[index])
            .or_default()
            .push(index);
    }

    // 同一个子图占用连续的横向空间。子图在不同层缺少节点时也保持位置，避免边框互相穿插。
    let titles: Vec<_> = graph
        .groups
        .iter()
        .map(|group| Text::new(&group.text, measure))
        .collect();
    let mut siblings = vec![vec![]; root + 1];
    for (index, group) in graph.groups.iter().enumerate() {
        siblings[group.parent.unwrap_or(root)].push(index);
    }
    let track_width = |nodes: &[usize]| {
        nodes.iter().map(|&node| dimensions[node].1).sum::<f32>()
            + NODE_GAP * (nodes.len() - 1) as f32
    };
    let direct: Vec<_> = tracks
        .iter()
        .map(|track| {
            track
                .values()
                .map(|nodes| track_width(nodes))
                .fold(0., f32::max)
        })
        .collect();
    let mut bands = vec![0.; root + 1];
    let mut group_pad = vec![(0., 0.); root + 1];
    // 子图在语法树中的索引总在父级之后，虚拟根节点单独处理。
    for index in (0..root).rev().chain(std::iter::once(root)) {
        let children = siblings[index]
            .iter()
            .map(|&child| bands[child])
            .filter(|&width| width > 0.);
        let band = std::iter::once(direct[index])
            .filter(|&width| width > 0.)
            .chain(children)
            .reduce(|left, right| left + NODE_GAP + right)
            .unwrap_or(0.);
        if band == 0. || index == root {
            bands[index] = band;
            continue;
        }
        let cross = if axis.horizontal {
            (GROUP_PAD * 2. + titles[index].height(), GROUP_PAD)
        } else {
            (
                GROUP_PAD + (titles[index].width - band).max(0.) / 2.,
                GROUP_PAD + (titles[index].width - band).max(0.) / 2.,
            )
        };
        group_pad[index] = cross;
        bands[index] = band + cross.0 + cross.1;
    }
    let mut cross_positions = vec![0.; graph.nodes.len()];
    let mut pending = vec![(root, 0.)];
    while let Some((group, origin)) = pending.pop() {
        let mut cursor = origin + group_pad[group].0;
        for nodes in tracks[group].values() {
            let mut cross = cursor + (direct[group] - track_width(nodes)) / 2.;
            for &node in nodes {
                cross_positions[node] = cross;
                cross += dimensions[node].1 + NODE_GAP;
            }
        }
        if direct[group] > 0. {
            cursor += direct[group] + NODE_GAP;
        }
        for &child in &siblings[group] {
            if bands[child] > 0. {
                pending.push((child, cursor));
                cursor += bands[child] + NODE_GAP;
            }
        }
    }

    let mut gaps = vec![if compact { 20.0f32 } else { 22. }; count];
    let mut edge_texts = Vec::with_capacity(graph.edges.len());
    for edge in &graph.edges {
        let text = edge
            .text
            .as_ref()
            .filter(|_| edge.stroke.line != Line::Hidden)
            .map(|text| Text::new(text, measure));
        if edge.stroke.line != Line::Hidden {
            let (lo, hi) = ordered(rank[edge.from], rank[edge.to]);
            let title = text
                .as_ref()
                .map_or(0., |text| axis.size(text.width + 14., text.height() + 4.).0);
            let reserved = if compact {
                36.0f32.max(title + 20.)
            } else {
                52.0f32.max(title + 24.)
            };
            gaps[lo] = gaps[lo].max(reserved);
            if hi > lo {
                gaps[hi - 1] = gaps[hi - 1].max(reserved);
            }
        }
        edge_texts.push(text);
    }
    let mut cursor = 0.;
    let layer_starts: Vec<_> = layer_sizes
        .iter()
        .zip(&gaps)
        .map(|(&size, &gap)| {
            let start = cursor;
            cursor += size + gap;
            start
        })
        .collect();
    let boxes: Vec<_> = dimensions
        .iter()
        .enumerate()
        .map(|(node, &(w, h))| {
            let layer = rank[node];
            Rect {
                x: layer_starts[layer] + (layer_sizes[layer] - w) / 2.,
                y: cross_positions[node],
                w,
                h,
            }
        })
        .collect();

    let mut scene = Scene::default();
    let mut group_bounds = vec![None::<Rect>; root];
    for ((node, bounds), text) in graph.nodes.iter().zip(&boxes).zip(texts) {
        let rect = axis.rect(*bounds);
        scene.nodes.push(BoxNode {
            rect,
            shape: node.shape,
            text,
            note: false,
        });
        if let Some(group) = node.group {
            group_bounds[group] =
                Some(group_bounds[group].map_or(rect, |bounds| bounds.union(rect)));
        }
    }
    for (index, title) in titles.into_iter().enumerate().rev() {
        if let Some(bounds) = group_bounds[index] {
            let top = GROUP_PAD * 2. + title.height();
            let width = bounds.w.max(title.width) + GROUP_PAD * 2.;
            let rect = Rect {
                x: bounds.x + (bounds.w - width) / 2.,
                y: bounds.y - top,
                w: width,
                h: bounds.h + top + GROUP_PAD,
            };
            if let Some(parent) = graph.groups[index].parent {
                group_bounds[parent] =
                    Some(group_bounds[parent].map_or(rect, |bounds| bounds.union(rect)));
            }
            scene.frames.push(Frame { rect, title });
        }
    }
    scene.frames.reverse();

    let mut outer = bands[root] + 12.;
    let mut connected = HashSet::new();
    for (edge, text) in graph.edges.into_iter().zip(edge_texts) {
        if edge.stroke.line == Line::Hidden {
            continue;
        }
        let (a, b) = (rank[edge.from], rank[edge.to]);
        let (from, to) = (boxes[edge.from], boxes[edge.to]);
        let (y1, y2) = (from.y + from.h / 2., to.y + to.h / 2.);
        let first = connected.insert(ordered(edge.from, edge.to));
        let (path, caption) = if edge.from == edge.to && first {
            let channel = layer_starts[a] + layer_sizes[a] + 20.;
            let offset = from.h.min(46.) * 0.27;
            let x = from.right()
                - match scene.nodes[edge.from].shape {
                    Shape::Circle | Shape::Start | Shape::End => from.w * 0.08,
                    Shape::Diamond => from.w * offset / from.h,
                    _ => 0.,
                };
            let left = y1 - offset;
            let right = y1 + offset;
            let text_offset = text.as_ref().map_or(0., |text| {
                axis.size(text.width + 14., text.height() + 4.).0 / 2. + 2.
            });
            (
                vec![
                    point(x, left),
                    point(channel, left),
                    point(channel, right),
                    point(x, right),
                ],
                point(channel + text_offset, y1),
            )
        } else {
            let (start, end) = if a <= b {
                (
                    point(from.right(), y1),
                    point(if a == b { to.right() } else { to.x }, y2),
                )
            } else {
                (point(from.x, y1), point(to.right(), y2))
            };
            let (lo, hi) = ordered(a, b);
            let before = |layer: usize| layer_starts[layer] - gaps[layer - 1] / 2.;
            let after = |layer: usize| layer_starts[layer] + layer_sizes[layer] + gaps[layer] / 2.;
            if hi - lo <= 1 && first {
                let channel = after(lo);
                (
                    vec![start, point(channel, y1), point(channel, y2), end],
                    point(channel, (y1 + y2) / 2.),
                )
            } else {
                let (exit, entry) = if a == b {
                    (after(a), after(a) + 8.)
                } else if a < b {
                    (after(a), before(b))
                } else {
                    (before(a), after(b))
                };
                let width = text
                    .as_ref()
                    .map_or(0., |text| axis.size(text.width + 14., text.height() + 4.).1);
                let track = outer + width / 2.;
                outer += width + 16.;
                (
                    vec![
                        start,
                        point(exit, y1),
                        point(exit, track),
                        point(entry, track),
                        point(entry, y2),
                        end,
                    ],
                    point((exit + entry) / 2., track),
                )
            }
        };
        scene.connectors.push(Connector {
            points: path.into_iter().map(|p| axis.point(p)).collect(),
            stroke: edge.stroke,
        });
        if let Some(text) = text {
            scene.caption(axis.point(caption), text, true);
        }
    }
    scene
}

fn ordered(a: usize, b: usize) -> (usize, usize) {
    (a.min(b), a.max(b))
}

fn sequence_layout(sequence: Sequence, measure: &impl Fn(&[Span]) -> f32) -> Scene {
    let mut scene = Scene::default();
    let participants: Vec<_> = sequence
        .participants
        .iter()
        .map(|label| Text::new(label, measure))
        .collect();
    let widths: Vec<_> = participants
        .iter()
        .map(|text| (text.width + 30.).max(74.))
        .collect();
    let header = participants.iter().map(Text::height).fold(0., f32::max) + 18.;
    let mut spaces: Vec<_> = widths
        .windows(2)
        .map(|pair| (pair[0] + pair[1]) / 2. + 44.)
        .collect();
    let event_texts: Vec<_> = sequence
        .events
        .iter()
        .map(|event| {
            let label = match event {
                Event::Message(edge) => edge.text.as_ref(),
                Event::Note { text, .. } | Event::Open(text) | Event::Branch(text) => Some(text),
                Event::End => None,
            };
            label.map(|label| Text::new(label, measure))
        })
        .collect();
    for (event, text) in sequence.events.iter().zip(&event_texts) {
        let Some(text) = text else {
            continue;
        };
        let required = text.width + 36.;
        let span = match event {
            Event::Message(edge) if edge.from == edge.to => {
                spaces.get_mut(edge.from).map(std::slice::from_mut)
            }
            Event::Message(edge) => {
                let (left, right) = ordered(edge.from, edge.to);
                Some(&mut spaces[left..right])
            }
            Event::Note {
                from,
                to,
                side: NoteSide::Over,
                ..
            } if from != to => {
                let (left, right) = ordered(*from, *to);
                Some(&mut spaces[left..right])
            }
            Event::Note {
                from,
                side: NoteSide::Left,
                ..
            } => from
                .checked_sub(1)
                .map(|index| std::slice::from_mut(&mut spaces[index])),
            Event::Note {
                from,
                side: NoteSide::Right,
                ..
            } => spaces.get_mut(*from).map(std::slice::from_mut),
            Event::Note {
                from,
                side: NoteSide::Over,
                ..
            } => {
                let half = required / 2.;
                if *from > 0 {
                    spaces[from - 1] = spaces[from - 1].max(half);
                }
                if let Some(space) = spaces.get_mut(*from) {
                    *space = space.max(half);
                }
                None
            }
            _ => None,
        };
        if let Some(span) = span {
            let missing = (required - span.iter().sum::<f32>()).max(0.) / span.len() as f32;
            for gap in span {
                *gap += missing;
            }
        }
    }
    let xs: Vec<_> = std::iter::once(0.)
        .chain(spaces.into_iter().scan(0., |x, gap| {
            *x += gap;
            Some(*x)
        }))
        .collect();
    for ((text, width), &x) in participants.into_iter().zip(widths).zip(&xs) {
        scene.nodes.push(BoxNode {
            rect: Rect::centered(point(x, header / 2.), width, header),
            shape: Shape::Pill,
            text,
            note: false,
        });
    }

    struct SequenceGroup {
        y: f32,
        title: Text,
        left: f32,
        right: f32,
        separators: Vec<(usize, Option<usize>)>,
    }

    let dashed = Stroke {
        line: Line::Dashed,
        ..Stroke::default()
    };
    let mut y = header + 10.;
    let mut groups: Vec<SequenceGroup> = vec![];
    let mut frames = vec![];
    for (event, text) in sequence.events.into_iter().zip(event_texts) {
        match event {
            Event::Message(edge) => {
                let text = text.unwrap();
                let (a, b) = (xs[edge.from], xs[edge.to]);
                let height = text.height();
                let line_y = y + height + 8.;
                let (points, label_x, extra) = if edge.from == edge.to {
                    let elbow = a + (text.width + 18.).max(40.);
                    (
                        vec![
                            point(a, line_y),
                            point(elbow, line_y),
                            point(elbow, line_y + 18.),
                            point(a, line_y + 18.),
                        ],
                        (a + elbow) / 2.,
                        18.,
                    )
                } else {
                    (vec![point(a, line_y), point(b, line_y)], (a + b) / 2., 0.)
                };
                if let Some(group) = groups.last_mut() {
                    let text_right = label_x + (text.width + 14.) / 2.;
                    group.right = group
                        .right
                        .max(text_right)
                        .max(points.iter().map(|p| p.x).fold(a, f32::max));
                }
                scene.caption(point(label_x, y + height / 2. + 3.), text, false);
                scene.connectors.push(Connector {
                    points,
                    stroke: edge.stroke,
                });
                y = line_y + extra + 14.;
            }
            Event::Note { from, to, side, .. } => {
                let text = text.unwrap();
                let (a, b) = (xs[from], xs[to]);
                let w = (text.width + 26.).max(54.);
                let x = match side {
                    NoteSide::Left => a - 10. - w / 2.,
                    NoteSide::Right => a + 10. + w / 2.,
                    NoteSide::Over => (a + b) / 2.,
                };
                let h = text.height() + 14.;
                let rect = Rect::centered(point(x, y + h / 2.), w, h);
                if let Some(group) = groups.last_mut() {
                    group.left = group.left.min(rect.x);
                    group.right = group.right.max(rect.right());
                }
                scene.nodes.push(BoxNode {
                    rect,
                    shape: Shape::Rounded,
                    text,
                    note: true,
                });
                y += h + 10.;
            }
            Event::Open(_) => {
                let title = text.unwrap();
                let height = title.height();
                groups.push(SequenceGroup {
                    y,
                    title,
                    left: -12.,
                    right: xs[xs.len() - 1] + 12.,
                    separators: vec![],
                });
                y += height + 14.;
            }
            Event::Branch(_) => {
                let text = text.unwrap();
                let height = text.height();
                let connector = scene.connectors.len();
                scene.connectors.push(Connector {
                    points: vec![point(0., y), point(0., y)],
                    stroke: dashed,
                });
                let caption = scene.captions.len();
                scene.caption(point(0., y + height / 2. + 4.), text, true);
                let caption = (caption < scene.captions.len()).then_some(caption);
                groups
                    .last_mut()
                    .unwrap()
                    .separators
                    .push((connector, caption));
                y += height + 12.;
            }
            Event::End => {
                let group = groups.pop().unwrap();
                let content_width = group
                    .separators
                    .iter()
                    .filter_map(|(_, caption)| caption.map(|index| scene.captions[index].rect.w))
                    .fold(group.title.width, f32::max);
                let rect = Rect {
                    x: group.left - GROUP_PAD,
                    y: group.y,
                    w: (group.right - group.left).max(content_width) + 2. * GROUP_PAD,
                    h: y - group.y,
                };
                for (connector, caption) in group.separators {
                    scene.connectors[connector].points[0].x = rect.x;
                    scene.connectors[connector].points[1].x = rect.right();
                    if let Some(caption) = caption {
                        scene.captions[caption].rect.x = rect.x + GROUP_PAD;
                    }
                }
                if let Some(parent) = groups.last_mut() {
                    parent.left = parent.left.min(rect.x);
                    parent.right = parent.right.max(rect.right());
                }
                frames.push(Frame {
                    rect,
                    title: group.title,
                });
                y += 10.;
            }
        }
    }
    // 生命线位于消息、注释和分组分隔线下方。
    scene.connectors.splice(
        0..0,
        xs.into_iter().map(|x| Connector {
            points: vec![point(x, header), point(x, y + 8.)],
            stroke: dashed,
        }),
    );
    frames.reverse();
    scene.frames = frames;
    scene
}
