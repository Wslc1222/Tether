from __future__ import annotations

import json
import os
import select
import sys
import time
from dataclasses import replace
from pathlib import Path

import ui
from git_backend import Change, RepoGroup, checked_path, discover_repositories, save
from ui import MODAL, PANEL, POPOVER, TAB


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
        self.pending_workspace_id = None
        self.awaiting_clean_revision = None
        self.workspace = None
        self.repositories: dict[str, RepoGroup] = {}
        self.repo_id = ""
        self.repo_filter = ""
        self.expanded = {}
        self.file_groups = {}
        self.collapsed_dirs = set()
        self.category = "all"
        self.picker_open = False
        self.cursor = (1, 1)
        self.hunks = (0, None)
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
        self.surface_mode = None
        self.tab_open: bool = False
        self.popover_visible = False
        self.overview_category = "all"
        self.overview_page = 0
        self.peek_target: tuple[str, str] | None = None
        self.peek_cache: dict[tuple, object] = {}
        self.modes = {PANEL: "unified", TAB: "split", MODAL: "split"}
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
            return "代码变更"
        return self.workspace.get("name") or Path(self.workspace["path"]).name

    def reset_document(self, preview) -> None:
        self.preview = preview
        self.cursor = (1, 1)
        self.hunks = (0, None)
        self.revision += 1
        # 加载时的版本号即文档身份。保存只推进版本号，重载才更换身份。
        self.loaded_doc_id = self.revision
        self.sync_mode = "reset"
        self.awaiting_clean_revision = None
        self.pending_conflict_content = None
        self.dirty = False

    def peek_cache_key(self, repo_id: str, change: Change) -> tuple:
        return (
            self.loaded_workspace_id,
            repo_id,
            change.path,
            (change.status, change.old_path, change.additions, change.deletions, change.lines_omitted),
        )

    def invalidate_peek(self, *, clear_target: bool = False) -> None:
        self.peek_cache.clear()
        if clear_target:
            self.peek_target = None

    def current_peek(self) -> tuple[tuple[str, str] | None, object | None]:
        if not self.peek_target:
            return None, None
        repo_id, path = self.peek_target
        group = self.repositories.get(repo_id)
        change = next((item for item in group.changes if item.path == path), None) if group else None
        if not change:
            self.peek_target = None
            return None, None
        return self.peek_target, self.peek_cache.get(self.peek_cache_key(repo_id, change))

    def select_file(self, repo_id: str, path: str) -> bool:
        if (repo_id, path) == (self.repo_id, self.selected_path):
            return True
        if self.draft_protected:
            notify("app.toast", tone="warning", message="请先按 ⌘S 保存当前文件")
            return False
        group = self.repositories.get(repo_id)
        if not group:
            return False
        change = next((item for item in group.changes if item.path == path), None)
        if not change:
            return False
        if repo_id != self.repo_id:
            self.invalidate_peek(clear_target=True)
        self.repo_id = repo_id
        self.reset_document(group.repo.preview(change))
        return True

    def set_tab(self, focus: bool) -> None:
        notify("ui.set_command_tab", open=True, title=f"Diff · {self.name}", icon="file-diff",
               badge=str(len(self.changes)), badge_tone="accent", focus=focus)
        self.tab_open = True

    def render(self) -> None:
        if self.popover_visible:
            if self.overview_category != "all" and not ui.filter_by_category(self.changes, self.overview_category):
                self.overview_category = "all"
                self.overview_page = 0
            peek_target, peek_diff = self.current_peek()
            root, self.overview_page = ui.overview(
                self.name, self.repositories, self.changes, self.repo_id, self.expanded,
                self.selected_path, self.dirty, self.empty, self.focus_workspace_id != self.loaded_workspace_id,
                draft_protected=self.draft_protected, hint=self.hint,
                category=self.overview_category, page=self.overview_page,
                peek_target=peek_target, peek_diff=peek_diff,
            )
            notify("ui.render", slot=POPOVER, root=root)
        if self.slot:
            root = ui.render(
                self.slot, name=self.name, repositories=self.repositories,
                repo_id=self.repo_id, repo_filter=self.repo_filter, inspector=self.focus_view != "command",
                changes=self.changes, preview=self.preview, revision=self.revision,
                workspace_id=self.loaded_workspace_id, doc_id=self.loaded_doc_id,
                sync_mode=self.sync_mode, cursor=self.cursor, hunks=self.hunks,
                category=self.category, collapsed_dirs=self.collapsed_dirs,
                expanded=self.file_groups, picker_open=self.picker_open,
                mode=self.modes[self.slot], soft_wrap=self.soft_wrap, query=self.query,
                dirty=self.dirty, hint=self.hint, empty=self.empty,
                conflict=self.pending_conflict_content is not None,
            )
            notify("ui.render", slot=self.slot, root=root)

    def prepare_slot(self, slot: str) -> None:
        # 在宿主展示目标槽位前替换历史快照。可见槽位之间切换无需重新读盘。
        hidden = self.slot is None
        self.slot = slot
        # 宿主左拉升格时先卸载右栏，再挂载全宽弹窗。沿用编辑器身份和当前快照。
        if hidden and not (slot == MODAL and self.preview and
                           (self.draft_protected or self.target_workspace == self.workspace)):
            self.refresh(opening=True)
        else:
            self.render()

    def open_panel(self) -> None:
        previous = self.slot
        from_overview = self.popover_visible
        self.popover_visible = False
        self.slot = PANEL
        if from_overview:
            self.picker_open = False
            self.query = self.repo_filter = ""
            self.category = "all"
        if (previous is None and not from_overview) or self.target_workspace != self.workspace:
            self.refresh(opening=True)
        else:
            self.render()
        if previous == MODAL:
            notify("ui.set_modal", open=False)
        if self.focus_view == "command" and previous != MODAL:
            if self.tab_open:
                notify("ui.set_command_tab", open=False)
                self.tab_open = False
                self.tab_workspace = None
            notify("ui.set_right_panel", open=True)
        else:
            notify("ui.set_right_panel", open=True, role="inspector")

    def open_full(self) -> None:
        from_panel = self.slot == PANEL
        self.popover_visible = False
        # 显式放大以当前焦点为准，后台标签只在直接重新激活时沿用原绑定。
        self.slot = TAB if self.focus_view == "command" else MODAL
        if self.slot == TAB:
            # 草稿仍绑定旧工作区，标签绑定目标工作区，保存确认后再加载目标文档。
            self.tab_workspace = self.workspaces.get(self.focus_workspace_id)
        if self.target_workspace != self.workspace:
            self.refresh(opening=True)
        else:
            self.render()
        if not from_panel:
            notify("ui.set_popover", open=False)
        if self.slot == TAB:
            self.set_tab(True)
        else:
            notify("ui.set_modal", open=True, title=f"代码变更 · {self.name}", size="full")
        if from_panel:
            notify("ui.set_right_panel", open=False)

    def refresh_changes(self, *, discover: bool = False) -> bool:
        # 读取全部成功后再替换快照，避免把旧文件与新工作区混用。
        workspace = self.target_workspace if discover else self.workspace
        try:
            repositories = discover_repositories(Path(workspace["path"])) if workspace else {}
        except (OSError, ValueError):
            self.hint = "刷新 Git 状态失败，已保留当前编辑"
            return False
        if not discover and self.preview and self.repo_id not in repositories:
            self.hint = "原仓库不可用，已保留当前编辑"
            return False
        if workspace != self.workspace:
            self.workspace = workspace
            self.query = self.repo_filter = self.repo_id = ""
            self.expanded.clear()
            self.file_groups.clear()
            self.collapsed_dirs.clear()
            self.category = "all"
            self.overview_category = "all"
            self.overview_page = 0
            self.picker_open = False
            self.preview = None
        if self.repo_filter not in repositories or len(repositories) < 2:
            self.repo_filter = ""
        self.repositories = repositories
        self.changes = [change for group in repositories.values() for change in group.changes]
        if not ui.filter_by_category(self.changes, self.category):
            self.category = "all"
        self.invalidate_peek(clear_target=True)
        self.hint = ""
        if not workspace:
            self.empty = "请选择工作区"
        elif not repositories:
            self.empty = "未检测到 Git 仓库"
        elif len(repositories) == 1:
            self.empty = "当前工作区无改动"
        else:
            self.empty = f"{len(repositories)} 个仓库均无改动"
        return True

    def refresh(self, *, manual: bool = False, opening: bool = False, reload_current: bool = False) -> None:
        self.refresh_at = None
        workspace = self.target_workspace
        if self.draft_protected and not reload_current:
            # 各槽位共享宿主草稿，切换时保持原文件和 revision。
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
        group = self.repositories.get(self.repo_id)
        change = next((item for item in group.changes if item.path == selected), None) if group else None
        if (reload_current and selected and not change and group
                and (group.repo.workspace / selected).is_file()):
            # 外部恢复到 HEAD 时，文件已经从变更列表消失，仍应在原位置重载。
            change = Change(selected, "M", 0, 0)
        if not change and (self.repo_filter or self.query or self.category != "all"):
            visible = ui.visible_changes(self.repositories, self.repo_filter, self.query, self.slot or PANEL, self.category)
            if visible:
                first = next(iter(visible))
                group = self.repositories[first]
                change = visible[first][0]
        if not change:
            group = next(iter(self.repositories.values()), None)
            change = group.changes[0] if group and group.changes else None
        repo_id = group.repo_id if group else ""
        preview = group.repo.preview(change) if change else None
        if not opening or repo_id != self.repo_id or preview != self.preview:
            self.repo_id = repo_id
            self.reset_document(preview)
        self.render()
        if self.slot == TAB:
            self.set_tab(False)

    def document_directory(self) -> Path | None:
        # 草稿可以跨焦点保留，文件操作仍须使用有效的原工作区绑定。
        source = self.workspaces.get(self.loaded_workspace_id)
        repo = self.repositories[self.repo_id].repo
        if not source or (Path(source["path"]).resolve() / self.repo_id) != repo.workspace.resolve():
            self.hint = "原工作区已移除或路径已变更，无法操作当前文件"
            self.render()
            notify("app.toast", tone="warning", message=self.hint)
            return None
        return repo.workspace

    def save_current(self, content: str, *, overwrite: bool = False) -> None:
        directory = self.document_directory()
        if directory is None:
            return
        preview = self.preview
        digest = save(directory, preview.path, content,
                      disk_sha256=preview.disk_sha256, overwrite=overwrite)
        if digest is None:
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
        self.invalidate_peek(clear_target=True)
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
            elif ((self.popover_visible or self.slot == PANEL) and previous_view != self.focus_view
                  or self.popover_visible and self.slot == TAB):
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
        elif event == "ui.surface_changed":
            if params.get("entry_id") != "toggle_diff":
                return
            mode = params.get("mode")
            visible = bool(params.get("visible"))
            if mode not in ("card", "panel", "tab"):
                return
            if visible:
                self.surface_mode = mode
                if mode == "card":
                    self.popover_visible = True
                    self.refresh(opening=True)
                elif mode == "panel":
                    self.prepare_slot(PANEL)
                elif mode == "tab":
                    self.tab_open = True
                    self.prepare_slot(TAB)
                    if self.tab_workspace is None:
                        self.tab_workspace = self.workspaces.get(self.focus_workspace_id) or self.workspace
            elif self.surface_mode == mode:
                self.surface_mode = None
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
                        self.tab_workspace = self.workspaces.get(self.focus_workspace_id) or self.workspace
            elif self.slot == params["slot"]:
                was_tab = self.slot == TAB
                self.slot = None
                if was_tab and self.popover_visible and self.active_id != self.loaded_workspace_id:
                    self.refresh(opening=True)
                if not self.popover_visible:
                    self.refresh_at = None
        elif event == "ui.action":
            if params["action_id"] == "toggle_diff" and params.get("slot") in (PANEL, TAB):
                # 宿主按上次形态直接展开面板或标签，挂载通知负责渲染，不能再打开摘要卡。
                return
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
        if action == "overview.close":
            self.popover_visible = False
            notify("ui.set_popover", open=False)
            return
        if action == "overview.category":
            category = payload.get("value", "all")
            if category in ui.CARD_CATEGORIES:
                self.overview_category = category
                self.overview_page = 0
                self.peek_target = None
                self.render()
            return
        if action == "overview.page":
            target = payload.get("page")
            delta = payload.get("delta")
            if isinstance(target, int) and not isinstance(target, bool):
                self.overview_page = max(0, target)
            elif isinstance(delta, int) and not isinstance(delta, bool):
                self.overview_page = max(0, self.overview_page + delta)
            self.peek_target = None
            self.render()
            return
        if action == "overview.peek":
            repo_id = payload.get("repo_id")
            path = payload.get("path")
            if not isinstance(repo_id, str) or not isinstance(path, str):
                return
            target = (repo_id, path)
            if self.peek_target == target:
                self.peek_target = None
            else:
                group = self.repositories.get(repo_id)
                change = next((item for item in group.changes if item.path == path), None) if group else None
                if not change:
                    return
                key = self.peek_cache_key(repo_id, change)
                if key not in self.peek_cache:
                    self.peek_cache[key] = group.repo.micro_preview(change)
                self.peek_target = target
            self.render()
            return
        if action in ("overview.toggle", "diff.toggle"):
            expanded = self.expanded if action == "overview.toggle" else self.file_groups
            group = self.repositories.get(payload["repo_id"])
            if group:
                expanded[group.repo_id] = not expanded.get(group.repo_id, bool(group.changes))
                if action == "overview.toggle" and self.peek_target and self.peek_target[0] == group.repo_id:
                    if not expanded[group.repo_id]:
                        self.peek_target = None
                self.render()
            return
        if action in ("overview.select", "overview.panel", "overview.tab"):
            if self.refresh_at is not None:
                self.refresh(opening=True)
            if action == "overview.select" and not self.select_file(payload["repo_id"], payload["path"]):
                return
            # 使用概览刚读取的快照，先渲染再切换，整个过程不重新加载草稿。
            if action == "overview.tab":
                self.query = self.repo_filter = ""
                self.category = "all"
                self.open_full()
            else:
                self.open_panel()
            return
        # 保存和防抖后的脏状态可能在原槽位隐藏后才到达。
        if action in ("diff.change", "diff.save", "diff.reveal", "diff.open", "diff.overwrite", "diff.reload"):
            if (not self.preview
                    or payload.get("workspace_id") != self.loaded_workspace_id
                    or payload.get("repo_id") != self.repo_id
                    or payload.get("doc_id") != self.loaded_doc_id
                    or type(payload.get("doc_id")) is not int
                    or payload.get("path") != self.selected_path
                    or type(payload.get("revision")) is not int
                    or payload["revision"] != self.revision):
                return
            if self.preview.read_only and action in ("diff.save", "diff.overwrite"):
                return
        if action == "diff.save":
            self.save_current(payload["content"])
            return
        if action == "diff.change":
            reason = payload.get("reason")
            if "reason" in payload and reason not in ("cursor", "hunk", "save_ack", "dirty"):
                return
            cursor = (payload.get("line", self.cursor[0]), payload.get("column", self.cursor[1]))
            count = payload.get("hunk_count", self.hunks[0])
            index = payload.get("hunk_index", self.hunks[1])
            if type(count) is not int or count < 0 or (index is not None and
                    (type(index) is not int or not 1 <= index <= count)):
                return
            old_cursor, old_hunks = self.cursor, self.hunks
            self.cursor, self.hunks = cursor, (count, index)
            confirmed = self.awaiting_clean_revision == self.revision and reason in (None, "save_ack")
            dirty = payload["dirty"] and not self.preview.read_only
            # 导航与后台计算只更新底栏。即使同版本也不能把干净快照当成保存确认。
            if reason in ("cursor", "hunk") or (not confirmed and dirty == self.dirty):
                if self.slot and not self.preview.warning:
                    if old_cursor != cursor:
                        notify("ui.render_patch", slot=self.slot, key="diff-cursor", node=ui.cursor_position(cursor))
                    if old_hunks != self.hunks:
                        notify("ui.render_patch", slot=self.slot, key="diff-hunk", node=ui.hunk_button(*self.hunks))
                return
            if confirmed:
                self.awaiting_clean_revision = None
            self.dirty = dirty
            switching = self.active_id != self.loaded_workspace_id
            if not self.draft_protected:
                self.pending_conflict_content = None
                if switching or self.hint:
                    self.refresh()
                    return
            elif switching and dirty:
                self.hint = "请先按 ⌘S 保存当前文件"
            self.render()
            return
        if not self.slot:
            return
        if action == "diff.close_panel" and self.slot == PANEL:
            notify("ui.set_right_panel", open=False)
        elif action == "diff.close_modal" and self.slot == MODAL:
            notify("ui.set_modal", open=False)
        elif action == "diff.directory":
            key = (payload["repo_id"], payload["directory"])
            self.collapsed_dirs.symmetric_difference_update({key})
            self.render()
        elif action == "diff.category" and payload.get("value") in ui.CARD_CATEGORIES:
            self.category = payload["value"]
            self.render()
        elif action == "diff.refresh":
            self.refresh(manual=True)
        elif action == "diff.picker":
            self.picker_open = not self.picker_open
            self.render()
        elif action == "diff.search":
            self.query = payload["value"]
            self.render()
        elif action == "diff.filter":
            self.repo_filter = payload["value"]
            self.invalidate_peek(clear_target=True)
            self.file_groups.pop(self.repo_filter, None)
            if not self.draft_protected:
                visible = ui.visible_changes(self.repositories, self.repo_filter, self.query, self.slot, self.category)
                if visible and not any(c.path == self.selected_path for c in visible.get(self.repo_id, ())):
                    first = next(iter(visible))
                    self.select_file(first, visible[first][0].path)
            self.render()
        elif action == "diff.select":
            if self.select_file(payload["repo_id"], payload["path"]):
                self.picker_open = False
                self.render()
        elif action == "diff.mode":
            mode = payload.get("mode")
            if mode not in ("split", "unified"):
                mode = "split" if self.modes[self.slot] == "unified" else "unified"
            self.modes[self.slot] = mode
            self.render()
        elif action == "diff.wrap":
            self.soft_wrap = not self.soft_wrap
            self.render()
        elif action in ("diff.reveal", "diff.open") and self.preview:
            directory = self.document_directory()
            if directory is None:
                return
            path = checked_path(directory, self.preview.path)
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
                notify("app.toast", tone="warning", message=f"代码变更 · {error}")


if __name__ == "__main__":
    main()
