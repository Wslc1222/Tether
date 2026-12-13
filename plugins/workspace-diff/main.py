from __future__ import annotations

import json
import os
import select
import sys
import time
from dataclasses import replace
from pathlib import Path

import ui
from git_backend import Change, Repository, checked_path, save
from ui import PANEL, TAB


def emit(frame: dict) -> None:
    print(json.dumps(frame, ensure_ascii=False), flush=True)


def notify(event: str, **params) -> None:
    emit({"event": event, "params": params})


class WorkspaceDiff:
    def __init__(self):
        self.workspaces = {}
        self.active_id = None
        self.pending_workspace_id = None
        self.awaiting_clean_revision = None
        self.workspace = None
        self.repo = None
        self.changes = []
        self.preview = None
        self.revision = 0
        self.loaded_doc_id = 0
        self.sync_mode = "reset"
        self.dirty = False
        self.pending_conflict_content = None
        self.hint = ""
        self.empty = ""
        self.slot = None
        self.modes = {PANEL: "unified", TAB: "split"}
        self.soft_wrap = False
        self.query = ""
        self.refresh_at = None
        self.toggle_id = 0

    @property
    def loaded_workspace_id(self) -> str | None:
        return self.workspace["id"] if self.workspace else None

    @property
    def selected_path(self) -> str | None:
        return self.preview.path if self.preview else None

    @property
    def name(self) -> str:
        if not self.workspace:
            return "工作区 Diff"
        return self.workspace.get("name") or Path(self.workspace["path"]).name

    def reset_document(self, preview) -> None:
        self.preview = preview
        self.revision += 1
        # 加载时的版本号即文档身份。保存只推进版本号，重载才更换身份。
        self.loaded_doc_id = self.revision
        self.sync_mode = "reset"
        self.awaiting_clean_revision = None
        self.pending_conflict_content = None
        self.dirty = False

    def set_tab(self, focus: bool) -> None:
        notify("ui.set_command_tab", open=True, title=f"Diff · {self.name}", icon="file-diff",
               badge=str(len(self.changes)), badge_tone="accent", focus=focus)

    def render(self) -> None:
        if self.slot:
            root = ui.render(
                self.slot, name=self.name, branch=self.repo.branch if self.repo else "",
                changes=self.changes, preview=self.preview, revision=self.revision,
                workspace_id=self.loaded_workspace_id, doc_id=self.loaded_doc_id,
                sync_mode=self.sync_mode,
                mode=self.modes[self.slot], soft_wrap=self.soft_wrap, query=self.query,
                dirty=self.dirty, hint=self.hint, empty=self.empty,
                conflict=self.pending_conflict_content is not None,
            )
            notify("ui.render", slot=self.slot, root=root)

    def prepare_slot(self, slot: str) -> None:
        # 在宿主展示目标槽位前替换历史快照。可见槽位之间切换无需重新读盘。
        hidden = self.slot is None
        self.slot = slot
        if hidden:
            self.refresh(opening=True)
        else:
            self.render()

    def refresh(self, *, manual: bool = False, opening: bool = False, reload_current: bool = False) -> None:
        self.refresh_at = None
        workspace = self.workspaces.get(self.active_id)
        if self.dirty or self.awaiting_clean_revision is not None:
            # 两个槽位共享宿主草稿，切换时保持原文件和 revision。
            self.pending_workspace_id = self.active_id if self.active_id != self.loaded_workspace_id else None
            if workspace != self.workspace:
                self.hint = "请先按 ⌘S 保存当前文件"
            elif manual:
                self.changes = self.repo.changes()
                self.hint = "已刷新列表，保留当前编辑"
                if self.slot == TAB:
                    self.set_tab(False)
            elif not opening:
                self.hint = "可能有外部改动，可刷新列表"
            self.render()
            return
        if not self.slot and self.pending_workspace_id is None:
            return
        self.pending_workspace_id = None
        self.hint = ""
        if workspace != self.workspace:
            self.workspace = workspace
            self.query = ""
            self.preview = None
        self.repo = None
        self.changes = []
        self.empty = "请选择工作区"
        try:
            if workspace:
                self.repo = Repository.discover(Path(workspace["path"]))
                self.empty = "当前工作区不在 Git 仓库中"
            if self.repo:
                self.changes = self.repo.changes()
                self.empty = "工作区暂无变更"
        except (OSError, ValueError) as error:
            self.empty = f"无法读取工作区 · {error}"
        selected = self.selected_path
        change = next((item for item in self.changes if item.path == selected), None)
        if (reload_current and selected and not change and self.repo
                and (self.repo.workspace / selected).is_file()):
            # 外部恢复到 HEAD 时，文件已经从变更列表消失，仍应在原位置重载。
            change = Change(selected, "M", 0, 0)
        if not change and self.changes:
            change = self.changes[0]
        preview = self.repo.preview(change) if change else None
        if not opening or preview != self.preview:
            self.reset_document(preview)
        self.render()
        if self.slot == TAB:
            self.set_tab(False)

    def save_current(self, content: str, *, overwrite: bool = False) -> None:
        preview = self.preview
        digest = save(self.repo.workspace, preview.path, content,
                      disk_sha256=preview.disk_sha256, overwrite=overwrite)
        if digest is None:
            self.awaiting_clean_revision = None
            self.dirty = True
            self.pending_conflict_content = content
            self.render()
            return

        # 即使写回 HEAD 后列表中不再包含此文件，仍回显保存基准以确认连续保存。
        self.preview = replace(preview, modified=content, disk_sha256=digest)
        self.pending_conflict_content = None
        self.dirty = False
        self.hint = ""
        self.refresh_at = None
        notify("app.toast", tone="success", message=f"已保存 {preview.path}")
        self.revision += 1
        self.sync_mode = "save_ack"
        self.awaiting_clean_revision = self.revision
        self.changes = self.repo.changes()
        self.render()
        if self.slot == TAB:
            self.set_tab(False)

    def handle(self, frame: dict) -> None:
        event = frame.get("event")
        params = frame.get("params") or {}
        if event == "host.init":
            if params["protocol_version"] != 3:
                sys.exit("需要 Tether 插件协议 v3")
            self.workspaces = {w["id"]: w for w in params["snapshot"]["workspaces"]}
            self.active_id = params["app"].get("active_workspace_id")
        elif event == "app.changed":
            active = params["app"].get("active_workspace_id")
            if active != self.active_id:
                self.active_id = active
                self.refresh()
        elif event == "core.workspace_changed":
            self.workspaces = {w["id"]: w for w in params["workspaces"]}
            if self.workspaces.get(self.active_id) != self.workspace:
                self.refresh()
        elif event == "core.session_updated":
            session = params["session"]
            if (self.slot and session["workspace_id"] == self.active_id
                    and session["status"] in ("completed", "failed", "cancelled")):
                self.refresh_at = time.monotonic() + 0.3
        elif event == "ui.slot_state" and params["slot"] in self.modes:
            if params["visible"]:
                if self.slot != params["slot"]:
                    self.prepare_slot(params["slot"])
            elif self.slot == params["slot"]:
                self.slot = None
                self.refresh_at = None
        elif event == "ui.action":
            self.action(params["action_id"], params.get("payload") or {})
        elif not event and frame.get("id") == self.toggle_id:
            state = frame.get("result") or {}
            panel = state.get("right_panel") or {}
            opening = not (panel.get("open") and panel.get("plugin_id") == "workspace-diff")
            if opening:
                self.prepare_slot(PANEL)
            if any(t["plugin_id"] == "workspace-diff" for t in state.get("command_tabs", [])):
                notify("ui.set_command_tab", open=False)
            notify("ui.set_right_panel", open=opening)

    def action(self, action: str, payload: dict) -> None:
        if action == "toggle_diff":
            self.toggle_id += 1
            emit({"id": self.toggle_id, "method": "app.get_state", "params": {}})
            return
        # 保存和防抖后的脏状态可能在原槽位隐藏后才到达。
        if action in ("diff.change", "diff.save"):
            if (not self.preview or self.preview.read_only
                    or payload.get("workspace_id") != self.loaded_workspace_id
                    or payload.get("doc_id") != self.loaded_doc_id
                    or payload.get("path") != self.selected_path):
                return
            if action == "diff.save":
                self.save_current(payload["content"])
                return
            if self.awaiting_clean_revision is not None:
                if payload.get("revision") != self.awaiting_clean_revision:
                    return
                self.awaiting_clean_revision = None
            elif payload.get("revision") != self.revision:
                return
            elif self.dirty == payload["dirty"] and self.pending_workspace_id is None:
                return
            self.dirty = payload["dirty"]
            if not self.dirty:
                self.pending_conflict_content = None
                # 保存确认和撤销到已保存基准都可以完成挂起的工作区切换。
                if self.pending_workspace_id is not None or self.hint:
                    self.refresh()
                    return
            elif self.pending_workspace_id is not None:
                self.hint = "请先按 ⌘S 保存当前文件"
            self.render()
            return
        if not self.slot:
            return
        if action == "diff.expand":
            self.prepare_slot(TAB)
            self.set_tab(True)
            notify("ui.set_right_panel", open=False)
        elif action == "diff.panel":
            self.prepare_slot(PANEL)
            notify("ui.set_command_tab", open=False)
            notify("ui.set_right_panel", open=True)
        elif action == "diff.refresh":
            self.refresh(manual=True)
        elif action == "diff.search":
            self.query = payload["value"]
            self.render()
        elif action == "diff.select":
            if self.preview and self.preview.path == payload["path"]:
                return
            if self.dirty or self.awaiting_clean_revision is not None:
                notify("app.toast", tone="warning", message="请先按 ⌘S 保存当前文件")
                return
            change = next((c for c in self.changes if c.path == payload["path"]), None)
            if change:
                self.reset_document(self.repo.preview(change))
                self.render()
        elif action == "diff.mode":
            self.modes[self.slot] = "split" if self.modes[self.slot] == "unified" else "unified"
            self.render()
        elif action == "diff.wrap":
            self.soft_wrap = not self.soft_wrap
            self.render()
        elif action in ("diff.reveal", "diff.open") and self.preview:
            path = checked_path(self.repo.workspace, self.preview.path)
            if not path.is_file():
                raise ValueError("文件不存在或不是普通文件")
            notify("app.open_path" if action == "diff.open" else "app.reveal_in_finder", path=str(path))
        elif action == "diff.overwrite" and self.pending_conflict_content is not None:
            content = payload.get("inputs", {}).get(ui.EDITOR_KEY, self.pending_conflict_content)
            self.save_current(content, overwrite=True)
        elif action == "diff.reload" and self.pending_conflict_content is not None:
            self.pending_conflict_content = None
            self.dirty = False
            self.refresh(reload_current=True)


def main() -> None:
    plugin = WorkspaceDiff()
    # 同一事件循环处理输入和防抖期限，避免刷新与保存并发修改编辑器状态。
    pending = bytearray()
    while True:
        timeout = None
        if plugin.refresh_at is not None:
            timeout = plugin.refresh_at - time.monotonic()
            if timeout <= 0:
                plugin.refresh()
                continue
        if not select.select([sys.stdin], [], [], timeout)[0]:
            continue
        chunk = os.read(sys.stdin.fileno(), 65536)
        if not chunk:
            break
        pending.extend(chunk)
        while b"\n" in pending:
            line, _, pending = pending.partition(b"\n")
            try:
                frame = json.loads(line)
                if frame.get("event") == "host.shutdown":
                    return
                plugin.handle(frame)
            except (OSError, ValueError, TypeError, KeyError, AttributeError) as error:
                notify("app.toast", tone="warning", message=f"工作区 Diff · {error}")


if __name__ == "__main__":
    main()
