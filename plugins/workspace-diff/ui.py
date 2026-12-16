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


def text(value: str, tone: str = "neutral") -> dict:
    return {"kind": "text", "value": value, "style": "caption", "tone": tone, "truncate": True}


def button(action: str, icon: str, label: str, **options) -> dict:
    return {"kind": "button", "icon_only": True, "icon": icon, "label": label,
            "action_id": action, "tooltip": label, "tone": "ghost", "size": "xs", **options}


def totals(added: int, deleted: int) -> list[dict]:
    return [{"kind": "text", "value": f"+{added}", "style": "caption", "tone": "success"},
            {"kind": "text", "value": f"−{deleted}", "style": "caption", "tone": "danger"}]


def cursor_position(cursor: tuple[int, int]) -> dict:
    return {**text(f"行 {cursor[0]}，列 {cursor[1]}", "muted"), "key": "diff-cursor"}


def repository_ratio(repositories: dict[str, RepoGroup]) -> str:
    changed = sum(bool(group.changes) for group in repositories.values())
    return f"{changed}/{len(repositories)}"


def repository_select(repositories: dict[str, RepoGroup], repo_filter: str) -> dict:
    return {
        "kind": "select", "key": "diff-repository", "action_id": "diff.filter",
        "selected": repo_filter,
        "options": [{"value": "", "label": f"全部仓库 ({repository_ratio(repositories)})"}] + [
            {"value": group.repo_id, "label": group.label} for group in repositories.values()
        ],
    }


def repository_rows(group: RepoGroup, visible: list[Change], selected: str | None,
                    dirty: bool, slot: str, expanded: dict[str, bool]) -> list[dict]:
    repo_id = group.repo_id
    opened = expanded.get(repo_id, bool(visible))
    stats = (totals(sum(c.additions for c in visible), sum(c.deletions for c in visible))
             if visible else [text("无改动", "muted")])
    rows = [{
        "kind": "box", "direction": "row", "align": "center", "gap": "xs",
        "height": 30, "padding_x": "xs", "radius": "sm", "surface": "lane", "border": False,
        "action_id": "overview.toggle" if slot == POPOVER else "diff.toggle",
        "payload": {"repo_id": repo_id}, "tooltip": f"{group.label} · {group.repo.branch}",
        "children": [
            {"kind": "icon", "name": "chevron-down" if opened else "chevron-right", "size": 12},
            {"kind": "box", "grow": True,
             "children": [text(group.label, "neutral" if visible else "muted")]},
            {"kind": "box", "fit_content": True, "max_width": 72 if slot in (TAB, MODAL) else 104,
             "children": [{"kind": "badge", "label": group.repo.branch, "tone": "muted",
                           "tooltip": group.repo.branch}]},
            *stats,
        ],
    }]
    if not opened:
        return rows
    if not visible:
        rows.append(text("当前仓库无改动", "muted"))
        return rows
    wide = slot in (TAB, MODAL)
    if slot == POPOVER:
        # 按路径分量统计后缀，同名时向上取到能区分文件的最短父路径。
        suffixes = Counter()
        for item in visible:
            parts = Path(item.path).parts
            suffixes.update(parts[i:] for i in range(len(parts)))
    directory = None
    for item in visible:
        path = Path(item.path)
        if wide and directory != path.parent:
            directory = path.parent
            rows.append({"kind": "box", "direction": "row", "gap": "xs", "align": "center",
                         "padding": "xs", "tooltip": str(directory), "children": [
                             {"kind": "icon", "name": "folder-open", "size": 13},
                             text(str(directory) if directory.parts else "仓库根目录", "muted"),
                         ]})
        active = item.path == selected
        label = path.name
        if slot == POPOVER:
            parts = path.parts
            start = len(parts) - 1
            while start > 0 and suffixes[parts[start:]] > 1:
                start -= 1
            label = "/".join(parts[start:])
        children = [{"kind": "badge", "label": item.status, "tone": TONES[item.status]},
                    {"kind": "box", "grow": True,
                     "children": [text(label, "accent" if active else "neutral")]}]
        if slot == PANEL and path.parent.parts:
            children.append({"kind": "box", "fit_content": True, "max_width": 144,
                             "children": [text(str(path.parent), "muted")]})
        if active and dirty:
            children.append({"kind": "dot", "tone": "warning", "size": 6})
        if item.lines_omitted:
            children.append({"kind": "badge", "label": "大文件", "tone": "muted",
                             "tooltip": "超过 512 KiB，未统计行数"})
        else:
            children.extend(totals(item.additions, item.deletions))
        rows.append({
            "kind": "box", "direction": "row", "align": "center", "gap": "xs",
            "height": 30, "padding_x": "sm", "radius": "sm",
            "action_id": "overview.select" if slot == POPOVER else "diff.select",
            "payload": {"repo_id": repo_id, "path": item.path},
            "tooltip": f"{item.old_path} → {item.path}" if item.old_path else item.path,
            **({"surface": "lane", "tone": "accent", "border": False} if active else {}),
            "children": children,
        })
    return rows


def visible_changes(repositories: dict[str, RepoGroup], repo_filter: str,
                    query: str, slot: str) -> dict[str, list[Change]]:
    search = query.casefold()
    result = {}
    for group in repositories.values():
        if repo_filter and group.repo_id != repo_filter:
            continue
        matches = [item for item in group.changes if search in f"{group.label}/{item.path}".casefold()]
        if not matches:
            continue
        if slot in (TAB, MODAL):
            matches.sort(key=lambda item: (Path(item.path).parent, item.path))
        result[group.repo_id] = matches
    return result


def overview(name: str, repositories: dict[str, RepoGroup], changes: list[Change],
             repo_id: str, expanded: dict[str, bool], selected: str | None,
             dirty: bool, empty: str, pending: bool, *, draft_protected: bool,
             hint: str = "", inspector: bool = False) -> dict:
    count = len(repositories)
    title = [{"kind": "text", "value": "代码变更", "style": "body"}]
    if count > 1:
        title.append({"kind": "badge", "label": f"{repository_ratio(repositories)} 仓库有改动",
                      "tone": "accent"})
    title.append({"kind": "spacer", "size": "flex"})
    title.append(button("overview.refresh", "refresh-cw", "刷新变更"))
    if changes or draft_protected:
        title.extend([
            button("overview.panel", "panel-right", "侧边展开", right_panel_trigger=True),
            button("overview.tab", "maximize-2", "全宽查看" if inspector else "在新标签页打开"),
        ])
    title.append(button("overview.close", "close", "关闭浮卡"))
    summary = [
        {"kind": "box", "grow": True, "tooltip": name, "children": [text(name, "muted")]},
        {"kind": "badge", "label": f"{len(changes)} 个文件", "tone": "accent"},
        *totals(sum(c.additions for c in changes), sum(c.deletions for c in changes)),
    ]
    children = [
        {"kind": "row", "gap": "xs", "align": "center", "wrap": False, "children": title},
        {"kind": "row", "gap": "sm", "align": "center", "wrap": True, "children": summary},
    ]
    if any(c.lines_omitted for c in changes):
        children.append(text("行数不含超过 512 KiB 的新文件", "muted"))
    if hint:
        children.append(text(hint, "warning"))
    if dirty:
        children.append({"kind": "badge", "tone": "warning", "dot": True,
                         "label": "原工作区有未保存草稿" if pending else "有未保存草稿",
                         "tooltip": selected})
    if changes or count > 1:
        rows = []
        for group in repositories.values():
            rows.extend(repository_rows(group, group.changes, selected if group.repo_id == repo_id else None,
                                        dirty, POPOVER, expanded))
        children.append({"kind": "scroll", "key": "overview-files", "max_height": 340, "children": rows})
    if not changes:
        children.append(text(empty, "muted"))
    return {"kind": "column", "gap": "sm", "children": children}


def render(slot: str, *, name: str, repositories: dict[str, RepoGroup],
           repo_id: str, repo_filter: str, inspector: bool, changes: list[Change], preview: Preview | None,
           workspace_id: str | None, doc_id: int, sync_mode: str,
           revision: int, mode: str, soft_wrap: bool, query: str, dirty: bool, hint: str,
           empty: str, expanded: dict[str, bool], picker_open: bool,
           cursor: tuple[int, int], conflict: bool = False) -> dict:
    wide = slot in (TAB, MODAL)
    multi = len(repositories) > 1
    group = repositories.get(repo_id)
    document = {"workspace_id": workspace_id, "repo_id": repo_id, "doc_id": doc_id}
    target = {**document, "path": preview.path} if preview else {}
    current = next((c for c in group.changes if c.path == preview.path), None) if preview else None
    disabled = not preview or bool(current and current.status == "D")
    file_actions = [
        {"action_id": "diff.reveal", "icon": "folder-open", "label": "在 Finder 中定位", "payload": target},
        {"action_id": "diff.open", "icon": "external-link", "label": "用系统编辑器打开", "payload": target},
    ]
    added = sum(c.additions for c in changes)
    deleted = sum(c.deletions for c in changes)
    tools = []
    if multi and not wide:
        tools.append({"kind": "box", "width": 166, "children": [repository_select(repositories, repo_filter)]})
    else:
        tools.append({"kind": "box", "grow": True, "tooltip": name, "children": [
            {"kind": "text", "value": name, "style": "body", "truncate": True},
        ]})
        if group:
            tools.append({"kind": "box", "fit_content": True, "max_width": 160 if wide else 90,
                          "children": [{"kind": "badge", "tone": "accent", "label": group.repo.branch}]})
    if wide:
        tools.extend(totals(added, deleted))
        if any(c.lines_omitted for c in changes):
            tools.append({"kind": "badge", "label": "含未统计大文件", "tone": "muted"})
    else:
        tools.append(text(f"{len(changes)} 个文件", "muted"))
        if multi:
            tools.append({"kind": "spacer", "size": "flex"})
    tools.append(button("diff.mode", "columns-2", "切换到分栏") if mode == "unified"
                 else button("diff.mode", "rows-2", "切换到单栏"))
    tools.append(button("diff.wrap", "wrap-text", "软换行", icon_only=not wide,
                        tooltip="关闭软换行" if soft_wrap else "开启软换行",
                        tone="primary" if soft_wrap else "ghost"))
    tools.append(button("diff.refresh", "refresh-cw", "刷新"))
    if wide:
        tools.extend({"kind": "button", "icon_only": True, "tone": "ghost", "size": "xs",
                      "disabled": disabled, **item} for item in file_actions)
        tools.append(button("diff.panel", "panel-right", "回到右侧栏", right_panel_trigger=True))
    else:
        tools.append(button("diff.expand", "maximize-2", "全宽查看" if inspector else "在新标签页打开"))
    children = [{"kind": "row", "gap": "xs", "align": "center", "wrap": False, "children": tools}]
    visible = visible_changes(repositories, repo_filter, query, slot)
    files = []
    if wide and multi:
        files.append(repository_select(repositories, repo_filter))
    if preview and not wide:
        paths = [(rid, c.path) for rid, items in visible.items() for c in items]
        active = (repo_id, preview.path)
        index = paths.index(active) + 1 if active in paths else "–"
        picker = [{"kind": "icon", "name": "chevron-down" if picker_open else "chevron-right", "size": 13},
                  text(f"{index}/{len(paths)}", "muted")]
        if multi:
            picker.append({"kind": "box", "fit_content": True, "max_width": 105,
                           "children": [{"kind": "badge", "label": group.label, "tone": "accent"}]})
        picker.append({"kind": "box", "grow": True, "children": [text(Path(preview.path).name)]})
        if dirty:
            picker.append({"kind": "dot", "tone": "warning", "size": 6})
        if current and not current.lines_omitted:
            picker.extend(totals(current.additions, current.deletions))
        children.append({"kind": "box", "direction": "row", "align": "center", "height": 30,
                         "padding_x": "sm", "gap": "sm", "surface": "lane", "border": False,
                         "tooltip": f"{group.label} / {preview.path}", "action_id": "diff.picker",
                         "children": picker})
    if wide or (preview and picker_open):
        if wide or query or sum(len(g.changes) for g in repositories.values()
                                if not repo_filter or g.repo_id == repo_filter) > 4:
            files.append({"kind": "textarea", "key": "diff-search", "rows": 1, "max_rows": 1,
                          "submit_on_enter": True, "value": query, "action_id": "diff.search",
                          "placeholder": "搜索仓库或文件" if multi else "搜索文件"})
        rows = []
        for rid, repo in repositories.items():
            if (repo_filter and rid != repo_filter) or (query and rid not in visible):
                continue
            selected = preview.path if preview and rid == repo_id else None
            rows.extend(repository_rows(repo, visible.get(rid, []), selected, dirty, slot, expanded))
        files.append({"kind": "scroll", "key": "diff-files", **({"grow": True} if wide else {"max_height": 216}),
                      "children": rows or [text("没有匹配的文件" if query else empty, "muted")]})
        if wide:
            files.append({"kind": "row", "align": "center", "gap": "sm", "children": [
                text(f"{len(changes)} 个文件", "muted"), {"kind": "spacer", "size": "flex"},
                *totals(added, deleted),
            ]})
        else:
            children.extend(files)
    if conflict:
        children.append({
            "kind": "box", "surface": "lane", "tone": "warning", "padding": "sm",
            "radius": "sm", "gap": "xs", "children": [
                {"kind": "text", "tone": "warning", "value": "文件已被外部修改，已阻止覆盖"},
                {"kind": "row", "wrap": True, "gap": "sm", "children": [
                    {"kind": "button", "tone": "danger", "size": "sm",
                     "include_input_keys": [EDITOR_KEY], "payload": target,
                     "label": "覆盖保存", "action_id": "diff.overwrite"},
                    {"kind": "button", "size": "sm",
                     "payload": target, "label": "放弃草稿并重载", "action_id": "diff.reload"},
                ]},
            ],
        })
    elif hint:
        children.append(text(hint, "warning"))
    children.append({"kind": "divider"})
    if preview:
        if (repo_filter or query) and not any(c.path == preview.path for c in visible.get(repo_id, ())):
            message = "已保留未保存草稿" if dirty else "已保留原文件预览"
            children.append(text(f"当前文件不在筛选结果中，{message}", "warning"))
        context = []
        if multi:
            context.append({"kind": "box", "fit_content": True, "max_width": 140 if wide else 82,
                            "children": [{"kind": "badge", "label": group.label, "tone": "accent",
                                          "tooltip": group.label}]})
        if current:
            context.append({"kind": "badge", "label": current.status, "tone": TONES[current.status]})
        context.append({"kind": "box", "grow": True, "tooltip": str(group.repo.workspace / preview.path),
                        "children": [text(Path(preview.path).name)]})
        if dirty:
            context.append({"kind": "badge", "dot": True, "label": "未保存", "tone": "warning"})
            if not conflict:
                context.extend([
                    {"kind": "button", "label": "保存 ⌘S", "tone": "primary", "size": "xs",
                     "diff_action": "save", "diff_key": EDITOR_KEY},
                    {"kind": "button", "label": "放弃改动", "tone": "secondary", "size": "xs",
                     "diff_action": "discard", "diff_key": EDITOR_KEY, "tooltip": "恢复到上次保存的内容"},
                ])
        if not wide:
            context.append({"kind": "button", "label": "文件操作", "icon": "ellipsis", "icon_only": True,
                            "size": "xs", "tone": "ghost", "disabled": disabled,
                            "menu_items": file_actions})
        elif current and not current.lines_omitted:
            context.extend(totals(current.additions, current.deletions))
        children.append({"kind": "row", "gap": "xs", "align": "center", "wrap": False, "children": context})
        if preview.warning:
            editor = {"kind": "box", "grow": True, "padding": "sm",
                      "children": [text(preview.warning, "muted")]}
        else:
            editor = {
                "kind": "diff_editor", "key": EDITOR_KEY, "path": preview.path,
                "sync_mode": sync_mode,
                "original": preview.original, "modified": preview.modified, "revision": revision,
                "mode": mode, "read_only": preview.read_only, "soft_wrap": soft_wrap,
                "grow": True, "save_action_id": "diff.save", "change_action_id": "diff.change",
                "payload": {"slot": slot, **document},
            }
        children.append(editor)
        if not preview.warning:
            children.extend([{"kind": "divider"},
                             {"kind": "row", "align": "center", "gap": "sm", "wrap": False, "children": [
                                 text("UTF-8", "muted"),
                                 text("CRLF" if "\r\n" in preview.modified else "LF", "muted"),
                                 {"kind": "spacer", "size": "flex"}, cursor_position(cursor),
                                 text("只读" if preview.read_only else "⌘S 保存", "muted"),
                             ]}])
    else:
        children.append(text(empty, "muted"))
    if wide:
        return {"kind": "box", "direction": "row", "grow": True, "align": "stretch",
                "gap": "sm", "padding": "sm", "children": [
                    {"kind": "box", "width": 240, "min_width": 240, "gap": "sm", "children": files},
                    {"kind": "divider", "orientation": "vertical"},
                    {"kind": "box", "grow": True, "gap": "sm", "children": children},
                ]}
    return {"kind": "column", "grow": True, "gap": "xs", "children": children}
