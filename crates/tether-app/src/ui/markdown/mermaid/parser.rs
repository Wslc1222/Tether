use std::collections::HashMap;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Span {
    pub(super) text: String,
    pub(super) bold: bool,
    pub(super) code: bool,
}

pub(super) type Label = Vec<Vec<Span>>;

pub(super) fn label(mut source: &str) -> Label {
    let mut lines = vec![vec![]];
    let (mut bold, mut code) = (0usize, 0usize);
    while !source.is_empty() {
        if let Some(rest) = source
            .strip_prefix("\\n")
            .or_else(|| source.strip_prefix('\n'))
        {
            lines.push(vec![]);
            source = rest;
            continue;
        }
        if let Some((name, tail)) = html_tag(source) {
            let closing = source.starts_with("</");
            if name.eq_ignore_ascii_case("br") {
                lines.push(vec![]);
            } else if name.eq_ignore_ascii_case("b") || name.eq_ignore_ascii_case("strong") {
                bold = if closing {
                    bold.saturating_sub(1)
                } else {
                    bold + 1
                };
            } else if name.eq_ignore_ascii_case("code") {
                code = if closing {
                    code.saturating_sub(1)
                } else {
                    code + 1
                };
            }
            source = tail;
            continue;
        }
        let (piece, rest) = [
            ("&lt;", "<"),
            ("&gt;", ">"),
            ("&amp;", "&"),
            ("&quot;", "\""),
            ("&apos;", "'"),
            ("&nbsp;", " "),
            (r#"\""#, "\""),
        ]
        .into_iter()
        .find_map(|(entity, decoded)| source.strip_prefix(entity).map(|rest| (decoded, rest)))
        .unwrap_or_else(|| source.split_at(source.chars().next().unwrap().len_utf8()));
        let line: &mut Vec<Span> = lines.last_mut().unwrap();
        if let Some(span) = line
            .last_mut()
            .filter(|span| span.bold == (bold > 0) && span.code == (code > 0))
        {
            span.text.push_str(piece);
        } else {
            line.push(Span {
                text: piece.into(),
                bold: bold > 0,
                code: code > 0,
            });
        }
        source = rest;
    }
    lines
}

fn html_tag(source: &str) -> Option<(&str, &str)> {
    let tag = source.strip_prefix('<')?;
    let tag = tag.strip_prefix('/').unwrap_or(tag);
    if !tag.starts_with(|ch: char| ch.is_ascii_alphabetic()) {
        return None;
    }
    let end = tag.find(|ch: char| !(ch.is_ascii_alphanumeric() || matches!(ch, '-' | ':')))?;
    let name = &tag[..end];
    if !tag[end..].starts_with(|ch: char| ch.is_ascii_whitespace() || matches!(ch, '/' | '>')) {
        return None;
    }
    let mut quote = None;
    for (index, ch) in tag[end..].char_indices() {
        match quote {
            Some(delimiter) if delimiter == ch => quote = None,
            None if matches!(ch, '"' | '\'') => quote = Some(ch),
            None if ch == '>' => return Some((name, &tag[end + index + 1..])),
            None if ch == '<' => return None,
            _ => {}
        }
    }
    None
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Flow,
    State,
    Class,
    Er,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Direction {
    LeftRight,
    RightLeft,
    #[default]
    TopBottom,
    BottomTop,
}

impl Direction {
    fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "LR" => Self::LeftRight,
            "RL" => Self::RightLeft,
            "TB" | "TD" => Self::TopBottom,
            "BT" => Self::BottomTop,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Shape {
    Rect,
    #[default]
    Rounded,
    Pill,
    Subroutine,
    Cylinder,
    Circle,
    Diamond,
    Hexagon,
    Start,
    End,
}

const SHAPES: [(&str, &str, Shape); 8] = [
    ("([", "])", Shape::Pill),
    ("[[", "]]", Shape::Subroutine),
    ("[(", ")]", Shape::Cylinder),
    ("((", "))", Shape::Circle),
    ("{{", "}}", Shape::Hexagon),
    ("[", "]", Shape::Rect),
    ("(", ")", Shape::Rounded),
    ("{", "}", Shape::Diamond),
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Line {
    #[default]
    Solid,
    Thick,
    Dashed,
    Hidden,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Marker {
    #[default]
    None,
    Arrow,
    Open,
    Cross,
    Triangle,
    Diamond,
    FilledDiamond,
    Cardinality {
        many: bool,
        optional: bool,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Stroke {
    pub(super) line: Line,
    pub(super) start: Marker,
    pub(super) end: Marker,
}

pub(super) struct Edge {
    pub(super) from: usize,
    pub(super) to: usize,
    pub(super) stroke: Stroke,
    pub(super) text: Option<Label>,
}

pub(super) struct Node {
    pub(super) text: Label,
    pub(super) shape: Shape,
    pub(super) group: Option<usize>,
}

pub(super) struct Group {
    pub(super) text: Label,
    pub(super) parent: Option<usize>,
}

#[derive(Default)]
pub(super) struct Graph {
    pub(super) direction: Direction,
    pub(super) nodes: Vec<Node>,
    pub(super) edges: Vec<Edge>,
    pub(super) groups: Vec<Group>,
    ids: HashMap<String, usize>,
}

impl Graph {
    fn node(
        &mut self,
        id: &str,
        appearance: Option<(Label, Shape)>,
        group: Option<usize>,
    ) -> usize {
        if let Some(&index) = self.ids.get(id) {
            let node = &mut self.nodes[index];
            if let Some((text, shape)) = appearance {
                node.text = text;
                node.shape = shape;
            }
            node.group = node.group.or(group);
            return index;
        }
        let index = self.nodes.len();
        self.ids.insert(id.into(), index);
        let (text, shape) = appearance.unwrap_or_else(|| (label(id), Shape::default()));
        self.nodes.push(Node { text, shape, group });
        index
    }

    fn state_point(&mut self, shape: Shape) -> usize {
        let index = self.nodes.len();
        self.nodes.push(Node {
            text: vec![],
            shape,
            group: None,
        });
        index
    }

    pub(super) fn ids_bytes(&self) -> usize {
        self.ids
            .keys()
            .map(|k| std::mem::size_of::<(String, usize)>() + k.len())
            .sum()
    }
}

pub(super) enum NoteSide {
    Left,
    Right,
    Over,
}

pub(super) enum Event {
    Message(Edge),
    Note {
        from: usize,
        to: usize,
        side: NoteSide,
        text: Label,
    },
    Open(Label),
    Branch(Label),
    End,
}

#[derive(Default)]
pub(super) struct Sequence {
    pub(super) participants: Vec<Label>,
    pub(super) events: Vec<Event>,
    ids: HashMap<String, usize>,
}

impl Sequence {
    fn participant(&mut self, id: &str, alias: Option<&str>) -> usize {
        if let Some(&index) = self.ids.get(id) {
            if let Some(alias) = alias {
                self.participants[index] = label(alias);
            }
            return index;
        }
        let index = self.participants.len();
        self.ids.insert(id.into(), index);
        self.participants.push(label(alias.unwrap_or(id)));
        index
    }

    pub(super) fn ids_bytes(&self) -> usize {
        self.ids
            .keys()
            .map(|k| std::mem::size_of::<(String, usize)>() + k.len())
            .sum()
    }
}

pub(super) enum Diagram {
    Graph(Kind, Graph),
    Sequence(Sequence),
}

pub(super) fn parse(source: &str) -> Option<Diagram> {
    let source = source.trim_start_matches('\u{feff}');
    let mut raw_lines = source.lines();
    let header = raw_lines
        .by_ref()
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.starts_with("%%"))?;
    let (declaration, first) = header.split_once(';').unwrap_or((header, ""));
    let (declaration, first) = declaration
        .split_once("%%")
        .map_or((declaration.trim(), first), |(value, _)| (value.trim(), ""));
    let (name, rest) = word(declaration);
    if matches!(name, "flowchart" | "graph") {
        let direction = if rest.is_empty() {
            Direction::default()
        } else {
            Direction::parse(rest)?
        };
        return parse_flow(std::iter::once(first).chain(raw_lines), direction)
            .map(|graph| Diagram::Graph(Kind::Flow, graph));
    }
    let lines = std::iter::once(first)
        .chain(raw_lines)
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with("%%"));
    match name {
        _ if !rest.is_empty() => None,
        "stateDiagram" | "stateDiagram-v2" => {
            parse_state(lines).map(|graph| Diagram::Graph(Kind::State, graph))
        }
        "sequenceDiagram" => parse_sequence(lines).map(Diagram::Sequence),
        "classDiagram" => {
            parse_entities(lines, Kind::Class).map(|graph| Diagram::Graph(Kind::Class, graph))
        }
        "erDiagram" => parse_entities(lines, Kind::Er).map(|graph| Diagram::Graph(Kind::Er, graph)),
        _ => None,
    }
}

fn word(source: &str) -> (&str, &str) {
    source
        .split_once(char::is_whitespace)
        .map_or((source, ""), |(head, tail)| (head, tail.trim_start()))
}

fn identifier(source: &str) -> Option<(&str, &str)> {
    let mut chars = source.char_indices().peekable();
    let ident = |ch: char| ch.is_alphanumeric() || ch == '_';
    let (_, first) = chars.next()?;
    if !ident(first) {
        return None;
    }
    while let Some((index, ch)) = chars.next() {
        if !(ident(ch)
            || (matches!(ch, '-' | '.') && chars.peek().is_some_and(|(_, next)| ident(*next))))
        {
            return Some((&source[..index], source[index..].trim_start()));
        }
    }
    Some((source, ""))
}

fn delimited<'a>(source: &'a str, close: &str) -> Option<(&'a str, &'a str)> {
    let mut quoted = false;
    let mut escaped = false;
    let mut html_end = 0;
    let mut nested = vec![];
    let node_label = close.starts_with([']', '}', ')']);
    for (index, ch) in source.char_indices() {
        if index < html_end {
            continue;
        }
        if escaped {
            escaped = false;
            continue;
        }
        if let Some(rest) = (!quoted && nested.is_empty())
            .then(|| source[index..].strip_prefix(close))
            .flatten()
        {
            let text = source[..index].trim();
            return Some((
                text.strip_prefix('"')
                    .and_then(|text| text.strip_suffix('"'))
                    .unwrap_or(text),
                rest.trim_start(),
            ));
        }
        if !quoted {
            if let Some((_, rest)) = html_tag(&source[index..]) {
                html_end = source.len() - rest.len();
                continue;
            }
            if node_label {
                match ch {
                    '[' => nested.push(']'),
                    '(' => nested.push(')'),
                    '{' => nested.push('}'),
                    ch if nested.last() == Some(&ch) => {
                        nested.pop();
                    }
                    _ => {}
                }
            }
        }
        if ch == '"' {
            quoted = !quoted;
        }
        escaped = ch == '\\' && quoted;
    }
    None
}

/// 切分流程图语句，同时保留带引号、围括号或竖线的标签内容。
fn flow_statements(source: &str) -> Option<Vec<&str>> {
    let mut statements = vec![];
    let mut stack = vec![];
    let (mut start, mut quoted, mut escaped, mut pipe, mut comment) =
        (0, false, false, false, false);
    let mut entity_start = None;
    let mut html_end = 0;
    for (index, ch) in source.char_indices() {
        if index < html_end {
            continue;
        }
        if comment {
            if ch == '\n' {
                comment = false;
                start = index + 1;
            }
            continue;
        }
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '"' {
            quoted = !quoted;
        }
        if quoted {
            escaped = ch == '\\';
            continue;
        }
        if ch == '<' {
            if let Some((_, rest)) = html_tag(&source[index..]) {
                html_end = source.len() - rest.len();
                continue;
            }
        }
        if stack.is_empty() && ch == '|' {
            pipe = !pipe;
        }
        if pipe {
            continue;
        }
        if stack.is_empty() && source[index..].starts_with("%%") {
            statements.push(source[start..index].trim());
            comment = true;
            continue;
        }
        match ch {
            '[' => stack.push(']'),
            '(' => stack.push(')'),
            '{' => stack.push('}'),
            ']' | ')' | '}' if stack.last() == Some(&ch) => {
                stack.pop();
            }
            '&' => entity_start = Some(index + 1),
            ';' | '\n' if stack.is_empty() => {
                if ch == ';'
                    && entity_start.is_some_and(|begin| {
                        matches!(
                            &source[begin..index],
                            "amp" | "lt" | "gt" | "quot" | "apos" | "nbsp"
                        )
                    })
                {
                    continue;
                }
                statements.push(source[start..index].trim());
                start = index + 1;
                entity_start = None;
            }
            _ => {}
        }
    }
    if quoted || pipe || !stack.is_empty() {
        return None;
    }
    if !comment {
        statements.push(source[start..].trim());
    }
    Some(statements)
}

fn flow_node<'a>(
    graph: &mut Graph,
    source: &'a str,
    group: Option<usize>,
) -> Option<(usize, &'a str)> {
    let (id, rest) = identifier(source)?;
    for (open, close, shape) in SHAPES {
        if let Some(body) = rest.strip_prefix(open) {
            let (text, tail) = delimited(body, close)?;
            return Some((graph.node(id, Some((label(text), shape)), group), tail));
        }
    }
    Some((graph.node(id, None, group), rest))
}

const FLOW_EDGES: [(&str, Line, Marker, Marker); 7] = [
    ("<-->", Line::Solid, Marker::Arrow, Marker::Arrow),
    ("-.->", Line::Dashed, Marker::None, Marker::Arrow),
    ("-->", Line::Solid, Marker::None, Marker::Arrow),
    ("==>", Line::Thick, Marker::None, Marker::Arrow),
    ("---", Line::Solid, Marker::None, Marker::None),
    ("-.-", Line::Dashed, Marker::None, Marker::None),
    ("~~~", Line::Hidden, Marker::None, Marker::None),
];

fn flow_edge(source: &str) -> Option<(Stroke, Option<Label>, &str)> {
    for (symbol, line, start, end) in FLOW_EDGES {
        if let Some(tail) = source.strip_prefix(symbol) {
            let tail = tail.trim_start();
            let (text, tail) = if let Some(text) = tail.strip_prefix('|') {
                let (text, tail) = delimited(text, "|")?;
                (Some(label(text)), tail)
            } else {
                (None, tail)
            };
            return Some((Stroke { line, start, end }, text, tail));
        }
    }
    for (open, close, line) in [
        ("--", "-->", Line::Solid),
        ("-.", ".->", Line::Dashed),
        ("==", "==>", Line::Thick),
    ] {
        if let Some(body) = source.strip_prefix(open) {
            let (text, tail) = delimited(body.trim_start(), close)?;
            return Some((
                Stroke {
                    line,
                    end: Marker::Arrow,
                    ..Stroke::default()
                },
                Some(label(text)),
                tail,
            ));
        }
    }
    None
}

fn parse_flow<'a>(lines: impl Iterator<Item = &'a str>, direction: Direction) -> Option<Graph> {
    let mut graph = Graph {
        direction,
        ..Graph::default()
    };
    let mut group = None;
    let source = lines.collect::<Vec<_>>().join("\n");
    for statement in flow_statements(&source)?
        .into_iter()
        .filter(|line| !line.is_empty())
    {
        let (name, rest) = word(statement);
        match name {
            "classDef" | "class" | "style" | "linkStyle" | "click" => continue,
            "direction" if Direction::parse(rest).is_some() => continue,
            "subgraph" => {
                if rest.is_empty() {
                    return None;
                }
                let title = if let Some(text) =
                    identifier(rest).and_then(|(_, text)| text.strip_prefix('['))
                {
                    let (title, tail) = delimited(text, "]")?;
                    if !tail.is_empty() {
                        return None;
                    }
                    title
                } else {
                    rest.trim_matches('"')
                };
                let index = graph.groups.len();
                graph.groups.push(Group {
                    text: label(title),
                    parent: group,
                });
                group = Some(index);
                continue;
            }
            "end" if rest.is_empty() => {
                group = graph.groups.get(group?)?.parent;
                continue;
            }
            _ => {}
        }
        let mut tail = statement;
        let mut previous = vec![];
        let mut connection: Option<(Stroke, Option<Label>)> = None;
        loop {
            let mut nodes = vec![];
            loop {
                let (node, rest) = flow_node(&mut graph, tail, group)?;
                nodes.push(node);
                tail = rest;
                if let Some(rest) = tail.strip_prefix('&') {
                    tail = rest.trim_start();
                } else {
                    break;
                }
            }
            if let Some((stroke, text)) = connection.take() {
                for &from in &previous {
                    for &to in &nodes {
                        graph.edges.push(Edge {
                            from,
                            to,
                            stroke,
                            text: text.clone(),
                        });
                    }
                }
            }
            if tail.is_empty() {
                break;
            }
            let (stroke, text, rest) = flow_edge(tail)?;
            connection = Some((stroke, text));
            previous = nodes;
            tail = rest;
        }
    }
    (group.is_none() && !graph.nodes.is_empty()).then_some(graph)
}

fn parse_state<'a>(lines: impl Iterator<Item = &'a str>) -> Option<Graph> {
    let mut graph = Graph::default();
    for line in lines {
        let (name, rest) = word(line);
        if name == "direction" {
            graph.direction = Direction::parse(rest)?;
        } else if name == "state" {
            if let Some(rest) = rest.strip_prefix('"') {
                let mut escaped = false;
                let end = rest.char_indices().find_map(|(index, ch)| {
                    let closes = !escaped && ch == '"';
                    escaped = !escaped && ch == '\\';
                    closes.then_some(index)
                })?;
                let (as_word, id) = word(rest[end + 1..].trim_start());
                let (id, tail) = identifier(id)?;
                if as_word != "as" || !tail.is_empty() {
                    return None;
                }
                graph.node(id, Some((label(&rest[..end]), Shape::Rounded)), None);
            } else {
                let (id, tail) = identifier(rest)?;
                if !tail.is_empty() {
                    return None;
                }
                graph.node(id, None, None);
            }
        } else if let Some((from, rest)) = line.split_once("-->") {
            let (to, text) = rest
                .split_once(':')
                .map_or((rest, None), |(to, text)| (to, Some(label(text.trim()))));
            let mut endpoint = |id: &str, shape| {
                if id.trim() == "[*]" {
                    Some(graph.state_point(shape))
                } else {
                    let (id, tail) = identifier(id.trim())?;
                    tail.is_empty().then(|| graph.node(id, None, None))
                }
            };
            let from = endpoint(from, Shape::Start)?;
            let to = endpoint(to, Shape::End)?;
            graph.edges.push(Edge {
                from,
                to,
                stroke: Stroke {
                    end: Marker::Arrow,
                    ..Stroke::default()
                },
                text,
            });
        } else if let Some((id, description)) = line.split_once(':') {
            let (id, tail) = identifier(id.trim())?;
            if !tail.is_empty() {
                return None;
            }
            graph.node(id, Some((label(description.trim()), Shape::Rounded)), None);
        } else {
            return None;
        }
    }
    (!graph.nodes.is_empty()).then_some(graph)
}

fn parse_sequence<'a>(lines: impl Iterator<Item = &'a str>) -> Option<Sequence> {
    const ARROWS: [(&str, Line, Marker); 8] = [
        ("-->>", Line::Dashed, Marker::Arrow),
        ("->>", Line::Solid, Marker::Arrow),
        ("-->", Line::Dashed, Marker::None),
        ("->", Line::Solid, Marker::None),
        ("--x", Line::Dashed, Marker::Cross),
        ("-x", Line::Solid, Marker::Cross),
        ("--)", Line::Dashed, Marker::Open),
        ("-)", Line::Solid, Marker::Open),
    ];
    let mut sequence = Sequence::default();
    let mut groups = vec![];
    for line in lines {
        let (name, rest) = word(line);
        let event = match name {
            "participant" | "actor" => {
                let (id, tail) = identifier(rest)?;
                let alias = if tail.is_empty() {
                    None
                } else {
                    let (as_word, alias) = word(tail);
                    if as_word != "as" || alias.is_empty() {
                        return None;
                    }
                    Some(alias.trim_matches('"'))
                };
                sequence.participant(id, alias);
                continue;
            }
            "autonumber" | "activate" | "deactivate" | "title" => continue,
            "alt" | "opt" | "loop" | "par" => {
                groups.push(name);
                Event::Open(label(line))
            }
            "else" if groups.last() == Some(&"alt") => Event::Branch(label(line)),
            "and" if groups.last() == Some(&"par") => Event::Branch(label(line)),
            "end" if rest.is_empty() => {
                groups.pop()?;
                Event::End
            }
            _ => {
                let (statement, text) = line.split_once(':')?;
                let text = label(text.trim());
                if name.eq_ignore_ascii_case("note") {
                    let (side, ids) = [
                        ("left of ", NoteSide::Left),
                        ("right of ", NoteSide::Right),
                        ("over ", NoteSide::Over),
                    ]
                    .into_iter()
                    .find_map(|(prefix, side)| {
                        statement[name.len()..]
                            .trim_start()
                            .strip_prefix(prefix)
                            .map(|ids| (side, ids))
                    })?;
                    let (from, rest) = identifier(ids.trim())?;
                    let from = sequence.participant(from, None);
                    let to = if let Some(rest) = rest.strip_prefix(',') {
                        let (id, tail) = identifier(rest.trim_start())?;
                        if !tail.is_empty() || !matches!(side, NoteSide::Over) {
                            return None;
                        }
                        sequence.participant(id, None)
                    } else if rest.is_empty() {
                        from
                    } else {
                        return None;
                    };
                    Event::Note {
                        from,
                        to,
                        side,
                        text,
                    }
                } else {
                    let (from, to, line, end) =
                        statement.match_indices('-').find_map(|(offset, _)| {
                            let (from, rest) = identifier(statement[..offset].trim_end())?;
                            if !rest.is_empty() {
                                return None;
                            }
                            let (line, end, tail) =
                                ARROWS.into_iter().find_map(|(symbol, line, end)| {
                                    statement[offset..]
                                        .strip_prefix(symbol)
                                        .map(|rest| (line, end, rest))
                                })?;
                            let (to, tail) = identifier(
                                tail.trim_start()
                                    .trim_start_matches(['+', '-'])
                                    .trim_start(),
                            )?;
                            tail.is_empty().then_some((from, to, line, end))
                        })?;
                    let from = sequence.participant(from, None);
                    let to = sequence.participant(to, None);
                    Event::Message(Edge {
                        from,
                        to,
                        stroke: Stroke {
                            line,
                            end,
                            ..Stroke::default()
                        },
                        text: Some(text),
                    })
                }
            }
        };
        sequence.events.push(event);
    }
    (groups.is_empty() && !sequence.participants.is_empty()).then_some(sequence)
}

fn relationship(source: &str, kind: Kind) -> Option<(Stroke, &str)> {
    if kind == Kind::Er {
        let (left, rest) = source.split_at_checked(2)?;
        let (line, tail) = rest
            .strip_prefix("--")
            .map(|tail| (Line::Solid, tail))
            .or_else(|| rest.strip_prefix("..").map(|tail| (Line::Dashed, tail)))?;
        let (right, tail) = tail.split_at_checked(2)?;
        let cardinality = |symbol| {
            Some(match symbol {
                "||" => Marker::Cardinality {
                    many: false,
                    optional: false,
                },
                "|o" | "o|" => Marker::Cardinality {
                    many: false,
                    optional: true,
                },
                "}|" | "|{" => Marker::Cardinality {
                    many: true,
                    optional: false,
                },
                "}o" | "o{" => Marker::Cardinality {
                    many: true,
                    optional: true,
                },
                _ => return None,
            })
        };
        return Some((
            Stroke {
                line,
                start: cardinality(left)?,
                end: cardinality(right)?,
            },
            tail.trim_start(),
        ));
    }
    let (start, rest) = [
        ("<|", Marker::Triangle),
        ("<", Marker::Open),
        ("*", Marker::FilledDiamond),
        ("o", Marker::Diamond),
    ]
    .into_iter()
    .find_map(|(prefix, marker)| source.strip_prefix(prefix).map(|tail| (marker, tail)))
    .unwrap_or((Marker::None, source));
    let (line, rest) = rest
        .strip_prefix("--")
        .map(|tail| (Line::Solid, tail))
        .or_else(|| rest.strip_prefix("..").map(|tail| (Line::Dashed, tail)))?;
    let (end, tail) = [
        ("|>", Marker::Triangle),
        (">", Marker::Open),
        ("*", Marker::FilledDiamond),
        ("o", Marker::Diamond),
    ]
    .into_iter()
    .find_map(|(suffix, marker)| rest.strip_prefix(suffix).map(|tail| (marker, tail)))
    .unwrap_or((Marker::None, rest));
    Some((Stroke { line, start, end }, tail.trim_start()))
}

fn parse_entities<'a>(lines: impl Iterator<Item = &'a str>, kind: Kind) -> Option<Graph> {
    let mut graph = Graph::default();
    let mut entity: Option<usize> = None;
    for line in lines {
        if let Some(index) = entity {
            let (members, close) = line
                .split_once('}')
                .map_or((line, None), |(items, tail)| (items.trim(), Some(tail)));
            if !members.is_empty() {
                graph.nodes[index].text.extend(label(members));
            }
            if let Some(tail) = close {
                if !tail.trim().is_empty() {
                    return None;
                }
                entity = None;
            }
            continue;
        }
        let (name, rest) = word(line);
        if name == "direction" {
            graph.direction = Direction::parse(rest)?;
            continue;
        }
        let declaration = name == "class" && kind == Kind::Class;
        let (id, tail) = identifier(if declaration { rest } else { line })?;
        if let Some((stroke, tail)) = relationship(tail, kind) {
            let (other, tail) = identifier(tail)?;
            let text = if let Some(text) = tail.strip_prefix(':') {
                Some(label(text.trim().trim_matches('"')))
            } else if tail.is_empty() {
                None
            } else {
                return None;
            };
            let from = graph.node(id, None, None);
            let to = graph.node(other, None, None);
            graph.edges.push(Edge {
                from,
                to,
                stroke,
                text,
            });
        } else if let Some(members) = tail.strip_prefix('{') {
            let index = graph.node(id, None, None);
            let (members, close) = members
                .trim()
                .split_once('}')
                .map_or((members.trim(), None), |(items, tail)| {
                    (items.trim(), Some(tail))
                });
            if !members.is_empty() {
                graph.nodes[index].text.extend(label(members));
            }
            if let Some(tail) = close {
                if !tail.trim().is_empty() {
                    return None;
                }
            } else {
                entity = Some(index);
            }
        } else if (declaration || kind == Kind::Er) && tail.is_empty() {
            graph.node(id, None, None);
        } else {
            let member = tail.strip_prefix(':').filter(|_| kind == Kind::Class)?;
            let index = graph.node(id, None, None);
            graph.nodes[index].text.extend(label(member.trim()));
        }
    }
    (entity.is_none() && !graph.nodes.is_empty()).then_some(graph)
}
