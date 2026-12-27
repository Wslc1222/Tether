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


def summary(changes):
    added = sum(c.additions for c in changes)
    deleted = sum(c.deletions for c in changes)
    total = added + deleted
    segments = [
        dict(kind="box", children=[], height=3,
             node_style=dict(bg=color, flex_grow=100 * n / total, width=0))
        for n, color in ((added, "$status.ok"), (deleted, "$status.error")) if n
    ]
    return dict(kind="column", gap="none", node_style=dict(height=48, flex_shrink=0, padding=[8, 2], gap=6),
                children=[
                    row([flexible(f"{len(changes)} 个文件", tooltip="相对 HEAD，大文件不计入行数"),
                         *totals(added, deleted)], height=20, gap=7),
                    row(segments, key="wd-meter", height=3, gap=2,
                        node_style=dict(bg="$surface.soft", radius=3, overflow="hidden")),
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


def file_row(repo_id, item, selected, dirty, slot, suffixes=None):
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
    return dict(kind="box", direction="row", align="center", height=FILE_HEIGHT, border=False,
                action_id="overview.select" if slot == POPOVER else "diff.select",
                payload=dict(repo_id=repo_id, path=item.path),
                tooltip=f"{item.old_path} → {item.path}" if item.old_path else item.path,
                node_style=style, children=children)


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


def overview(name, repositories, changes, repo_id, expanded, selected, dirty, empty, pending,
             *, draft_protected, hint="", category="all", page=0):
    multi = len(repositories) > 1
    title = [dict(kind="text", value="代码变更", style="body")]
    if dirty:
        title.append(dict(kind="dot", size=6, tone="warning"))
    if repositories:
        group = next(iter(repositories.values()))
        ref = f"{repository_ratio(repositories)} 仓" if multi else f"{group.label} · {group.repo.branch}"
        title.append(dict(kind="box", grow=True, tooltip=ref,
                          node_style=dict(bg="$surface.soft", radius=9, padding=[1, 5]),
                          children=[text(ref, "muted")]))
    else:
        title.append(dict(kind="spacer", size="flex"))

    body = [summary(changes)]
    if hint:
        body.append(row([flexible(hint, "warning")], height=22))
    if draft_protected:
        label = ("原工作区有未保存草稿" if pending else "有未保存草稿") if dirty else "等待保存确认"
        body.append(row([dict(kind="badge", label=label, tone="warning", tooltip=selected,
                              action_id="overview.panel")], height=24))
    if any(c.lines_omitted for c in changes):
        body.append(row([text("行数不含超过 512 KiB 的文件", "muted")], height=22))
    if changes:
        body.append(row([dict(kind="box", grow=True, children=[categories(changes, category, True)])],
                        height=36))
    else:
        body.append(row([flexible(empty, "muted")], height=36))

    # 顶栏与文件列表之间所有行均有明确的像素高度。跨页重复仓头，不让展开仓头独占页尾。
    header_height = 28
    budget = CARD_HEIGHT - CARD_CHROME - header_height - sum(n["node_style"]["height"] for n in body)
    pages = [[]]
    remaining = budget
    for rid, group in repositories.items():
        items = filter_by_category(group.changes, category)
        if not items:
            continue
        opened = not multi or expanded.get(rid, True)
        header = repo_header(group, items, opened, True) if multi else None
        if multi:
            if remaining < REPO_HEIGHT + (FILE_HEIGHT if opened else 0):
                pages.append([])
                remaining = budget
            pages[-1].append(header)
            remaining -= REPO_HEIGHT
        if not opened:
            continue
        for item in items:
            if remaining < FILE_HEIGHT:
                pages.append([])
                remaining = budget
                if header:
                    pages[-1].append(header)
                    remaining -= REPO_HEIGHT
            pages[-1].append((rid, item))
            remaining -= FILE_HEIGHT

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
        rid, item = entry
        if rid not in suffixes:
            suffixes[rid] = path_suffixes(repositories[rid].changes)
        rows.append(file_row(rid, item, selected if rid == repo_id else None, dirty, POPOVER, suffixes[rid]))
    if rows:
        body.append(dict(kind="column", key="overview-files", gap="none", children=rows))
    return dict(kind="column", gap="none", children=[row(title, height=header_height, gap=3), *body]), page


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
               node_style=dict(radius=6, bg="$surface.island", elevation="card") if mode == key else dict(radius=6))
        for key, icon, label in (("unified", "rows-2", "单栏"), ("split", "columns-2", "分栏"))
    ], gap=1, padding=2, node_style=dict(radius=9, bg="$surface.soft"))
    tools = [modes, button("diff.wrap", "wrap-text", "软换行", tone="primary" if soft_wrap else "ghost",
                           tooltip="关闭软换行" if soft_wrap else "开启软换行"),
             button("diff.refresh", "refresh-cw", "刷新变更")]
    editing_panel = not wide and dirty and not conflict
    ref = f"{group.label} · {group.repo.branch}" if group else ""
    context = [flexible(path, tooltip=f"{path} · {ref} · 未保存" if editing_panel else path)]
    if group and not wide and not editing_panel:
        context.append(dict(kind="box", fit_content=True, max_width=80 if dirty else 120,
                            tooltip=ref, children=[text(ref, "muted")]))
    if current and not current.lines_omitted:
        context.extend(totals(current.additions, current.deletions))
    if dirty:
        if not editing_panel:
            context.append(dict(kind="badge", label="未保存", tone="warning"))
        if not conflict:
            context.extend([
                dict(kind="button", label="保存 ⌘S", tone="primary", size="xs",
                     diff_action="save", diff_key=EDITOR_KEY),
                dict(kind="button", label="放弃", icon="undo-2", tone="ghost", size="xs",
                     diff_action="discard", diff_key=EDITOR_KEY, tooltip="恢复到上次保存的内容"),
            ])
    if wide:
        if current:
            context.insert(0, status(current))
        tools.extend(button(item["action_id"], item["icon"], item["label"],
                            disabled=disabled, payload=target) for item in file_actions)
        tools.append(button("diff.panel", "panel-right", "回到右侧栏", right_panel_trigger=True))
        if slot == MODAL:
            tools.append(button("diff.close_modal", "close", "关闭代码变更"))
        body = [row([*context, *tools], height=46, padding=[0, 10])]
    else:
        index = next((i for i, item in enumerate(changes, 1) if item is current), "–")
        picker = [text(f"{index}/{len(changes)}", "muted")]
        if current:
            picker.append(status(current))
        picker.append(flexible(Path(preview.path).name if preview else "代码变更"))
        if dirty:
            picker.append(dict(kind="dot", size=6, tone="warning"))
        picker.append(dict(kind="icon", name="chevron-up" if picker_open else "chevron-down", size=13))
        top = [dict(kind="box", direction="row", grow=True, height=29, gap="xs", align="center",
                    action_id="diff.picker", tooltip=f"切换文件 · {path}", children=picker,
                    node_style=dict(radius=10, padding=[0, 8], hover=dict(bg="$tint.selected"),
                                    bg="$tint.selected" if picker_open else "$surface.soft"))]
        if inspector:
            top.append(dict(kind="badge", label="检视", tone="accent"))
        top.extend(tools)
        top.append(button("diff.close_panel", "close", "关闭代码变更"))
        context.append(dict(kind="button", icon_only=True, icon="ellipsis", label="更多操作",
                            tooltip="更多操作", tone="ghost", size="xs", menu_items=[
                                *file_actions, dict(action_id="diff.expand", label="放大到全宽工作台", icon="maximize-2"),
                            ]))
        body = [row(top, height=46, padding=[0, 10]), row(context, height=32, padding=[0, 10, 6, 14])]
    body.append(dict(kind="divider"))

    visible = visible_changes(repositories, repo_filter, query, slot, category)
    if wide or picker_open:
        title = [dict(kind="text", value="代码变更", style="body")]
        if multi:
            title.append(dict(kind="box", grow=True, children=[dict(
                kind="select", key="diff-repository", action_id="diff.filter", selected=repo_filter,
                options=[dict(value="", label=f"全部仓库 ({repository_ratio(repositories)})")] +
                        [dict(value=g.repo_id, label=g.label) for g in repositories.values()],
            )]))
        filters = [row(title, gap=8),
                   row([dict(kind="icon", name="search", size=14),
                        dict(kind="box", grow=True, children=[dict(
                            kind="textarea", key="diff-search", rows=1, max_rows=1, emit_on_change=True,
                            submit_on_enter=True, value=query, action_id="diff.search", placeholder="搜索文件或路径",
                        )])], gap=6)]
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
                           node_style=dict(bg="$surface.island", min_height=0), children=files)
        else:
            drawer = dict(kind="box", key="diff-drawer", gap="none", children=files,
                          node_style=dict(position="absolute", left=10, right=10, top=42, bottom=44,
                                          max_height=460, max_width=360, overflow="hidden", radius=12,
                                          bg="$surface.elevated", border_width=1,
                                          border_color="$border.highlight", elevation="floating"))

    if conflict:
        body.append(dict(kind="box", direction="row", align="center", wrap=True, gap="xs",
                         surface="lane", tone="warning", border=False, node_style=dict(padding=[7, 10]), children=[
                             dict(kind="icon", name="triangle-alert", size=15, tone="warning"),
                             flexible("文件已被外部修改，已阻止覆盖", "warning"),
                             dict(kind="button", label="覆盖保存", action_id="diff.overwrite", tone="danger",
                                  size="xs", include_input_keys=[EDITOR_KEY], payload=target),
                             dict(kind="button", label="放弃草稿并重载", action_id="diff.reload",
                                  size="xs", payload=target),
                         ]))
    elif hint:
        body.append(row([flexible(hint, "warning")], padding=[4, 10]))
    if preview and (repo_filter or query or category != "all") and current not in visible.get(repo_id, []):
        message = "已保留未保存草稿" if dirty else "已保留原文件预览"
        body.append(row([flexible(f"当前文件不在筛选结果中，{message}", "warning")], padding=[4, 10]))
    if not preview or preview.warning:
        guide = [dict(kind="icon", name="file-code", size=36, tone="muted")]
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
        body.append(dict(kind="box", grow=True, align="center", justify="center", gap="sm", children=guide))
    else:
        if mode == "split":
            body.append(row([flexible("HEAD · 只读", "muted"), dict(kind="divider", orientation="vertical"),
                             flexible("工作区 · 已删除" if preview.read_only else "工作区 · 可编辑", "muted")],
                            height=26, padding=[0, 10], gap=10, node_style=dict(bg="$surface.soft")))
        body.append(dict(kind="diff_editor", key=EDITOR_KEY, path=preview.path, sync_mode=sync_mode,
                         original=preview.original, modified=preview.modified, revision=revision, mode=mode,
                         read_only=preview.read_only, soft_wrap=soft_wrap, grow=True, save_action_id="diff.save",
                         change_action_id="diff.change", payload=dict(slot=slot, **document)))
        extension = Path(preview.path).suffix[1:].lower()
        language = LANGUAGES.get(extension, extension.upper() or "纯文本")
        newline = "CRLF" if "\r\n" in (preview.modified or preview.original) else "LF"
        body.extend([dict(kind="divider"), row([
            flexible(f"UTF-8 · {newline} · {language}", "muted"), hunk_button(*hunks), cursor_position(cursor),
            text("只读" if preview.read_only else "⌘S 保存", "muted"),
        ], height=30, gap=7, padding=[0, 10], node_style=dict(bg="$surface.inset"))])
    if not wide and picker_open:
        body.append(drawer)
    main = dict(kind="box", grow=True, gap="none", node_style=dict(position="relative", min_height=0),
                children=body)
    if wide:
        return dict(kind="box", direction="row", grow=True, align="stretch", gap="none",
                    children=[sidebar, dict(kind="divider", orientation="vertical"), main])
    return main
