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
from ui import PANEL, POPOVER, TAB


def emit(frame: dict) -> None:
    print(json.dumps(frame, ensure_ascii=False), flush=True)


def notify(event: str, **params) -> None:
    emit({"event": event, "params": params})


class WorkspaceDiff:
    def __init__(self):
        self.workspaces = {}
        self.focus_view = None
        self.focus_workspace_id = None
        self.tab_workspace = None
        self.tab_from_plugin = False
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
        self.tab_open: bool = False
        self.popover_visible = False
        self.modes = {PANEL: "unified", TAB: "split"}
        self.soft_wrap = False
        self.query = ""
        self.refresh_at = None
        self.toggle_id = 0

    @property
    def active_id(self) -> str | None:
        # 标签页复用指挥台的容器，但文档仍属于放大时正在查看的仓库。
        if self.slot == TAB and self.tab_workspace:
            return self.tab_workspace["id"]
        return self.focus_workspace_id

    @property
    def target_workspace(self):
        workspace = self.workspaces.get(self.active_id)
        if self.slot == TAB and self.tab_workspace and workspace:
            if workspace["path"] != self.tab_workspace["path"]:
                return None
        return workspace

    @property
    def loaded_workspace_id(self) -> str | None:
        return self.workspace["id"] if self.workspace else None

    @property
    def selected_path(self) -> str | None:
        return self.preview.path if self.preview else None

    @property
    def draft_protected(self) -> bool:
        return self.dirty or self.awaiting_clean_revision is not None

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

    def select_file(self, path: str) -> bool:
        if self.selected_path == path:
            return True
        if self.draft_protected:
            notify("app.toast", tone="warning", message="请先按 ⌘S 保存当前文件")
            return False
        change = next((item for item in self.changes if item.path == path), None)
        if not change:
            return False
        self.reset_document(self.repo.preview(change))
        return True

    def set_tab(self, focus: bool) -> None:
        if focus:
            self.tab_workspace = self.workspace
            self.tab_from_plugin = self.focus_view != "command"
            self.pending_workspace_id = None
        notify("ui.set_command_tab", open=True, title=f"Diff · {self.name}", icon="file-diff",
               badge=str(len(self.changes)), badge_tone="accent", focus=focus)
        self.tab_open = True

    def render(self) -> None:
        if self.popover_visible:
            root = ui.overview(
                self.name, self.repo.branch if self.repo else "", self.changes,
                self.selected_path, self.dirty, self.empty, self.focus_workspace_id != self.loaded_workspace_id,
                hint=self.hint, inspector=self.focus_view != "command",
            )
            notify("ui.render", slot=POPOVER, root=root)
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

    def open_panel(self) -> None:
        returning = self.slot == TAB and self.tab_from_plugin
        if returning and self.focus_view == "command":
            # 宿主恢复来源视图前，迟到的保存确认不能用旧指挥台焦点重载同名文件。
            self.focus_workspace_id = self.loaded_workspace_id
        if self.slot == TAB and not returning and self.focus_workspace_id != self.loaded_workspace_id:
            self.popover_visible = False
            self.slot = PANEL
            self.refresh(opening=True)
        elif self.popover_visible:
            self.popover_visible = False
            self.slot = PANEL
            self.render()
        else:
            self.prepare_slot(PANEL)
        # 切回会话只隐藏 Diff 标签，后台标签仍须在打开右栏前关闭。
        if self.tab_open:
            notify("ui.set_command_tab", open=False)
            self.tab_open = False
            self.tab_workspace = None
            self.tab_from_plugin = False
        if not returning and self.focus_view == "command":
            notify("ui.set_right_panel", open=True)
        else:
            notify("ui.set_right_panel", open=True, role="inspector")

    def refresh_changes(self, *, discover: bool = False) -> bool:
        # 读取全部成功后再替换快照，避免把旧文件与新工作区混用。
        workspace = self.target_workspace if discover else self.workspace
        repo = self.repo
        try:
            if discover:
                repo = Repository.discover(Path(workspace["path"])) if workspace else None
            changes = repo.changes() if repo else []
        except (OSError, ValueError):
            self.hint = "刷新 Git 状态失败，已保留当前编辑"
            return False
        if workspace != self.workspace:
            self.workspace = workspace
            self.query = ""
            self.preview = None
        self.repo = repo
        self.changes = changes
        self.hint = ""
        self.empty = "当前工作区无改动" if repo else "当前工作区不在 Git 仓库中" if workspace else "请选择工作区"
        return True

    def refresh(self, *, manual: bool = False, opening: bool = False, reload_current: bool = False) -> None:
        self.refresh_at = None
        workspace = self.target_workspace
        if self.draft_protected and not reload_current:
            # 两个槽位共享宿主草稿，切换时保持原文件和 revision。
            self.pending_workspace_id = self.active_id if self.active_id != self.loaded_workspace_id else None
            if workspace != self.workspace:
                self.hint = "请先按 ⌘S 保存当前文件"
            elif manual or self.popover_visible:
                if self.refresh_changes() and manual:
                    self.hint = "已刷新列表，保留当前编辑"
                if self.slot == TAB:
                    self.set_tab(False)
            elif not opening:
                self.hint = "可能有外部改动，可刷新列表"
            self.render()
            return
        if not self.slot and not self.popover_visible and self.pending_workspace_id is None:
            return
        if not self.refresh_changes(discover=True):
            self.render()
            return
        self.pending_workspace_id = None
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
        # 草稿可以跨焦点保留，但原工作区移除或换址后不能再向缓存的目录写入。
        source = self.workspaces.get(self.loaded_workspace_id)
        if not source or Path(source["path"]).resolve() != self.repo.workspace:
            self.hint = "原工作区已移除或路径已变更，无法保存当前草稿"
            self.render()
            notify("app.toast", tone="warning", message=self.hint)
            return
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
        self.refresh_changes()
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
            emit({"id": "focus", "method": "app.get_focus_context", "params": {}})
        elif event == "app.focus_changed" or (not event and frame.get("id") == "focus"):
            if not event:
                if self.focus_view is not None or not frame.get("ok"):
                    return
                params = frame["result"]
            previous_view = self.focus_view
            self.focus_view = params["view"]
            previous_id = self.active_id
            self.focus_workspace_id = params.get("workspace_id")
            if self.active_id != previous_id:
                if self.active_id and self.popover_visible and not self.slot and not self.draft_protected:
                    self.refresh_at = time.monotonic() + 0.3
                else:
                    self.refresh()
            elif self.popover_visible and (previous_view != self.focus_view or self.slot == TAB):
                self.render()
        elif event == "core.workspace_changed":
            self.workspaces = {w["id"]: w for w in params["workspaces"]}
            if self.target_workspace != self.workspace:
                self.refresh()
        elif event == "core.session_updated":
            session = params["session"]
            if ((self.slot or self.popover_visible) and session["workspace_id"] == self.active_id
                    and session["status"] in ("completed", "failed", "cancelled")):
                self.refresh_at = time.monotonic() + 0.3
        elif event == "ui.slot_state" and params["slot"] == POPOVER:
            if self.popover_visible != params["visible"]:
                self.popover_visible = params["visible"]
                if self.popover_visible:
                    self.refresh(opening=True)
                elif not self.slot:
                    self.refresh_at = None
        elif event == "ui.slot_state" and params["slot"] in self.modes:
            if params["visible"]:
                if params["slot"] == TAB:
                    self.tab_open = True
                if self.slot != params["slot"]:
                    self.prepare_slot(params["slot"])
                    if self.slot == TAB and self.tab_workspace is None:
                        self.tab_workspace = self.workspace
            elif self.slot == params["slot"]:
                was_tab = self.slot == TAB
                self.slot = None
                if was_tab:
                    # 主动切回会话会使宿主的返回目标失效。后台标签仍保留其仓库绑定。
                    self.tab_from_plugin = False
                    if self.popover_visible and self.active_id != self.loaded_workspace_id:
                        self.refresh(opening=True)
                if not self.popover_visible:
                    self.refresh_at = None
        elif event == "ui.action":
            if params["action_id"] == "toggle_diff" and params.get("slot", POPOVER) is None:
                # 旧版无槽位顶栏动作仍按发起端的面板状态切换。
                self.toggle_id += 1
                emit({"id": self.toggle_id, "method": "app.get_state", "params": {}})
            else:
                self.action(params["action_id"], params.get("payload") or {})
        elif not event and frame.get("id") == self.toggle_id:
            state = frame.get("result") or {}
            panel = state.get("right_panel") or {}
            opening = not (panel.get("open") and panel.get("plugin_id") == "workspace-diff")
            if opening:
                if any(tab["plugin_id"] == "workspace-diff" for tab in state.get("command_tabs", [])):
                    self.tab_open = True
                self.open_panel()
            else:
                notify("ui.set_right_panel", open=False)

    def action(self, action: str, payload: dict) -> None:
        if action in ("toggle_diff", "overview.refresh"):
            self.popover_visible = True
            self.refresh(opening=True)
            return
        if action in ("overview.select", "overview.panel", "overview.tab"):
            if self.refresh_at is not None:
                self.refresh(opening=True)
            if action == "overview.select" and not self.select_file(payload["path"]):
                return
            # 使用概览刚读取的快照，先渲染再切换，整个过程不重新加载草稿。
            if action == "overview.tab":
                self.popover_visible = False
                self.slot = TAB
                self.render()
                notify("ui.set_popover", open=False)
                self.set_tab(True)
            else:
                self.open_panel()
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
            # 切换到没有工作区的视图时，目标 ID 本身就是 None。
            switching = self.active_id != self.loaded_workspace_id
            if self.awaiting_clean_revision is not None:
                if payload.get("revision") != self.awaiting_clean_revision:
                    return
                self.awaiting_clean_revision = None
            elif payload.get("revision") != self.revision:
                return
            elif self.dirty == payload["dirty"] and not switching:
                return
            self.dirty = payload["dirty"]
            if not self.dirty:
                self.pending_conflict_content = None
                # 保存确认和撤销到已保存基准都可以完成挂起的工作区切换。
                if switching or self.hint:
                    self.refresh()
                    return
            elif switching:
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
            self.open_panel()
        elif action == "diff.refresh":
            self.refresh(manual=True)
        elif action == "diff.search":
            self.query = payload["value"]
            self.render()
        elif action == "diff.select":
            if self.selected_path != payload["path"] and self.select_file(payload["path"]):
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
