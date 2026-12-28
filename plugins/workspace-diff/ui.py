from __future__ import annotations

from collections import Counter
from pathlib import Path

from git_backend import Change, Preview, RepoGroup

PANEL = "right_panel"
TAB = "command_tab"
MODAL = "modal"
POPOVER = "popover"
EDITOR_KEY = "workspace-diff-editor"
TONES = {"M": "warning", "A": "success", "D": "danger", "R": "info", "?": "muted"}
CARD_CATEGORIES = {"all": "全部", "modified": "修改", "added": "新增", "other": "删改"}
FILE_HEIGHT = 31
REPO_HEIGHT = 30
LIST_CHROME = 10  # 陶瓷列表卡上下内边距 4+4 与描边 1+1
PEEK_BASE_HEIGHT = 18  # 微预览上下外边距 6 + 内边距 10 + 描边 2
PEEK_LINE_HEIGHT = 16  # mono 行高
PEEK_NOTE_HEIGHT = PEEK_BASE_HEIGHT + PEEK_LINE_HEIGHT
# 桌面最小高度 540，浮卡上沿 103、下沿 19。两种形态共用最小可用高度。
CARD_HEIGHT = min(480, 560, 540 - 103 - 19)
CARD_CHROME = 20 + 18 + 2  # 宿主内边距、物理拉手、描边
LANGUAGES = {
    "rs": "Rust", "py": "Python", "js": "JavaScript", "mjs": "JavaScript", "cjs": "JavaScript",
    "ts": "TypeScript", "tsx": "TSX", "jsx": "JSX", "html": "HTML", "css": "CSS", "vue": "Vue",
    "json": "JSON", "md": "Markdown", "toml": "TOML", "yaml": "YAML", "yml": "YAML",
    "swift": "Swift", "c": "C", "h": "C", "cpp": "C++", "hpp": "C++", "cc": "C++",
    "sh": "Shell", "zsh": "Shell", "kt": "Kotlin", "go": "Go", "java": "Java", "rb": "Ruby",
    "cs": "C#", "sql": "SQL", "xml": "XML", "txt": "纯文本",
}


def row(children, *, height=None, gap=4, padding=0, **options):
    style = {"gap": gap, "padding": padding, **options.pop("node_style", {})}
    if height is not None:
        style.update(height=height, flex_shrink=0)
    return dict(kind="row", wrap=False, align="center", node_style=style, children=children, **options)


def flexible(label, tone="neutral", tooltip=None):
    return dict(kind="box", grow=True, tooltip=tooltip or label, children=[text(label, tone)])


def hunk_button(count, index):
    if not count:
        # 保留补丁锚点，首次后台比对完成时不需要重发正文。
        return dict(kind="box", key="diff-hunk", visible=False, children=[])
    prefix = f"{index}/" if index else ""
    return dict(kind="button", key="diff-hunk", label=f"{prefix}{count} 处变更 ↓",
                tooltip="下一处变更 · ⌥↓ / 上一处 · ⌥↑", size="xs", tone="ghost",
                diff_action="next_hunk", diff_key=EDITOR_KEY)


def text(value: str, tone: str = "neutral") -> dict:
    return {"kind": "text", "value": value, "style": "caption", "tone": tone, "truncate": True}


def button(action: str, icon: str, label: str, **options) -> dict:
    return {"kind": "button", "icon_only": True, "icon": icon, "label": label,
            "action_id": action, "tooltip": label, "tone": "ghost", "size": "xs", **options}


def totals(added: int, deleted: int) -> list[dict]:
    return [dict(kind="text", value=value, style="caption", tone=tone, max_lines=1,
                 truncate=False, node_style=dict(flex_shrink=0))
            for value, tone in ((f"+{added}", "success"), (f"−{deleted}", "danger"))]


def cursor_position(cursor: tuple[int, int]) -> dict:
    return {**text(f"行 {cursor[0]}，列 {cursor[1]}", "muted"), "key": "diff-cursor"}


def repository_ratio(repositories: dict[str, RepoGroup]) -> str:
    changed = sum(bool(group.changes) for group in repositories.values())
    return f"{changed}/{len(repositories)}"


def change_category(change: Change) -> str:
    if change.status == "M":
        return "modified"
    if change.status in ("A", "?"):
        return "added"
    return "other"


def category_counts(changes: list[Change]) -> dict[str, int]:
    counts = {"all": len(changes), "modified": 0, "added": 0, "other": 0}
    for item in changes:
        counts[change_category(item)] += 1
    return counts


def filter_by_category(changes: list[Change], category: str) -> list[Change]:
    if category == "all":
        return changes
    return [item for item in changes if change_category(item) == category]


def categories(changes, active, card=False):
    counts = category_counts(changes)
    return dict(kind="segmented", key="overview-category" if card else "diff-category",
                action_id="overview.category" if card else "diff.category",
                selected=active, full_width=True,
                options=[dict(value=k, label=label) for k, label in CARD_CATEGORIES.items() if counts[k]])


def ceramic_style(*, radius=14, padding=None, margin=None, gap=None, **extra):
    style = dict(
        bg="$surface.elevated",
        border_width=1,
        border_color="$border.hairline",
        radius=radius,
        elevation="card",
        inner_highlight=True,
    )
    if padding is not None:
        style["padding"] = padding
    if margin is not None:
        style["margin"] = margin
    if gap is not None:
        style["gap"] = gap
    style.update(extra)
    return style


def icon_well(name: str, *, size: int = 15, box_size: int = 30, radius: int = 10) -> dict:
    return dict(
        kind="box",
        width=box_size,
        height=box_size,
        align="center",
        justify="center",
        node_style=ceramic_style(radius=radius, flex_shrink=0),
        children=[dict(kind="icon", name=name, size=size, tone="accent")],
    )


def peek_height(peek_diff) -> int:
    if not peek_diff:
        return 0
    if peek_diff.note:
        return PEEK_NOTE_HEIGHT
    return PEEK_BASE_HEIGHT + len(peek_diff.lines) * PEEK_LINE_HEIGHT


def micro_peek_node(repo_id: str, item: Change, peek_diff) -> dict:
    if peek_diff.note:
        children = [dict(kind="text", value=peek_diff.note, style="caption", tone="muted",
                         max_lines=1, truncate=True)]
    else:
        children = []
        for kind, code in peek_diff.lines:
            if kind == "add":
                prefix, tone = "+", "success"
            elif kind == "del":
                prefix, tone = "−", "danger"
            else:
                prefix, tone = " ", "muted"
            children.append(dict(kind="text", value=f"{prefix} {code}", style="mono", tone=tone,
                                 max_lines=1, truncate=True))
    return dict(
        kind="box",
        key="overview-peek",
        action_id="overview.select",
        payload=dict(repo_id=repo_id, path=item.path),
        tooltip="点击打开完整 Diff 编辑器",
        accent_bar=True,
        border=True,
        node_style=dict(
            bg="$surface.soft",
            border_width=1,
            border_color="$border.hairline",
            radius=9,
            padding=[5, 8, 5, 8],
            margin=[2, 4, 4, 22],
            gap=0,
            hover=dict(bg="$tint.soft"),
        ),
        children=children,
    )


def summary(changes, *, card: bool = False):
    added = sum(c.additions for c in changes)
    deleted = sum(c.deletions for c in changes)
    total = added + deleted
    segments = [
        dict(kind="box", children=[], height=3,
             node_style=dict(bg=color, flex_grow=100 * n / total, width=0))
        for n, color in ((added, "$status.ok"), (deleted, "$status.error")) if n
    ]
    meter = row(segments, key="wd-meter", height=3, gap=2,
                node_style=dict(bg="$surface.inset", radius=999, overflow="hidden"))
    if card:
        return dict(
            kind="column",
            gap="none",
            node_style=ceramic_style(radius=12, height=50, flex_shrink=0,
                                     margin=[6, 0, 4, 0], padding=[9, 11], gap=7),
            children=[
                row([flexible(f"{len(changes)} 个文件", tooltip="相对 HEAD，大文件不计入行数"),
                     *totals(added, deleted)], height=20, gap=7),
                meter,
            ],
        )
    return dict(kind="column", gap="none", node_style=dict(height=48, flex_shrink=0, padding=[8, 2], gap=6),
                children=[
                    row([flexible(f"{len(changes)} 个文件", tooltip="相对 HEAD，大文件不计入行数"),
                         *totals(added, deleted)], height=20, gap=7),
                    meter,
                ])


def path_suffixes(changes):
    suffixes = Counter()
    for item in changes:
        parts = Path(item.path).parts
        suffixes.update(parts[i:] for i in range(len(parts)))
    return suffixes


def status(item):
    return dict(kind="badge", label=item.status, tone=TONES[item.status],
                node_style=dict(radius=5, padding=[1, 4]))


def file_row(repo_id, item, selected, dirty, slot, suffixes=None, *, is_peek=False):
    path = Path(item.path)
    active = item.path == selected
    label = path.name
    if suffixes:
        parts = path.parts
        start = len(parts) - 1
        while start > 0 and suffixes[parts[start:]] > 1:
            start -= 1
        label = "/".join(parts[start:])
    if item.old_path:
        label = f"{Path(item.old_path).name} → {path.name}"
    children = [status(item), flexible(label, "accent" if active else "neutral")]
    if slot == PANEL and path.parent.parts:
        children.append(dict(kind="box", fit_content=True, max_width=110,
                             children=[text(str(path.parent), "muted")]))
    if active and dirty:
        children.append(dict(kind="dot", tone="warning", size=6))
    if item.lines_omitted:
        children.append(dict(kind="badge", label="大文件", tone="muted", tooltip="超过 512 KiB，未统计行数"))
    else:
        children.extend(totals(item.additions, item.deletions))
    style = dict(radius=8, padding=[0, 6], gap=6, hover=dict(bg="$tint.soft"))
    if active:
        style["bg"] = "$tint.selected"
    select_box = dict(kind="box", direction="row", align="center", height=FILE_HEIGHT, border=False,
                      grow=(slot == POPOVER),
                      action_id="overview.select" if slot == POPOVER else "diff.select",
                      payload=dict(repo_id=repo_id, path=item.path),
                      tooltip=f"{item.old_path} → {item.path}" if item.old_path else item.path,
                      node_style=style, children=children)
    if slot != POPOVER:
        return select_box
    trigger = dict(
        kind="box",
        width=20,
        height=FILE_HEIGHT,
        align="center",
        justify="center",
        border=False,
        action_id="overview.peek",
        payload=dict(repo_id=repo_id, path=item.path),
        tooltip="收起预览" if is_peek else "预览 4 行差异",
        node_style=dict(radius=6, flex_shrink=0, hover=dict(bg="$tint.soft")),
        children=[dict(kind="icon", name="chevron-down" if is_peek else "chevron-right",
                       size=12, tone="accent" if is_peek else "muted")],
    )
    return row([trigger, select_box], height=FILE_HEIGHT, gap=1)


def repo_header(group, items, opened, card=False):
    return dict(kind="box", direction="row", height=REPO_HEIGHT, align="center", gap="xs",
                action_id="overview.toggle" if card else "diff.toggle", payload=dict(repo_id=group.repo_id),
                tooltip=f"{group.label} · {group.repo.branch}",
                node_style=dict(radius=8, padding=[0, 3], hover=dict(bg="$surface.soft")), children=[
                    dict(kind="icon", name="chevron-down" if opened else "chevron-right", size=12),
                    flexible(group.label),
                    dict(kind="box", fit_content=True, max_width=92 if card else 64,
                         children=[text(group.repo.branch, "muted")],
                         node_style=dict(bg="$surface.inset", padding=[0, 5], radius=8)),
                    *totals(sum(c.additions for c in items), sum(c.deletions for c in items)),
                ])


def visible_changes(repositories, repo_filter, query, slot, category="all"):
    search = query.strip().casefold()
    result = {}
    for group in repositories.values():
        if repo_filter and group.repo_id != repo_filter:
            continue
        matches = [item for item in filter_by_category(group.changes, category)
                   if search in f"{group.label}/{item.path} {item.old_path}".casefold()]
        if not matches:
            continue
        if slot in (TAB, MODAL):
            matches.sort(key=lambda item: (Path(item.path).parent, item.path))
        result[group.repo_id] = matches
    return result


def _node_vertical_space(node: dict) -> int:
    style = node.get("node_style") or {}
    height = style.get("height", 0)
    margin = style.get("margin", 0)
    if isinstance(margin, list):
        if len(margin) == 2:
            height += margin[0] * 2
        elif len(margin) == 4:
            height += margin[0] + margin[2]
    elif isinstance(margin, (int, float)):
        height += int(margin) * 2
    return int(height)


def overview(name, repositories, changes, repo_id, expanded, selected, dirty, empty, pending,
             *, draft_protected, hint="", category="all", page=0, peek_target=None, peek_diff=None):
    multi = len(repositories) > 1
    title = [icon_well("file-diff", size=15, box_size=30, radius=10),
             dict(kind="text", value="代码变更", style="label")]
    if dirty:
        title.append(dict(kind="dot", size=6, tone="warning"))
    if repositories:
        group = next(iter(repositories.values()))
        ref = f"{repository_ratio(repositories)} 仓" if multi else f"{group.label} · {group.repo.branch}"
        title.append(dict(kind="box", grow=True, tooltip=ref,
                          node_style=dict(bg="$surface.soft", border_width=1, border_color="$border.hairline",
                                          radius=999, padding=[1, 7]),
                          children=[text(ref, "muted")]))
    else:
        title.append(dict(kind="spacer", size="flex"))

    body = [summary(changes, card=True)]
    if hint:
        body.append(row([flexible(hint, "warning")], height=22, padding=[0, 2]))
    if draft_protected:
        label = ("原工作区有未保存草稿" if pending else "有未保存草稿") if dirty else "等待保存确认"
        body.append(row([dict(kind="badge", label=label, tone="warning", tooltip=selected,
                              action_id="overview.panel")], height=24, padding=[0, 2]))
    if any(c.lines_omitted for c in changes):
        body.append(row([text("行数不含超过 512 KiB 的文件", "muted")], height=22, padding=[0, 2]))
    if changes:
        body.append(row([dict(kind="box", grow=True, children=[categories(changes, category, True)])],
                        height=36))
    else:
        body.append(row([flexible(empty, "muted")], height=38, padding=[0, 12],
                        node_style=ceramic_style(radius=12, margin=[4, 0, 0, 0])))

    # 顶栏与单张陶瓷文件列表卡之间所有行均有明确像素高度。跨页重复仓头，展开微 Diff 时预留精确高度。
    header_height = 34
    budget = (CARD_HEIGHT - CARD_CHROME - header_height
              - sum(_node_vertical_space(n) for n in body) - LIST_CHROME)
    pages = [[]]
    remaining = budget
    peek_page = None
    for rid, group in repositories.items():
        items = filter_by_category(group.changes, category)
        if not items:
            continue
        opened = not multi or expanded.get(rid, True)
        header = repo_header(group, items, opened, True) if multi else None
        if multi:
            first_cost = FILE_HEIGHT + (peek_height(peek_diff) if peek_target == (rid, items[0].path) else 0)
            if remaining < REPO_HEIGHT + (first_cost if opened else 0) and pages[-1]:
                pages.append([])
                remaining = budget
            pages[-1].append(header)
            remaining -= REPO_HEIGHT
        if not opened:
            continue
        for item in items:
            is_peek = peek_target == (rid, item.path) and peek_diff is not None
            cost = FILE_HEIGHT + (peek_height(peek_diff) if is_peek else 0)
            if remaining < cost and pages[-1] and (not header or len(pages[-1]) > 1):
                pages.append([])
                remaining = budget
                if header:
                    pages[-1].append(header)
                    remaining -= REPO_HEIGHT
            pages[-1].append((rid, item, is_peek))
            if is_peek:
                peek_page = len(pages) - 1
            remaining -= cost

    if peek_page is not None:
        page = peek_page
    else:
        page = min(max(0, page), len(pages) - 1)
    if len(pages) > 1:
        title.append(row([
            button("overview.page", "chevron-left", "上一页", payload=dict(delta=-1), disabled=page == 0),
            text(f"{page+1}/{len(pages)}", "muted"),
            button("overview.page", "chevron-right", "下一页", payload=dict(delta=1), disabled=page+1 == len(pages)),
        ], key="overview-pagination", gap=0))
    title.extend([button("overview.refresh", "refresh-cw", "刷新变更"),
                  button("overview.close", "close", "关闭代码变更")])
    rows = []
    suffixes = {}
    for entry in pages[page]:
        if isinstance(entry, dict):
            rows.append(entry)
            continue
        rid, item, is_peek = entry
        if rid not in suffixes:
            suffixes[rid] = path_suffixes(repositories[rid].changes)
        rows.append(file_row(rid, item, selected if rid == repo_id else None, dirty, POPOVER,
                             suffixes[rid], is_peek=is_peek))
        if is_peek:
            rows.append(micro_peek_node(rid, item, peek_diff))
    if rows:
        body.append(dict(kind="column", key="overview-files", gap="none",
                         node_style=ceramic_style(radius=14, padding=4, gap=0),
                         children=rows))
    return dict(kind="column", gap="none", children=[row(title, height=header_height, gap=5), *body]), page


def render(slot: str, *, name: str, repositories: dict[str, RepoGroup], repo_id: str, repo_filter: str,
           inspector: bool, changes: list[Change], preview: Preview | None, workspace_id: str | None,
           doc_id: int, sync_mode: str, revision: int, mode: str, soft_wrap: bool, query: str,
           dirty: bool, hint: str, empty: str, expanded: dict[str, bool], picker_open: bool,
           cursor: tuple[int, int], hunks: tuple[int, int | None], category: str,
           collapsed_dirs: set, conflict: bool = False) -> dict:
    wide = slot in (TAB, MODAL)
    multi = len(repositories) > 1
    group = repositories.get(repo_id)
    document = dict(workspace_id=workspace_id, repo_id=repo_id, doc_id=doc_id)
    target = dict(document, path=preview.path, revision=revision) if preview else {}
    current = next((c for c in group.changes if c.path == preview.path), None) if preview else None
    path = preview.path if preview else name
    if current and current.old_path:
        path = f"{current.old_path} → {path}"
    disabled = not preview or bool(current and current.status == "D")
    file_actions = [
        dict(action_id="diff.reveal", icon="folder", label="在 Finder 中定位", payload=target, disabled=disabled),
        dict(action_id="diff.open", icon="external-link", label="用系统编辑器打开", payload=target, disabled=disabled),
    ]
    modes = row([
        button("diff.mode", icon, label, payload=dict(mode=key),
               node_style=dict(radius=6, bg="$surface.elevated", elevation="card") if mode == key else dict(radius=6))
        for key, icon, label in (("unified", "rows-2", "单栏"), ("split", "columns-2", "分栏"))
    ], gap=1, padding=2, node_style=dict(radius=8, bg="$surface.soft", border_width=1,
                                         border_color="$border.hairline", flex_shrink=0))
    ref = f"{group.label} · {group.repo.branch}" if group else ""
    save_buttons = [
        dict(kind="button", label="保存 ⌘S", tone="primary", size="xs",
             diff_action="save", diff_key=EDITOR_KEY, node_style=dict(flex_shrink=0)),
        dict(kind="button", label="放弃", icon="undo-2", tone="ghost", size="xs",
             diff_action="discard", diff_key=EDITOR_KEY, tooltip="恢复到上次保存的内容",
             node_style=dict(flex_shrink=0)),
    ]
    if wide:
        context = [icon_well("file-diff", size=15, box_size=30, radius=10)]
        if current:
            context.append(status(current))
        context.append(dict(kind="box", grow=True, tooltip=f"{path} · {ref}" if ref else path,
                            children=[dict(kind="text", value=path, style="mono", tone="neutral", truncate=True)]))
        if current and not current.lines_omitted:
            context.extend(totals(current.additions, current.deletions))
        if dirty:
            context.append(dict(kind="badge", label="未保存", tone="warning"))
        tools = []
        if dirty and not conflict:
            tools.extend(save_buttons)
        tools.extend([
            modes,
            button("diff.wrap", "wrap-text", "软换行", tone="primary" if soft_wrap else "ghost",
                   tooltip="关闭软换行" if soft_wrap else "开启软换行"),
            button("diff.refresh", "refresh-cw", "刷新变更"),
        ])
        tools.extend(button(item["action_id"], item["icon"], item["label"],
                            disabled=disabled, payload=target) for item in file_actions)
        if slot == MODAL:
            tools.append(button("diff.close_modal", "close", "关闭代码变更"))
        body = [row([*context, *tools], height=42, gap=6, padding=[0, 2])]
    else:
        picker = []
        if current:
            picker.append(status(current))
        picker.append(flexible(Path(preview.path).name if preview else "代码变更"))
        if dirty:
            picker.append(dict(kind="dot", size=6, tone="warning"))
        picker.append(dict(kind="icon", name="chevron-up" if picker_open else "chevron-down", size=11, tone="muted"))
        picker_tip = f"切换文件 · {path} · {ref}" if ref else f"切换文件 · {path}"
        top = [
            icon_well("file-diff", size=13, box_size=26, radius=8),
            dict(kind="box", direction="row", grow=True, height=26, gap="xs", align="center",
                 action_id="diff.picker", tooltip=picker_tip, children=picker,
                 node_style=dict(radius=8, padding=[0, 7], hover=dict(bg="$tint.selected"),
                                 border_width=1, border_color="$border.hairline",
                                 bg="$tint.selected" if picker_open else "$surface.soft")),
            modes,
            dict(kind="button", icon_only=True, icon="ellipsis", label="更多操作",
                 tooltip="更多操作", tone="ghost", size="xs", menu_items=[
                     dict(action_id="diff.wrap", icon="wrap-text",
                          label="关闭软换行" if soft_wrap else "开启软换行"),
                     dict(action_id="diff.refresh", icon="refresh-cw", label="刷新变更"),
                     *file_actions,
                 ]),
            button("diff.close_panel", "close", "关闭代码变更"),
        ]
        body = [row(top, key="panel-header", height=40, gap=4, padding=[0, 8, 0, 10])]
        if dirty and not conflict:
            dirty_lead = [dict(kind="dot", size=6, tone="warning")]
            if current and not current.lines_omitted:
                dirty_lead.extend(totals(current.additions, current.deletions))
            elif current and current.lines_omitted:
                dirty_lead.append(dict(kind="badge", label="大文件", tone="muted"))
            dirty_lead.append(flexible("未保存", "warning",
                                       tooltip=f"{path} · {ref} · 有未保存的本地草稿" if ref else f"{path} · 有未保存的本地草稿"))
            body.append(dict(kind="box", key="panel-dirty-bar", direction="row", align="center",
                             wrap=False, surface="lane", tone="warning", border=False,
                             node_style=dict(radius=10, margin=[0, 10, 4, 10], padding=[0, 8], height=34, gap=6),
                             children=[*dirty_lead, *save_buttons]))

    visible = visible_changes(repositories, repo_filter, query, slot, category)
    if wide or picker_open:
        title = [dict(kind="text", value="代码变更", style="label")]
        if multi:
            title.append(dict(kind="box", grow=True, children=[dict(
                kind="select", key="diff-repository", action_id="diff.filter", selected=repo_filter,
                options=[dict(value="", label=f"全部仓库 ({repository_ratio(repositories)})")] +
                        [dict(value=g.repo_id, label=g.label) for g in repositories.values()],
            )]))
        search_box = row([dict(kind="icon", name="search", size=13, tone="muted"),
                          dict(kind="box", grow=True, children=[dict(
                              kind="textarea", key="diff-search", rows=1, max_rows=1, emit_on_change=True,
                              submit_on_enter=True, value=query, action_id="diff.search", placeholder="筛选文件路径…",
                          )])], gap=6, padding=[3, 8],
                         node_style=dict(bg="$surface.soft", border_width=1,
                                         border_color="$border.hairline", radius=9))
        filters = [row(title, gap=8), search_box]
        if changes:
            filters.append(categories(changes, category))
        rows = []
        searching = bool(query.strip())
        for rid, items in visible.items():
            if multi:
                opened = searching or expanded.get(rid, True)
                rows.append(repo_header(repositories[rid], items, opened))
                if not opened:
                    continue
            directory = None
            for item in items:
                if wide:
                    parent = str(Path(item.path).parent)
                    folded = not searching and (rid, parent) in collapsed_dirs
                    if parent != directory:
                        directory = parent
                        rows.append(dict(
                            kind="box", direction="row", height=26, align="center", gap="xs",
                            action_id="diff.directory", payload=dict(repo_id=rid, directory=parent),
                            node_style=dict(padding=[0, 5], radius=6, hover=dict(bg="$surface.soft")),
                            children=[dict(kind="icon", name="chevron-right" if folded else "chevron-down", size=12),
                                      dict(kind="icon", name="folder", size=13),
                                      flexible("仓库根目录" if parent == "." else parent, "muted")],
                        ))
                    if folded:
                        continue
                rows.append(file_row(rid, item, preview.path if preview and repo_id == rid else None,
                                     dirty, slot))
        files = [
            dict(kind="column", gap="sm", node_style=dict(padding=[12, 10, 9, 10], flex_shrink=0), children=filters),
            dict(kind="divider"),
            dict(kind="scroll", key="diff-files", grow=True,
                 children=rows or [row([flexible("没有匹配的文件" if changes else empty, "muted")],
                                       height=40, padding=[0, 10])]),
        ]
        if wide:
            files.extend([dict(kind="divider"), dict(kind="box", padding_x="md", children=[summary(changes)])])
            sidebar = dict(kind="box", width=256, min_width=256, gap="none",
                           node_style=ceramic_style(radius=14, overflow="hidden", min_height=0), children=files)
        else:
            drawer = dict(kind="box", key="diff-drawer", gap="none", children=files,
                          node_style=dict(position="absolute", left=10, right=10, top=42, bottom=44,
                                          max_height=460, max_width=360, overflow="hidden", radius=12,
                                          bg="$surface.elevated", border_width=1,
                                          border_color="$border.highlight", elevation="floating",
                                          inner_highlight=True))

    if conflict:
        body.append(dict(kind="box", direction="row", align="center", wrap=True, gap="xs",
                         surface="lane", tone="warning", border=False,
                         node_style=dict(radius=10, margin=[0, 0 if wide else 10, 4, 0 if wide else 10],
                                         padding=[7, 10], gap=6), children=[
                             dict(kind="icon", name="triangle-alert", size=15, tone="warning"),
                             flexible("文件已被外部修改，已阻止覆盖", "warning"),
                             dict(kind="button", label="覆盖保存", action_id="diff.overwrite", tone="danger",
                                  size="xs", include_input_keys=[EDITOR_KEY], payload=target),
                             dict(kind="button", label="放弃草稿并重载", action_id="diff.reload",
                                  size="xs", payload=target),
                         ]))
    elif hint:
        body.append(row([flexible(hint, "warning")], padding=[2, 2 if wide else 12]))
    if preview and (repo_filter or query or category != "all") and current not in visible.get(repo_id, []):
        message = "已保留未保存草稿" if dirty else "已保留原文件预览"
        body.append(row([flexible(f"当前文件不在筛选结果中，{message}", "warning")], padding=[2, 2 if wide else 12]))

    frame_children = []
    if not preview or preview.warning:
        guide = [dict(kind="icon", name="file-code", size=36, tone="muted")]
        if not wide and inspector:
            guide.append(dict(kind="badge", label="检视", tone="accent"))
        if not preview:
            guide.append(text(empty, "muted"))
        else:
            if "512 KiB" in preview.warning:
                guide.extend([dict(kind="text", value="大文件已省略行级对比"), text("此文件不计入增删行数", "muted")])
            else:
                guide.append(text(preview.warning, "muted"))
            if not disabled:
                guide.append(button("diff.open", "external-link", "用系统编辑器打开",
                                    icon_only=False, tone="secondary", payload=target))
        frame_children.append(dict(kind="box", grow=True, align="center", justify="center",
                                   gap="sm", children=guide))
    else:
        if mode == "split":
            frame_children.append(row([flexible("HEAD · 只读", "muted"),
                                       dict(kind="divider", orientation="vertical"),
                                       flexible("工作区 · 已删除" if preview.read_only else "工作区 · 可编辑", "muted")],
                                      height=26, padding=[0, 10], gap=10, node_style=dict(bg="$surface.soft")))
        frame_children.append(dict(kind="diff_editor", key=EDITOR_KEY, path=preview.path, sync_mode=sync_mode,
                                   original=preview.original, modified=preview.modified, revision=revision, mode=mode,
                                   read_only=preview.read_only, soft_wrap=soft_wrap, grow=True,
                                   save_action_id="diff.save", change_action_id="diff.change",
                                   payload=dict(slot=slot, **document)))
        extension = Path(preview.path).suffix[1:].lower()
        language = LANGUAGES.get(extension, extension.upper() or "纯文本")
        newline = "CRLF" if "\r\n" in (preview.modified or preview.original) else "LF"
        footer_items = []
        if not wide and inspector:
            footer_items.append(dict(kind="badge", label="检视", tone="accent"))
        footer_items.append(flexible(f"UTF-8 · {newline} · {language}", "muted"))
        if not wide and not dirty and current and not current.lines_omitted:
            footer_items.extend(totals(current.additions, current.deletions))
        footer_items.extend([hunk_button(*hunks), cursor_position(cursor),
                             text("只读" if preview.read_only else "⌘S 保存", "muted")])
        frame_children.extend([
            dict(kind="divider"),
            row(footer_items, height=30, gap=6, padding=[0, 10], node_style=dict(bg="$surface.soft")),
        ])
    body.append(dict(kind="box", key="diff-ceramic-frame", grow=True, gap="none",
                     node_style=ceramic_style(radius=14, overflow="hidden",
                                              margin=0 if wide else [2, 10, 8, 10],
                                              min_height=0),
                     children=frame_children))
    if not wide and picker_open:
        body.append(drawer)
    main = dict(kind="box", grow=True, gap="none",
                node_style=dict(position="relative", min_height=0, gap=6 if wide else 0),
                children=body)
    if wide:
        return dict(kind="box", direction="row", grow=True, align="stretch", gap="none",
                    node_style=dict(padding=10, gap=10),
                    children=[sidebar, main])
    return main
