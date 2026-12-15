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


def file_rows(repo_id: str, visible: list[Change], selected: str | None, dirty: bool, slot: str) -> list[dict]:
    rows = []
    wide = slot in (TAB, MODAL)
    if slot == POPOVER:
        # 按路径分量统计后缀，同名时向上取到能区分文件的最短父路径。
        suffixes = Counter()
        for item in visible:
            parts = Path(item.path).parts
            suffixes.update(parts[i:] for i in range(len(parts)))
    group = None
    for item in visible:
        path = Path(item.path)
        if wide and group != path.parent:
            group = path.parent
            rows.append({"kind": "box", "padding": "xs", "tooltip": str(group),
                         "children": [text(str(group) if group.parts else "根目录", "muted")]})
        active = item.path == selected
        label = item.path if slot == PANEL else path.name
        if slot == POPOVER:
            parts = path.parts
            start = len(parts) - 1
            while start > 0 and suffixes[parts[start:]] > 1:
                start -= 1
            label = "/".join(parts[start:])
        children = [{"kind": "badge", "label": item.status, "tone": TONES[item.status]},
                    {"kind": "box", "grow": True,
                     "children": [text(label, "accent" if active else "neutral")]}]
        if active and dirty:
            children.append({"kind": "dot", "tone": "warning", "size": 6})
        if item.lines_omitted:
            children.append({"kind": "badge", "label": "大文件", "tone": "muted",
                             "tooltip": "超过 512 KiB，未统计行数"})
        else:
            children.extend(totals(item.additions, item.deletions))
        rows.append({
            "kind": "box", "direction": "row", "align": "center", "gap": "xs",
            "height": 28, "padding_x": "xs", "radius": "sm",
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


def file_list(repositories: dict[str, RepoGroup], visible: dict[str, list[Change]], repo_id: str,
              repo_filter: str, query: str, selected: str, dirty: bool, slot: str) -> dict:
    multi = len(repositories) > 1
    rows = []
    controls = []
    if multi:
        controls.append({
            "kind": "select", "key": "diff-repository", "action_id": "diff.filter",
            "selected": repo_filter, "options": [{"value": "", "label": "全部"}] + [
                {"value": group.repo_id, "label": group.label} for group in repositories.values()
            ],
        })
    for group_id, items in visible.items():
        group = repositories[group_id]
        if multi:
            rows.append({"kind": "box", "padding": "xs", "tooltip": group.label,
                         "children": [text(group.label, "accent")]})
        rows.extend(file_rows(group.repo_id, items, selected if group.repo_id == repo_id else None,
                              dirty, slot))
    wide = slot in (TAB, MODAL)
    fallback = "没有匹配的文件" if query else "当前仓库无改动" if repo_filter else "工作区暂无变更"
    return {
        "kind": "box", "gap": "xs", **({"width": 240, "min_width": 240} if wide else {}),
        "children": [
            *controls,
            {"kind": "textarea", "key": "diff-search", "rows": 1, "max_rows": 1,
             "submit_on_enter": True, "value": query, "placeholder": "搜索仓库或文件" if multi else "搜索文件",
             "action_id": "diff.search"},
            {"kind": "scroll", "key": "diff-files", **({"grow": True} if wide else {"max_height": 168}),
             "children": rows or [text(fallback, "muted")]},
        ],
    }


def overview(name: str, repositories: dict[str, RepoGroup], changes: list[Change],
             repo_id: str, expanded: dict[str, bool], selected: str | None,
             dirty: bool, empty: str, pending: bool, *, draft_protected: bool,
             hint: str = "", inspector: bool = False) -> dict:
    count = len(repositories)
    title = [{"kind": "box", "grow": True, "tooltip": name, "children": [
        {"kind": "text", "value": name, "style": "body", "truncate": True},
    ]}]
    if count:
        extra = f"{count} 个仓库" if count > 1 else next(iter(repositories.values())).repo.branch
        title.append({"kind": "box", "max_width": 80, "tooltip": extra,
                      "children": [text(extra, "muted")]})
    title.append(button("overview.refresh", "refresh-cw", "刷新变更"))
    if changes or draft_protected:
        title.extend([
            button("overview.panel", "panel-right", "侧边展开", right_panel_trigger=True),
            button("overview.tab", "maximize-2", "全宽查看" if inspector else "在新标签页打开"),
        ])
    title.append(button("overview.close", "close", "关闭浮卡"))
    summary = [
        {"kind": "badge", "label": f"{len(changes)} 个文件", "tone": "accent"},
        *totals(sum(c.additions for c in changes), sum(c.deletions for c in changes)),
    ]
    if count > 1 and changes:
        changed = sum(bool(group.changes) for group in repositories.values())
        summary.append(text(f"{changed}/{count} 个仓库有改动", "muted"))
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
    if changes:
        rows = []
        for group in repositories.values():
            items = group.changes
            if count > 1:
                opened = expanded.get(group.repo_id, bool(items))
                caption = f"{group.label} · {group.repo.branch}"
                stats = ([{"kind": "badge", "label": str(len(items)), "tone": "accent"},
                          *totals(sum(c.additions for c in items), sum(c.deletions for c in items))]
                         if items else [text("无改动", "muted")])
                rows.append({
                    "kind": "box", "direction": "row", "align": "center", "gap": "xs",
                    "height": 30, "padding_x": "xs", "radius": "sm", "surface": "lane",
                    "action_id": "overview.toggle", "payload": {"repo_id": group.repo_id},
                    "tooltip": caption, "children": [
                        {"kind": "icon", "name": "chevron-down" if opened else "chevron-right", "size": 12},
                        {"kind": "box", "grow": True, "children": [text(caption)]}, *stats,
                    ],
                })
                if not opened:
                    continue
                if not items:
                    rows.append(text("当前仓库无改动", "muted"))
            rows.extend(file_rows(group.repo_id, items, selected if group.repo_id == repo_id else None,
                                  dirty, POPOVER))
        children.append({"kind": "scroll", "key": "overview-files", "max_height": 340, "children": rows})
    else:
        children.append(text(empty, "muted"))
    return {"kind": "column", "gap": "sm", "children": children}


def render(slot: str, *, name: str, repositories: dict[str, RepoGroup],
           repo_id: str, repo_filter: str, inspector: bool, changes: list[Change], preview: Preview | None,
           workspace_id: str | None, doc_id: int, sync_mode: str,
           revision: int, mode: str, soft_wrap: bool, query: str, dirty: bool, hint: str,
           empty: str, conflict: bool = False) -> dict:
    wide = slot in (TAB, MODAL)
    group = repositories.get(repo_id)
    document = {"workspace_id": workspace_id, "repo_id": repo_id, "doc_id": doc_id}
    target = {**document, "path": preview.path} if preview else {}
    title = name
    if group:
        if len(repositories) > 1:
            title += f" / {group.label}"
        title += f" · {group.repo.branch}"
    tools = [{"kind": "box", "grow": True, "tooltip": title, "children": [
        {"kind": "text", "value": title, "style": "body", "truncate": True},
    ]}, {"kind": "badge", "label": str(len(changes)), "tone": "accent"}]
    if wide:
        tools.extend(totals(sum(c.additions for c in changes), sum(c.deletions for c in changes)))
        if any(c.lines_omitted for c in changes):
            tools.append({"kind": "badge", "label": "含未统计大文件", "tone": "muted"})
    tools.append(button("diff.mode", "columns-2", "切换到分栏") if mode == "unified"
                 else button("diff.mode", "rows-2", "切换到单栏"))
    if wide:
        tools.append({"kind": "button", "label": "软换行", "size": "xs",
                      "tone": "primary" if soft_wrap else "ghost", "action_id": "diff.wrap"})
    tools.append(button("diff.refresh", "refresh-cw", "刷新"))
    if wide:
        disabled = not preview or any(c.path == preview.path and c.status == "D" for c in group.changes)
        tools.extend([
            button("diff.reveal", "folder-open", "在 Finder 中定位", disabled=disabled, payload=target),
            button("diff.open", "external-link", "用系统编辑器打开", disabled=disabled, payload=target),
            button("diff.panel", "panel-right", "回到右侧栏", right_panel_trigger=True),
        ])
    else:
        tools.append(button("diff.expand", "maximize-2", "全宽查看" if inspector else "在新标签页打开"))
    children = [{"kind": "row", "gap": "xs", "align": "center", "wrap": False, "children": tools}]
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
        visible = visible_changes(repositories, repo_filter, query, slot)
        if (repo_filter or query) and not any(c.path == preview.path for c in visible.get(repo_id, ())):
            message = "已保留未保存草稿" if dirty else "已保留原文件预览"
            children.append(text(f"当前文件不在筛选结果中，{message}", "warning"))
        files = file_list(repositories, visible, repo_id, repo_filter, query, preview.path, dirty, slot)
        if preview.warning:
            editor = {"kind": "box", "grow": True, "padding": "sm",
                      "children": [text(preview.warning, "muted")]}
        else:
            editor = {
                "kind": "diff_editor", "key": EDITOR_KEY, "path": preview.path,
                "sync_mode": sync_mode,
                "original": preview.original, "modified": preview.modified, "revision": revision,
                "mode": mode, "read_only": preview.read_only, "soft_wrap": wide and soft_wrap,
                "grow": True, "save_action_id": "diff.save", "change_action_id": "diff.change",
                "payload": {"slot": slot, **document},
            }
        if wide:
            children.append({"kind": "row", "grow": True, "wrap": False, "align": "stretch",
                             "gap": "sm", "children": [
                                 files, {"kind": "divider", "orientation": "vertical"}, editor,
                             ]})
        else:
            children.extend([files, {"kind": "divider"}, editor])
    else:
        children.append(text(empty, "muted"))
    return {"kind": "box" if wide else "column", "grow": True, "gap": "sm",
            **({"padding": "sm"} if wide else {}), "children": children}
