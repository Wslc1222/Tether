from __future__ import annotations

import base64
import json
import os
import select
from pathlib import Path
import sys
from time import monotonic

from containers import archive, database
from fs_tree import browse, digest, inside, parse_anchor, save
from previewers import IMAGES, parse_source, preview

PANEL, TAB = "right_panel", "command_tab"


class FrameTooLarge(ValueError):
    pass


def emit(frame):
    line = json.dumps(frame, ensure_ascii=False, allow_nan=False, separators=(",", ":"))
    if len(line.encode()) >= 2 << 20:
        raise FrameTooLarge("预览内容超过宿主消息上限")
    print(line, flush=True)


class Plugin:
    def __init__(self):
        self.settings = {}
        self.width_file = None
        self.tree_width = None
        self.roots = {}
        self.focus = {}
        self.tree_workspace_id = None
        self.inspector = False
        self.slot = None
        self.tabs = {}
        self.current = None
        self.ready = False
        self.awaiting_mount_ready = False
        self.serial = 0
        self.callbacks = {}
        self.slot_op_id = 0
        self.visible_op_id = None
        self.moving = False
        self.pending_hide = None
        self.grant_pending = False
        self.image_urls = {}
        self.image_waiters = {}
        self.urls = set()
        self.generation = 0
        self.hidden = False
        self.document = None

    @property
    def tree_root(self):
        return self.roots.get(self.tree_workspace_id)

    def apply_focus(self, focus, initial=False):
        previous = self.focus
        self.focus = focus
        if not previous and self.current:
            # 旧版 open_file 可先于初始查询到达。只给省略 context 的标签补一次焦点。
            waiting = self.tabs[self.current].get("awaiting_focus")
            for tab in self.tabs.values():
                if tab.pop("awaiting_focus", False):
                    tab["workspace_id"] = focus.get("workspace_id")
            if waiting:
                self.tree_workspace_id = focus.get("workspace_id")
                self.refresh()
                return
            if initial:
                return
        if (previous.get("workspace_id"), previous.get("view")) == (focus.get("workspace_id"), focus["view"]):
            return
        old_root = self.tree_root
        self.tree_workspace_id = focus.get("workspace_id")
        if self.ready and old_root != self.tree_root:
            self.post(type="workspace", root=str(self.tree_root) if self.tree_root else None)

    def call(self, method, callback=None, **params):
        self.serial += 1
        emit(dict(id=self.serial, method=method, params=params))
        if callback:
            self.callbacks[self.serial] = (monotonic() + 3, callback)

    def timeout(self):
        now = monotonic()
        for key, (deadline, callback) in list(self.callbacks.items()):
            if deadline <= now:
                del self.callbacks[key]
                callback(dict(ok=False, error=dict(code="timeout", message="宿主响应超时")))
        deadlines = [deadline for deadline, _ in self.callbacks.values()]
        if self.pending_hide:
            deadline, _, _ = self.pending_hide
            if deadline <= now:
                self.release()
            else:
                deadlines.append(deadline)
        return max(0, min(deadlines) - monotonic()) if deadlines else None

    def post(self, **payload):
        self.call("webview.post_message", payload=payload)

    def notice(self, text):
        if self.ready:
            self.post(type="notice", text=text)
        else:
            self.call("app.toast", message=text, tone="warning")

    def release(self):
        self.pending_hide = None
        self.grant_pending = False
        self.generation += 1
        for url in self.urls:
            self.call("webview.revoke_file_url", url=url)
        self.urls.clear()
        self.image_urls.clear()
        self.image_waiters.clear()

    def grant(self, path, image_id=None):
        generation = self.generation
        if image_id is not None:
            if path in self.image_urls:
                self.post(type="image", id=image_id, url=self.image_urls[path])
                return
            if path in self.image_waiters:
                self.image_waiters[path].append(image_id)
                return
            self.image_waiters[path] = [image_id]
        else:
            self.grant_pending = True

        def received(response):
            info = response.get("result") or {}
            url = info.get("url")
            if generation != self.generation:
                if url:
                    self.call("webview.revoke_file_url", url=url)
                return
            if url:
                self.urls.add(url)
            if image_id is not None:
                if url:
                    self.image_urls[path] = url
                for waiting in self.image_waiters.pop(path):
                    self.post(type="image", id=waiting, url=url)
            else:
                self.grant_pending = False
                self.document.update(file_url=url, mime_type=info.get("mime_type"))
                if not url:
                    self.document["warning"] = "宿主未提供文件地址，可使用系统快速查看"
                self.publish()

        self.call("webview.grant_file_url", received, path=str(path))

    def tab_header(self, callback=None):
        self.call("ui.set_command_tab", callback, open=True, focus=callback is not None,
                  title=self.current.name if self.current else "文件预览",
                  badge=str(len(self.tabs)) if self.tabs else "", icon="file-text")

    def show(self, slot, moving=False, inspector=False):
        if slot not in (PANEL, TAB):
            raise ValueError("未知槽位")
        self.slot_op_id += 1
        operation = self.slot_op_id
        target_path = self.current
        previous_slot = self.slot
        previous_inspector = self.inspector

        def response(frame):
            if operation != self.slot_op_id or self.slot != slot:
                return
            if frame.get("ok"):
                self.visible_op_id = operation
                return
            if operation == self.visible_op_id:
                return
            self.moving = False
            if moving and previous_slot:
                self.slot = previous_slot
                self.inspector = previous_inspector
                self.visible_op_id = operation
                self.post(type="layout", slot=previous_slot)
                self.notice("无法切换文件预览位置，已恢复原布局")
                return
            self.slot = None
            self.awaiting_mount_ready = True
            self.release()
            self.call("app.toast", tone="warning", message="当前宿主无法打开文件预览槽位")
            if target_path:
                self.call("app.reveal_in_finder", path=str(target_path))

        # 双槽位迁移由宿主在一次 UI 更新内完成，避免出现中间的空页面。
        self.pending_hide = None
        self.moving = moving
        self.slot = slot
        self.inspector = inspector or self.focus.get("view", "command") != "command" or (moving and previous_inspector)
        if slot == TAB:
            self.tab_header(response)
        elif self.inspector:
            self.call("ui.set_right_panel", response, open=True, role="inspector")
        else:
            self.call("ui.set_right_panel", response, open=True)
        if moving:
            self.post(type="layout", slot=slot)
        else:
            self.refresh()

    def toggle(self, frame):
        state = frame.get("result") or {}
        panel = state.get("right_panel") or {}
        view = self.focus.get("view") or state.get("active_view")
        if self.slot == PANEL or (panel.get("open") and panel.get("plugin_id") == "file-preview"):
            self.call("ui.set_right_panel", open=False)
            self.slot = None
            self.awaiting_mount_ready = True
            self.release()
        elif view == "command" and any(
                t["plugin_id"] == "file-preview" for t in state.get("command_tabs", [])):
            self.show(TAB)
        else:
            self.tree_workspace_id = self.focus.get("workspace_id")
            self.show(PANEL, inspector=view != "command")

    def publish(self):
        tab = self.tabs.get(self.current, {})
        payload = dict(type="state", slot=self.slot or PANEL, root=str(self.tree_root) if self.tree_root else None,
                       hidden=self.hidden, treeWidth=self.tree_width, tabs=[dict(path=str(p), name=p.name, dirty="draft" in t,
                                                      workspace_id=t["workspace_id"])
                                                 for p, t in self.tabs.items()],
                       # 锚点只随本次打开下发，后续保存、刷新沿用页面选区。
                       document=self.document, anchor=tab.pop("anchor", None), draft=tab.get("draft"),
                       syncedSeq=tab.get("syncedSeq", 0))
        try:
            self.post(**payload)
        except FrameTooLarge:
            doc = self.document
            if not doc:
                raise
            if "source" not in doc:
                summary = {k: doc[k] for k in ("path", "name", "size", "revision", "extension")}
                summary.update(kind="binary", read_only=True, dump="", warning="内容超过消息上限，请用系统快速查看")
                payload["document"] = summary
                self.post(**payload)
                return
            # 派生字段可以丢弃，源码、草稿和保存基线必须保留。
            compact = {k: v for k, v in doc.items() if k not in ("pretty", "data", "rows", "headers", "cells")}
            compact.update(kind="text", warning=doc["warning"] if doc.get("conflict") else "文件较大，已关闭结构树预览")
            payload["document"] = compact
            try:
                self.post(**payload)
            except FrameTooLarge:
                # 大量转义字符可能使两份 512 KiB 文本合计超过帧上限。
                compact["source64"] = base64.b64encode(compact.pop("source").encode()).decode()
                if payload["draft"] is not None:
                    payload["draft64"] = base64.b64encode(payload.pop("draft").encode()).decode()
                self.post(**payload)

    def read_document(self, path):
        tab = self.tabs[path]
        if path.is_file():
            doc = preview(path, self.roots.get(tab["workspace_id"]),
                          self.settings.get("allow_edit", True), tab["revision"])
        else:
            doc = dict(kind="binary", name=path.name, path=str(path), size=0,
                       read_only=True, warning="文件已移除", dump="")
        current_digest = doc.get("digest")
        if "disk_digest" in tab and tab["disk_digest"] != current_digest:
            tab["revision"] += 1
            if "draft" in tab:
                tab["conflict"] = True
        tab.update(disk_digest=current_digest, read_only=doc["read_only"])
        if not tab.get("conflict"):
            tab.update(digest=current_digest, encoding=doc.get("encoding"))
        doc.update(revision=tab["revision"], conflict=tab.get("conflict", False))
        if doc["conflict"]:
            doc["warning"] = "文件已在外部变更，草稿已保留。请先复制草稿，再重新加载磁盘版本。"
        return doc

    def refresh(self, document=None):
        self.release()
        self.document = None
        if not self.ready:
            return
        if self.slot == TAB:
            self.tab_header()
        path = self.current
        if path:
            doc = document if document is not None else self.read_document(path)
            self.document = doc
            if "file_url" in doc and self.slot:
                self.grant(path)
                return
        self.publish()

    def select(self, path, workspace_id, anchor=None):
        self.current = path
        self.tree_workspace_id = workspace_id
        self.tabs.setdefault(path, dict(revision=1)).update(workspace_id=workspace_id, anchor=anchor)

    def message(self, m):
        action = m["type"]
        path = self.current
        if action == "ready":
            self.ready = True
            # 只有重挂载后的首次握手可接收提前签发的授权。再次握手时宿主可能已回收旧句柄。
            first_on_mount = self.awaiting_mount_ready
            self.awaiting_mount_ready = False
            if self.pending_hide or (first_on_mount and self.grant_pending):
                return
            if first_on_mount and self.document and self.document.get("file_url") in self.urls:
                self.publish()
            else:
                self.refresh()
        elif action == "tree.width":
            self.tree_width = max(128, min(480, int(m["width"])))
            if self.width_file:
                self.width_file.write_text(str(self.tree_width))
        elif action == "slot":
            self.show(m["slot"], moving=True)
        elif action == "browse":
            try:
                self.post(type="tree", id=m["id"], **browse(self.tree_root, m.get("directory", ""),
                                                          m.get("query", ""), self.hidden))
            except (OSError, ValueError, RuntimeError) as error:
                self.post(type="tree", id=m["id"], error=str(error))
        elif action == "hidden":
            self.hidden = not self.hidden
            self.post(type="hidden", hidden=self.hidden)
        elif action in ("open", "select", "close"):
            target = Path(m["path"])
            if action == "open":
                if not target.is_absolute() or not inside(self.tree_root, target) or not target.is_file():
                    raise ValueError("只能从目录树打开工作区内文件")
            elif target not in self.tabs:
                raise ValueError("标签已关闭")
            if action == "close":
                if "draft" in self.tabs[target] and not m.get("discard"):
                    raise ValueError("请先保存或确认丢弃草稿")
                del self.tabs[target]
                if target == path:
                    self.current = next(reversed(self.tabs), None)
                    self.tree_workspace_id = (self.tabs[self.current]["workspace_id"] if self.current
                                              else self.focus.get("workspace_id"))
            else:
                self.select(target, self.tree_workspace_id if action == "open" else self.tabs[target]["workspace_id"])
            self.refresh()
        elif action == "reload" and path and m["path"] == str(path):
            tab = self.tabs[path]
            tab.pop("draft", None)
            tab.pop("conflict", None)
            self.refresh()
        elif action == "draft.preview" and path and m["path"] == str(path):
            reply = dict(type="draft.preview", id=m["id"], path=str(path))
            try:
                self.post(**reply, document=parse_source(path, m["content"]))
            except FrameTooLarge:
                self.post(**reply, document=dict(kind="text", warning="文件较大，已关闭结构树预览"))
            except (ValueError, KeyError, TypeError, AttributeError, RecursionError) as error:
                self.post(**reply, document=dict(kind="text", warning=f"草稿解析失败 · {error}"))
        elif action in ("draft", "save"):
            target = Path(m["path"])
            tab = self.tabs[target]
            if action == "draft":
                if m["revision"] != tab["revision"]:
                    raise ValueError("版本已变更，请重新打开文件")
                seq = m.get("editSeq", tab.get("syncedSeq", 0))
                if seq < tab.get("syncedSeq", 0):
                    return
                tab["syncedSeq"] = seq
                if m["content"] is None:
                    tab.pop("draft", None)
                else:
                    tab["draft"] = m["content"]
                    if m.get("conflict"):
                        tab["conflict"] = True
                return
            reply = dict(type="save.result", path=str(target), savingSeq=m.get("savingSeq"),
                         baseRevision=m["revision"])
            try:
                if m["revision"] != tab["revision"] or tab.get("conflict"):
                    raise ValueError("文件版本已变更，请重新加载磁盘版本")
                # 非当前标签也可能收到保存消息，必须按最新工作区快照重新查找绑定目录。
                root = self.roots.get(tab["workspace_id"])
                if root is None or tab["read_only"] or not self.settings.get("allow_edit", True):
                    raise ValueError("当前文件只读")
                content = tab["draft"] = m["content"]
                if tab["encoding"] == "utf-8-sig":
                    content = "\ufeff" + content
                save(root, target, content, tab["digest"])
            except (ValueError, OSError) as error:
                # 先推进磁盘版本，让保存期间的后续输入能立即同步到冲突草稿。
                updated = None
                if m["revision"] == tab["revision"] and not tab.get("conflict"):
                    updated = self.read_document(target)
                self.post(**reply, ok=False, revision=tab["revision"], error=str(error),
                          conflict=tab.get("conflict", False))
                if target == path and updated is not None:
                    self.refresh(updated)
                return
            tab["revision"] += 1
            tab["syncedSeq"] = m.get("savingSeq", tab.get("syncedSeq", 0))
            tab["disk_digest"] = tab["digest"] = digest(content.encode())
            tab.pop("draft", None)
            self.post(**reply, ok=True, revision=tab["revision"])
            self.call("app.toast", tone="success", message=f"已保存 {target.name}")
            if target == path:
                self.refresh()
        elif path and m.get("path") == str(path):
            if action in ("quick_look", "open_path", "reveal_in_finder", "clipboard_write"):
                def feedback(reply):
                    if not reply.get("ok"):
                        self.notice("宿主不支持此操作，请尝试系统打开或 Finder 定位")
                params = {"text" if action == "clipboard_write" else "path": str(path)}
                self.call("app." + action, feedback, **params)
            elif action == "image":
                relative = Path(m["src"])
                try:
                    image = (path.parent / relative).resolve()
                    root = self.roots.get(self.tabs[path]["workspace_id"])
                    if not inside(root, path):
                        root = path.parent
                    if (self.document["kind"] in ("markdown", "notebook") and not relative.is_absolute()
                            and inside(root, image) and image.suffix.lower()[1:] in IMAGES and image.is_file()):
                        self.grant(image, m["id"])
                        return
                except (ValueError, OSError, RuntimeError):
                    pass
                self.post(type="image", id=m["id"], url=None)
            elif action == "member" and self.document["kind"] == "archive":
                self.post(type="member", path=str(path), **archive(path, m["member"]))
            elif action == "page" and self.document["kind"] == "sqlite":
                self.post(type="page", path=str(path), **database(path, m["table"], max(0, int(m["page"]))))

    def handle(self, frame):
        event = frame.get("event") or frame.get("method")
        p = frame.get("params", {})
        if not event:
            pending = self.callbacks.pop(frame.get("id"), None)
            if pending:
                pending[1](frame)
            elif isinstance(frame.get("result"), dict) and frame["result"].get("url"):
                self.call("webview.revoke_file_url", url=frame["result"]["url"])
            return
        if event == "ui.open_file":
            path = Path(p["path"])
            handled = path.is_absolute() and path.is_file()
            emit(dict(id=frame["id"], ok=True, result=dict(handled=handled)))
            if handled:
                # 仅旧宿主省略 context 时沿用焦点，显式空来源必须按只读单文件打开。
                context = p.get("context", self.focus) or {}
                self.select(path.resolve(), context.get("workspace_id"), parse_anchor(p.get("anchor")))
                self.tabs[self.current]["awaiting_focus"] = "context" not in p and not self.focus
                presentation = p.get("presentation")
                inspector = (presentation == "inspector"
                             or context.get("view", "command") != "command"
                             or self.focus.get("view", "command") != "command")
                if presentation == "tab":
                    slot = TAB
                elif inspector:
                    slot = PANEL
                else:
                    # 普通指挥台的 panel 是建议，已有槽位和用户设置优先。
                    slot = self.slot or self.settings.get("default_open_slot", PANEL)
                if self.slot == slot and self.visible_op_id == self.slot_op_id:
                    self.refresh()
                else:
                    self.show(slot, inspector=inspector)
        elif event == "app.focus_changed":
            self.apply_focus(p)
        elif event in ("host.init", "core.workspace_changed", "settings.updated"):
            if event == "host.init":
                if p.get("data_dir"):
                    self.width_file = Path(p["data_dir"]) / "tree-width"
                    if self.width_file.is_file():
                        width = self.width_file.read_text()
                        if width.isdecimal() and len(width) <= 3:
                            self.tree_width = int(width)
                self.call("app.get_focus_context", lambda reply: self.apply_focus(reply["result"], initial=True)
                          if reply.get("ok") and not self.focus else None)
            bound_id = self.tabs.get(self.current, {}).get("workspace_id")
            previous = self.tree_root, self.roots.get(bound_id)
            if "settings" in p:
                self.settings = p["settings"]
                self.hidden = self.settings.get("show_hidden", False)
            snapshot = p.get("snapshot", p)
            if "workspaces" in snapshot:
                self.roots = {w["id"]: Path(w["path"]).resolve() for w in snapshot["workspaces"]}
            if previous != (self.tree_root, self.roots.get(bound_id)) or "settings" in p:
                self.refresh()
        elif event == "ui.slot_state" and p["slot"] in (TAB, PANEL):
            if p["visible"]:
                if self.slot is not None and self.slot != p["slot"]:
                    return
                previous = self.pending_hide
                self.pending_hide = None
                confirmed = self.slot == p["slot"]
                self.slot = p["slot"]
                self.visible_op_id = self.slot_op_id
                self.moving = False
                if confirmed:
                    # show 已经发出布局或文件请求，授权回执可能尚未到达。
                    return
                if previous and previous[0] > monotonic() and previous[1] != self.slot and previous[2] is self.document:
                    self.awaiting_mount_ready = False
                    self.post(type="layout", slot=self.slot)
                else:
                    self.refresh()
            elif self.slot == p["slot"]:
                # 宿主切槽先发隐藏再发可见，期间保留文档、媒体和正在签发的 URL。
                self.awaiting_mount_ready = True
                self.pending_hide = (monotonic() + 0.2, self.slot, self.document)
                self.visible_op_id = None
                self.slot = None
        elif event == "ui.action" and p["action_id"] == "toggle_preview":
            self.slot_op_id += 1
            operation = self.slot_op_id
            self.call("app.get_state", lambda reply: self.toggle(reply) if operation == self.slot_op_id else None)
        elif event == "webview.message":
            self.message(p["payload"])
        elif event == "host.shutdown":
            self.release()
            return True


def run():
    plugin = Plugin()
    fd = sys.stdin.fileno()
    buffer = bytearray()
    while True:
        readable, _, _ = select.select([fd], [], [], plugin.timeout())
        if not readable:
            continue
        chunk = os.read(fd, 65536)
        if not chunk:
            return
        buffer.extend(chunk)
        if b"\n" not in chunk:
            continue
        lines = buffer.split(b"\n")
        buffer = lines.pop()
        for line in lines:
            try:
                if plugin.handle(json.loads(line)):
                    return
            except Exception as error:
                plugin.notice(str(error)[:500])


if __name__ == "__main__":
    run()
