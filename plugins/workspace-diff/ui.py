from __future__ import annotations

from collections import Counter
from pathlib import Path

from git_backend import Change, Preview

PANEL = "right_panel"
TAB = "command_tab"
POPOVER = "popover"
EDITOR_KEY = "workspace-diff-editor"
TONES = {"M": "warning", "A": "success", "D": "danger", "R": "info", "?": "muted"}


def text(value: str, tone: str = "neutral") -> dict:
    return {"kind": "text", "value": value, "style": "caption", "tone": tone, "truncate": True}


def button(action: str, icon: str, label: str, **options) -> dict:
    return {"kind": "button", "icon_only": True, "icon": icon, "label": label,
            "action_id": action, "tone": "ghost", "size": "xs", **options}


def totals(added: int, deleted: int) -> list[dict]:
    return [{"kind": "text", "value": f"+{added}", "style": "caption", "tone": "success"},
            {"kind": "text", "value": f"−{deleted}", "style": "caption", "tone": "danger"}]


def file_rows(visible: list[Change], selected: str | None, dirty: bool, slot: str) -> list[dict]:
    rows = []
    tab = slot == TAB
    if slot == POPOVER:
        # 按路径分量统计后缀，同名时向上取到能区分文件的最短父路径。
        suffixes = Counter()
        for item in visible:
            parts = Path(item.path).parts
            suffixes.update(parts[i:] for i in range(len(parts)))
    if tab:
        visible = sorted(visible, key=lambda item: (Path(item.path).parent, item.path))
    group = None
    for item in visible:
        path = Path(item.path)
        if tab and group != path.parent:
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
            "payload": {"path": item.path},
            "tooltip": f"{item.old_path} → {item.path}" if item.old_path else item.path,
            **({"surface": "lane", "tone": "accent", "border": False} if active else {}),
            "children": children,
        })
    return rows


def file_list(changes: list[Change], query: str, selected: str, dirty: bool, slot: str) -> dict:
    search = query.casefold()
    visible = [item for item in changes if search in item.path.casefold()]
    rows = file_rows(visible, selected, dirty, slot)
    tab = slot == TAB
    fallback = "没有匹配的文件" if changes else "工作区暂无变更"
    return {
        "kind": "box", "gap": "xs", **({"width": 240, "min_width": 240} if tab else {}),
        "children": [
            {"kind": "textarea", "key": "diff-search", "rows": 1, "max_rows": 1,
             "submit_on_enter": True, "value": query, "placeholder": "搜索文件",
             "action_id": "diff.search"},
            {"kind": "scroll", "key": "diff-files", **({"grow": True} if tab else {"max_height": 168}),
             "children": rows or [text(fallback, "muted")]},
        ],
    }


def overview(name: str, branch: str, changes: list[Change], selected: str | None,
             dirty: bool, empty: str, pending: bool, hint: str = "", inspector: bool = False) -> dict:
    title = [{"kind": "box", "grow": True, "tooltip": name, "children": [
        {"kind": "text", "value": name, "style": "body", "truncate": True},
    ]}]
    if branch:
        title.append({"kind": "box", "max_width": 92, "tooltip": branch,
                      "children": [text(branch, "muted")]})
    title.append(button("overview.refresh", "refresh-cw", "刷新改动"))
    children = [
        {"kind": "row", "gap": "xs", "align": "center", "wrap": False, "children": title},
        {"kind": "row", "gap": "sm", "align": "center", "wrap": True, "children": [
            {"kind": "badge", "label": f"{len(changes)} 个文件", "tone": "accent"},
            *totals(sum(c.additions for c in changes), sum(c.deletions for c in changes)),
        ]},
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
        children.append({"kind": "scroll", "key": "overview-files", "max_height": 168,
                         "children": file_rows(changes, selected, dirty, POPOVER)})
    else:
        children.append(text(empty, "muted"))
    children.extend([
        {"kind": "divider"},
        {"kind": "row", "gap": "sm", "justify": "between", "children": [
            {"kind": "button", "icon": "panel-right", "label": "临时检视" if inspector else "右侧面板", "size": "xs",
             "action_id": "overview.panel", "right_panel_trigger": True},
            {"kind": "button", "icon": "maximize-2", "label": "放大标签", "size": "xs",
             "action_id": "overview.tab"},
        ]},
    ])
    return {"kind": "column", "gap": "sm", "children": children}


def render(slot: str, *, name: str, branch: str, changes: list[Change], preview: Preview | None,
           workspace_id: str | None, doc_id: int, sync_mode: str,
           revision: int, mode: str, soft_wrap: bool, query: str, dirty: bool, hint: str,
           empty: str, conflict: bool = False) -> dict:
    tab = slot == TAB
    tools = [{"kind": "box", "grow": True, "tooltip": name, "children": [
        {"kind": "text", "value": name, "style": "body", "truncate": True},
    ]}, {"kind": "badge", "label": str(len(changes)), "tone": "accent"}]
    if tab:
        if branch:
            tools.append({"kind": "box", "max_width": 140, "tooltip": branch,
                          "children": [text(branch, "muted")]})
        tools.extend(totals(sum(c.additions for c in changes), sum(c.deletions for c in changes)))
        if any(c.lines_omitted for c in changes):
            tools.append({"kind": "badge", "label": "含未统计大文件", "tone": "muted"})
    tools.append(button("diff.mode", "columns-2", "切换到分栏") if mode == "unified"
                 else button("diff.mode", "rows-2", "切换到单栏"))
    if tab:
        tools.append({"kind": "button", "label": "软换行", "size": "xs",
                      "tone": "primary" if soft_wrap else "ghost", "action_id": "diff.wrap"})
    tools.append(button("diff.refresh", "refresh-cw", "刷新"))
    if tab:
        disabled = not preview or any(c.path == preview.path and c.status == "D" for c in changes)
        tools.extend([
            button("diff.reveal", "folder-open", "在 Finder 中定位", disabled=disabled),
            button("diff.open", "external-link", "用系统编辑器打开", disabled=disabled),
            button("diff.panel", "panel-right", "回到右侧栏", right_panel_trigger=True),
        ])
    else:
        tools.append(button("diff.expand", "maximize-2", "放大到标签页"))
    children = [{"kind": "row", "gap": "xs", "align": "center", "wrap": False, "children": tools}]
    if conflict:
        children.append({
            "kind": "box", "surface": "lane", "tone": "warning", "padding": "sm",
            "radius": "sm", "gap": "xs", "children": [
                {"kind": "text", "tone": "warning", "value": "文件已被外部修改，已阻止覆盖"},
                {"kind": "row", "wrap": True, "gap": "sm", "children": [
                    {"kind": "button", "tone": "danger", "size": "sm",
                     "include_input_keys": [EDITOR_KEY],
                     "label": "覆盖保存", "action_id": "diff.overwrite"},
                    {"kind": "button", "size": "sm",
                     "label": "放弃草稿并重载", "action_id": "diff.reload"},
                ]},
            ],
        })
    elif hint:
        children.append(text(hint, "warning"))
    children.append({"kind": "divider"})
    if preview:
        files = file_list(changes, query, preview.path, dirty, slot)
        if preview.warning:
            editor = {"kind": "box", "grow": True, "padding": "sm",
                      "children": [text(preview.warning, "muted")]}
        else:
            editor = {
                "kind": "diff_editor", "key": EDITOR_KEY, "path": preview.path,
                "sync_mode": sync_mode,
                "original": preview.original, "modified": preview.modified, "revision": revision,
                "mode": mode, "read_only": preview.read_only, "soft_wrap": tab and soft_wrap,
                "grow": True, "save_action_id": "diff.save", "change_action_id": "diff.change",
                "payload": {"slot": slot, "workspace_id": workspace_id, "doc_id": doc_id},
            }
        if tab:
            children.append({"kind": "row", "grow": True, "wrap": False, "align": "stretch",
                             "gap": "sm", "children": [
                                 files, {"kind": "divider", "orientation": "vertical"}, editor,
                             ]})
        else:
            children.extend([files, {"kind": "divider"}, editor])
    else:
        children.append(text(empty, "muted"))
    return {"kind": "box" if tab else "column", "grow": True, "gap": "sm",
            **({"padding": "sm"} if tab else {}), "children": children}
