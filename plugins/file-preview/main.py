from __future__ import annotations

from dataclasses import dataclass, field
import base64
import json
import os
import re
import select
from pathlib import Path
import sys
from time import monotonic
from urllib.parse import unquote

from containers import archive, database
from fs_tree import TEXT_LIMIT, browse, digest, inside, parse_anchor, recent_files, save
from previewers import IMAGES, dimensions, parse_source, preview

PANEL, TAB, POPOVER = "right_panel", "command_tab", "popover"


def file_size_label(size):
    if size < 1024:
        return f"{size} B"
    if size < 1048576:
        return f"{size / 1024:.1f} KiB"
    return f"{size / 1048576:.1f} MiB"


def file_kind_meta(path):
    suffix = path.suffix.lower().lstrip(".")
    label = (suffix or "FILE").upper()
    if suffix in ("md", "mdx", "txt", "docx", "pdf", "rtf"):
        return "file-text", label, "accent"
    if suffix in IMAGES or suffix in ("svg", "ico", "bmp"):
        return "image", label, "info"
    if suffix in ("zip", "tar", "gz", "tgz", "bz2", "xz", "7z"):
        return "archive", label, "warning"
    if suffix in ("csv", "tsv", "xlsx", "sqlite", "db"):
        return "layers", label, "info"
    if suffix in ("py", "rs", "js", "ts", "tsx", "jsx", "json", "jsonl", "toml", "yaml", "yml",
                  "html", "htm", "css", "sh", "go", "java", "c", "cpp", "h", "hpp", "swift", "sql"):
        return "file-diff", label, "accent"
    return "file-text", label, "muted"


def scope_for(context):
    view = context.get("view", "command")
    if view != "command":
        return "view:" + view
    session = context.get("session_id")
    return "command:" + session if session else "command_draft:" + (context.get("workspace_id") or "")


@dataclass
class Bucket:
    tabs: dict = field(default_factory=dict)
    path_watermarks: dict = field(default_factory=dict)
    card_page: int = 0
    current: Path | None = None
    tree_workspace_id: str | None = None

    def select(self, path, workspace_id, anchor=None):
        self.current = path
        self.tree_workspace_id = workspace_id
        if path not in self.tabs:
            watermark = self.path_watermarks.pop(path, -1)
            self.tabs[path] = dict(revision=1, saved_seq=watermark, syncedSeq=max(0, watermark))
        self.tabs[path].update(workspace_id=workspace_id, anchor=anchor)


@dataclass
class Sync:
    deadline: float
    scope: str
    op_id: int
    expected_scope: str
    panel_seq: int | None = None


@dataclass
class SlotIntent:
    op_id: int
    scope: str
    slot: str
    opening: bool
    inspector: bool
    path: Path | None
    header: bool = False
    moving: bool = False
    panel_only: bool = False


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
        self.focus_initialized = False
        self.session_workspaces = {}
        self.scopes = {}
        self.active_scope = "command_draft:"
        self.bucket = self.bucket_for(self.active_scope, None)
        self.last_command_scope = None
        self.command_tab_scope = self.pinned_tab_scope = None
        # slot 是页面请求的布局，visible_* 只记录宿主已确认的物理状态。
        self.slot = self.visible_slot = self.visible_scope = None
        self.visible_inspector = self.parked_panel = False
        self.slot_in_flight = self.desired_slot_intent = None
        self.pending_sync = {}
        self.state_seq = 0
        self.ready = False
        self.awaiting_mount_ready = False
        self.serial = 0
        self.callbacks = {}
        self.slot_op_id = 0
        self.visible_op_id = None
        self.pending_hide = None
        self.grant_pending = False
        self.image_urls = {}
        self.image_waiters = {}
        self.urls = set()
        self.generation = 0
        self.hidden = False
        self.document = None
        self.delivered = {}
        self.card_context = None
        self.mentioned = []
        self.modified = []
        self.card_hint = ""
        self.popover_visible = False
        self.surface_mode = None

    @property
    def tree_root(self):
        return self.roots.get(self.bucket.tree_workspace_id)

    def bucket_for(self, scope, workspace_id):
        bucket = self.scopes.pop(scope, None)
        if bucket is None:
            bucket = Bucket(tree_workspace_id=workspace_id)
        self.scopes[scope] = bucket
        return bucket

    def trim(self):
        # 保存是事件循环内的同步操作，执行期间不会进入淘汰逻辑。
        protected = {self.active_scope, self.visible_scope, self.command_tab_scope}
        protected.update(sync.scope for sync in self.pending_sync.values())
        for scope, bucket in list(self.scopes.items()):
            if len(self.scopes) <= 65:
                break
            if scope not in protected and not any("draft" in t for t in bucket.tabs.values()):
                self.evict(scope)

    def evict(self, scope):
        if self.scopes.pop(scope, None) is None:
            return
        self.post(type="scope.evict", scope=scope)
        if scope == self.active_scope:
            self.bucket = Bucket()
            self.collapse(scope)
            self.sync_popover()
        elif self.command_tab_scope == scope:
            self.queue_slot(TAB, False)

    def apply_focus(self, focus):
        previous = self.focus
        first = not self.focus_initialized
        self.focus_initialized = True
        self.focus = focus
        scope = scope_for(focus)
        workspace = focus.get("workspace_id")
        old = self.active_scope
        command = focus["view"] == "command"
        if first and old == "command_draft:":
            # 首次焦点前的空来源只补归属。只有旧宿主省略 context 时才补工作区。
            waiting = self.bucket.tabs.get(self.bucket.current, {}).get("awaiting_focus")
            for path, tab in self.bucket.tabs.items():
                if tab.pop("awaiting_focus", False):
                    tab["workspace_id"] = workspace
                    if path in self.delivered:
                        self.delivered[path] = (scope, workspace)
            if waiting or not self.bucket.current:
                self.bucket.tree_workspace_id = workspace
            if command or waiting or not self.bucket.current:
                self.scopes.pop(old)
                self.scopes[scope] = self.bucket
                self.active_scope = scope
                if self.visible_scope == old:
                    self.visible_scope = scope
                if self.command_tab_scope == old:
                    self.command_tab_scope = scope
                if self.slot:
                    self.refresh()
                else:
                    self.sync_popover()
                old = scope
        if command and self.pinned_tab_scope:
            # 放大引发的首次切入指挥台不改变文档归属。
            if previous.get("view") != "command" or scope_for(previous) == scope:
                return
            self.pinned_tab_scope = None
        changed_command = command and self.last_command_scope not in (None, scope)
        if command:
            self.last_command_scope = scope
        if scope == old:
            if (not command and previous.get("view") == focus["view"]
                    and previous.get("workspace_id") != workspace):
                self.bucket.tree_workspace_id = workspace
                self.sync_popover()
                if self.ready and self.slot:
                    self.post(type="workspace", root=str(self.tree_root) if self.tree_root else None)
            elif not first and previous.get("session_id") != focus.get("session_id"):
                self.sync_popover()
            return

        if not command:
            self.pinned_tab_scope = None
        self.active_scope = scope
        self.bucket = self.bucket_for(scope, workspace)
        if command and (changed_command or self.command_tab_scope not in (None, scope)
                        or (first and self.slot)):
            self.collapse(old)
        else:
            # 一级视图的持久面板由宿主停放，不能向停放中的面板发送关闭请求。
            panel_hidden = self.pending_hide and self.pending_hide[1] == PANEL
            if (previous.get("view") == "command" and not self.visible_inspector
                    and (self.visible_slot == PANEL or panel_hidden)):
                self.parked_panel = True
            if command:
                self.parked_panel = False
            self.slot_op_id += 1
            self.desired_slot_intent = None
            self.slot = None
            self.visible_slot = self.visible_scope = None
            self.release()
            self.document = None
        self.trim()
        self.sync_popover()

    def _display_path(self, path, workspace_id):
        root = self.roots.get(workspace_id)
        if root:
            try:
                return str(path.relative_to(root))
            except ValueError:
                pass
        return str(path)

    def _file_size(self, path):
        try:
            return file_size_label(path.stat().st_size)
        except OSError:
            return "不可用"

    def card_allowed(self, path):
        return ((self.tree_root and path.is_relative_to(self.tree_root))
                or self.delivered.get(path) == (self.active_scope, self.bucket.tree_workspace_id))

    def load_candidates(self):
        root = self.tree_root
        session = self.focus.get("session_id")
        context = (self.active_scope, self.bucket.tree_workspace_id, root, session, self.hidden)
        if self.card_context == context:
            return
        self.card_context = context
        self.bucket.card_page = 0
        self.modified = recent_files(root, self.hidden) if root else []
        self.mentioned = []
        self.card_hint = ""
        if not session or session not in self.session_workspaces or self.session_workspaces[session] != self.bucket.tree_workspace_id:
            return

        # 只读取 Tether 的近期事件，按新到旧聚合。重新打开或切换上下文后丢弃旧页。
        pages = 0
        deltas = []

        def received(reply):
            nonlocal pages
            if context is not self.card_context or self.bucket.current or not self.popover_visible:
                return
            if not reply.get("ok"):
                self.card_hint = "暂时无法读取会话文件，重新打开可重试"
                self.render_popover()
                return
            page = reply["result"]
            pages += 1
            more = page["events"] and page["has_older"] and pages < 4
            kinds = []
            for event in reversed(page["events"]):
                if event["session_id"] != session:
                    continue
                kind = event["kind"]
                if kind["type"] == "assistant_delta":
                    deltas.append(kind["text"])
                    continue
                if deltas:
                    kinds.append(dict(type="assistant_delta", text="".join(reversed(deltas))))
                    deltas.clear()
                kinds.append(kind)
            if deltas and not more:
                kinds.append(dict(type="assistant_delta", text="".join(reversed(deltas))))
            for kind in kinds:
                paths = list(kind.get("changed_files", []))
                for field in ("locations", "images", "content"):
                    paths.extend(item["path"] for item in kind.get(field, []) if item.get("path"))
                if kind["type"] in ("prompt", "assistant_delta", "completed", "tool_call"):
                    text = kind.get("text", kind.get("summary", ""))
                    for match in re.finditer(r"`([^`\n]+)`|\]\(([^)\n]+)\)|[^\s`'\",()<>\[\]，。、：；]+", text):
                        raw = match[1] or match[2] or match[0]
                        if "." in raw or "/" in raw or match[1] or match[2]:
                            paths.append(re.sub(r"(?:#L|:)\d+(?:[-:]L?\d+)?$", "", raw.rstrip(".")))
                for raw in paths[:64]:
                    if not raw or "://" in raw and not raw.startswith("file://"):
                        continue
                    path = Path(unquote(raw.removeprefix("file://")))
                    if not path.is_absolute():
                        if not root:
                            continue
                        path = root / path
                    try:
                        path = path.resolve()
                        if self.card_allowed(path) and path.is_file() and path not in self.mentioned:
                            self.mentioned.append(path)
                    except (OSError, RuntimeError, ValueError):
                        continue
                    if len(self.mentioned) >= 6:
                        break
                if len(self.mentioned) >= 6:
                    break
            if more and len(self.mentioned) < 6:
                self.call("core.list_session_events", received, session_id=session,
                          before_id=page["events"][0]["id"], limit=12)
            else:
                self.render_popover()

        self.call("core.list_session_events", received, session_id=session, limit=12)

    def build_popover_card(self):
        current = self.bucket.current
        others = [p for p in reversed(self.bucket.tabs) if p != current]
        modified = [path for path in self.modified if path not in self.mentioned]
        groups = [("近期已打开", others)]
        if not current and self.card_context:
            groups = [("当前会话提及文件", self.mentioned), ("工作区近期改动", modified)]
        pages = max(1, (max(len(paths) for _, paths in groups) + 2) // 3)
        page = self.bucket.card_page = max(0, min(self.bucket.card_page, pages - 1))

        def button(action, icon, label, disabled=False):
            return dict(kind="button", action_id=action, label=label, icon=icon, icon_only=True,
                        tone="ghost", size="xs", disabled=disabled, popover_trigger=True)

        def line(value, style="mono", tone="muted"):
            return dict(kind="text", value=value, style=style, tone=tone, truncate=True, max_lines=1,
                        node_style=dict(min_width=0, flex_grow=1))

        ceramic = dict(radius=14, elevation="card", bg="$surface.elevated", border_width=1,
                       border_color="$border.hairline", inner_highlight=True, padding=[8, 10])
        well = dict(ceramic, radius=10, width=30, height=30, padding=0)
        heading = [dict(kind="box", direction="row", align="center", justify="center", node_style=well,
                        children=[dict(kind="icon", name="file-text", size=15, tone="accent")]),
                   dict(kind="text", value="文件预览", style="strong", max_lines=1),
                   dict(kind="box", direction="row", node_style=dict(min_width=0, flex_grow=1),
                        children=[dict(kind="box", direction="row", node_style=dict(
                            radius=12, bg="$tint.soft", padding=[1, 6], min_width=0),
                            children=[line(self.tree_root.name if self.tree_root else "无工作区", "caption")])])]
        if pages > 1:
            heading.extend([button("card_prev", "arrow-left", "上一页", page == 0),
                            dict(kind="text", value=f"{page+1}/{pages}", style="caption"),
                            button("card_next", "arrow-right", "下一页", page == pages-1)])
        heading.append(button("card_close", "close", "关闭文件预览"))
        children = [dict(kind="row", wrap=False, key="fp-card-head", gap="xs", align="center", children=heading)]

        # 当前文件立体摘要卡
        if current and current in self.bucket.tabs:
            tab = self.bucket.tabs[current]
            icon_name, type_label, tone = file_kind_meta(current)
            try:
                size = current.stat().st_size if current.resolve() == current and self.card_allowed(current) else None
            except (OSError, RuntimeError):
                size = None
            size_text = file_size_label(size) if size is not None else "不可用"
            rel_path = self._display_path(current, tab.get("workspace_id"))
            meta = tab.get("meta", {})
            detail = ""
            source = tab.get("draft")
            if source is not None:
                detail = "{} 行".format(source.count("\n") + 1)
                source = source[:4096]
            elif meta.get("width"):
                detail = f'{meta["width"]} × {meta["height"]}'
            elif meta.get("pages"):
                detail = f'{meta["pages"]} 页'
            elif meta.get("lines") and not meta.get("truncated"):
                detail = f'{meta["lines"]} 行'

            # 摘要不调用完整预览器，尤其不打开数据库、解压 Office 或渲染 PDF。
            summary = meta.get("summary") if size_text != "不可用" else "文件已移除或无访问权限"
            if source is None and not summary:
                try:
                    with current.open("rb") as stream:
                        head = stream.read(4097)
                    if type_label.lower() in IMAGES - {"svg"}:
                        w, h = dimensions(head)
                        if w:
                            detail = f"{w} × {h}"
                        summary = f"图片 · {detail or type_label}"
                    elif type_label in ("PDF", "DB", "SQLITE", "SQLITE3"):
                        summary = f"{type_label} · {detail or size_text}"
                    elif b"\0" in head or meta.get("kind") == "binary":
                        summary = "非文本文件 · 可使用系统快速查看"
                    elif size > TEXT_LIMIT:
                        summary = "文件较大 · 仅预览前 512 KiB"
                    else:
                        source = head[:4096].decode("utf-8-sig", errors="replace")
                        if not detail and len(head) <= 4096:
                            detail = "{} 行".format(source.count("\n") + 1)
                except OSError:
                    summary = "文件不可用"
            rows = (source if source is not None else summary).splitlines()[:2]
            badges = [dict(kind="badge", label=type_label[:10], tone=tone),
                      dict(kind="badge", label=size_text, tone="muted")]
            if detail:
                badges.append(dict(kind="badge", label=detail, tone="muted"))
            if "draft" in tab:
                badges.append(dict(kind="badge", label="未保存", tone="warning", pulse=True))
            elif tab.get("read_only"):
                badges.append(dict(kind="badge", label="只读", tone="muted"))
            hero_children = [
                dict(kind="row", wrap=False, gap="sm", align="center", children=[
                    dict(kind="box", direction="row", align="center", justify="center",
                         node_style=dict(well, bg="$tint.soft", width=26, height=26, radius=8),
                         children=[dict(kind="icon", name=icon_name, tone=tone, size=14)]),
                    dict(kind="column", gap="none", node_style=dict(flex_grow=1, min_width=0),
                         children=[line(current.name, "strong", "neutral"), line(rel_path)])]),
                dict(kind="row", wrap=False, gap="xs", align="center", children=badges),
                dict(kind="box", direction="column", gap="none", key="fp-micro-preview",
                     node_style=dict(bg="$surface.soft", padding=[6, 9], radius=10),
                     children=[line(value[:120] or " ") for value in (rows or ["空文件"])]),
            ]
            children.append(dict(kind="box", key="fp-card-hero", direction="column", gap="xs",
                                 node_style=ceramic, children=hero_children))

        for title, paths in groups:
            visible = paths[page*3:page*3+3]
            if not visible:
                continue
            rows = [dict(kind="row", wrap=False, align="center", justify="between", children=[
                line(title, "caption"), dict(kind="badge", label=str(len(paths)), tone="muted")])]
            for path in visible:
                tab = self.bucket.tabs.get(path, {})
                icon, label, tone = file_kind_meta(path)
                rows.append(dict(kind="box", direction="row", align="center", gap="xs",
                                 action_id="card_select_file", popover_trigger=True, tooltip=str(path),
                                 payload=dict(path=str(path), scope=self.active_scope,
                                              workspace_id=self.bucket.tree_workspace_id,
                                              session_id=self.focus.get("session_id")),
                                 node_style=dict(padding=[4, 5], radius=8, hover=dict(bg="$tint.soft")),
                                 children=[dict(kind="icon", name=icon, tone=tone, size=13),
                                           line(path.name, "body", "neutral"),
                                           dict(kind="text", style="caption", max_lines=1,
                                                tone="warning" if "draft" in tab else "muted",
                                                value=f"● {label}" if "draft" in tab else self._file_size(path))]))
            children.append(dict(kind="box", key="fp-card-mentioned" if paths is self.mentioned else "fp-card-recent",
                                 direction="column", gap="none", node_style=ceramic, children=rows))
        if len(children) == 1:
            children.append(dict(kind="box", direction="column", gap="xs", node_style=ceramic,
                                 children=[line("暂无可预览文件" if self.tree_root else "未选择工作区", "strong", "neutral"),
                                           line("从会话或工作区目录选择文件，已移除和未授权的文件会隐藏", "caption")]))
        if self.card_hint and self.popover_visible:
            children.append(line(self.card_hint, "caption", "warning"))
        return dict(kind="column", key="file-preview-card-root", gap="sm", children=children)

    def render_popover(self):
        if self.bucket.current:
            self.card_context = None
        elif self.popover_visible:
            self.load_candidates()
        self.call("ui.render", slot=POPOVER, root=self.build_popover_card())

    def sync_popover(self):
        if self.popover_visible:
            self.render_popover()

    def collapse(self, old):
        self.slot_op_id += 1
        self.desired_slot_intent = None
        mounted = self.visible_scope == old or self.slot is not None or self.command_tab_scope == old
        self.pending_hide = None
        self.slot = None
        # 握手期间旧授权回执不能把旧文档发布到新桶。
        self.generation += 1
        self.document = None
        self.awaiting_mount_ready = True
        bucket = self.scopes.get(old)
        if self.ready and bucket and mounted and any(
                t.get("read_only") is False or "draft" in t for t in bucket.tabs.values()):
            sync_id = self.slot_op_id
            self.pending_sync[sync_id] = Sync(monotonic() + 2.5, old, self.slot_op_id, self.active_scope)
            self.post(type="sync_draft", id=sync_id, scope=old)
        else:
            self.finish_collapse()

    def finish_sync(self, sync_id, scope):
        sync = self.pending_sync.get(sync_id)
        if sync and sync.scope == scope:
            del self.pending_sync[sync_id]
            if sync.op_id == self.slot_op_id and sync.expected_scope == self.active_scope:
                if sync.panel_seq is None:
                    self.finish_collapse()
                elif (self.slot == self.visible_slot == PANEL and self.visible_op_id == sync.op_id
                      and self.state_seq == sync.panel_seq):
                    self.slot_op_id += 1
                    self.slot = None
                    self.awaiting_mount_ready = True
                    self.release()
                    self.document = None
                    self.queue_slot(PANEL, False, panel_only=True)
            self.trim()

    def finish_collapse(self):
        self.release()
        self.document = None
        command = self.focus.get("view") == "command"
        if (self.visible_slot == PANEL or (command and self.parked_panel) or
                (self.slot_in_flight and self.slot_in_flight.slot == PANEL and self.slot_in_flight.opening)):
            if command:
                self.parked_panel = False
            self.queue_slot(PANEL, False)
        elif command and self.command_tab_scope:
            self.queue_slot(TAB, False)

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
        deadlines = []
        if self.pending_hide:
            deadline, _, _, scope, operation = self.pending_hide
            if deadline <= now:
                self.pending_hide = None
                if operation == self.slot_op_id and scope == self.active_scope:
                    self.release()
            else:
                deadlines.append(deadline)
        for sync_id, sync in list(self.pending_sync.items()):
            if sync.deadline <= now:
                del self.pending_sync[sync_id]
                if sync.op_id == self.slot_op_id:
                    self.notice("草稿尚未确认，已取消收起")
            else:
                deadlines.append(sync.deadline)
        deadlines.extend(deadline for deadline, _ in self.callbacks.values())
        return max(0, min(deadlines) - monotonic()) if deadlines else None

    def post(self, **payload):
        if payload["type"] in ("state", "workspace", "layout"):
            self.state_seq += 1
            payload.update(scope=self.active_scope, stateSeq=self.state_seq, slot_op_id=self.slot_op_id)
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

    def queue_slot(self, slot, opening, inspector=False, header=False, moving=False, panel_only=False):
        self.desired_slot_intent = SlotIntent(self.slot_op_id, self.active_scope, slot, opening,
                                              inspector, self.bucket.current, header, moving, panel_only)
        self.drive_slot()

    def confirm_open(self, intent):
        # 物理挂载由宿主确认，旧请求也可能在草稿握手期间完成。
        self.visible_slot = intent.slot
        self.visible_scope = intent.scope if intent.op_id != self.slot_op_id else self.active_scope
        self.visible_op_id = intent.op_id
        self.visible_inspector = intent.inspector

    def drive_slot(self):
        intent = self.desired_slot_intent
        if not intent or self.slot_in_flight:
            return
        self.desired_slot_intent = None
        self.slot_in_flight = intent
        slot = intent.slot
        params = dict(open=intent.opening)
        if intent.opening and slot == TAB:
            params.update(focus=not intent.header, icon="file-text",
                          title=intent.path.name if intent.path else "文件预览",
                          badge=str(len(self.bucket.tabs)) if self.bucket.tabs else "")
            self.command_tab_scope = intent.scope
        elif intent.opening and intent.inspector:
            params["role"] = "inspector"

        def response(frame):
            self.slot_in_flight = None
            timeout = (frame.get("error") or {}).get("code") == "timeout"
            if timeout:
                self.visible_op_id = None
                self.visible_slot = self.visible_scope = None
                self.visible_inspector = False
            elif frame.get("ok") and not intent.header:
                if intent.opening:
                    self.confirm_open(intent)
                elif self.visible_slot == slot:
                    self.visible_slot = self.visible_scope = self.visible_op_id = None
                    self.visible_inspector = False
            if intent.op_id != self.slot_op_id:
                self.drive_slot()
                return
            if not intent.opening:
                if slot == TAB:
                    self.command_tab_scope = self.pinned_tab_scope = None
                if (slot == PANEL and not intent.panel_only and self.command_tab_scope
                        and self.focus.get("view") == "command"):
                    self.queue_slot(TAB, False)
            elif not intent.header:
                if frame.get("ok") or (not timeout and self.visible_op_id == intent.op_id):
                    foreign_tab = self.command_tab_scope not in (None, self.active_scope)
                    if slot == PANEL and frame.get("ok") and (self.pinned_tab_scope or
                            (foreign_tab and self.focus.get("view") == "command")):
                        # 必须先让宿主取走返回视图，再删除后台标签。
                        self.queue_slot(TAB, False)
                else:
                    self.desired_slot_intent = None
                    if slot == TAB:
                        self.command_tab_scope = self.pinned_tab_scope = None
                    self.slot = self.visible_slot if intent.moving else None
                    if self.slot:
                        self.post(type="layout", slot=self.slot)
                        self.notice("无法切换文件预览位置，已恢复原布局")
                    else:
                        self.awaiting_mount_ready = True
                        self.release()
                        self.call("app.toast", tone="warning", message="当前宿主无法打开文件预览槽位")
                        if intent.path:
                            self.call("app.reveal_in_finder", path=str(intent.path))
            self.drive_slot()

        self.call("ui.set_" + slot, response, **params)

    def show(self, slot, moving=False, inspector=False):
        if slot not in (PANEL, TAB):
            raise ValueError("未知槽位")
        self.slot_op_id += 1
        self.pending_hide = None
        self.slot = slot
        if slot == TAB and self.active_scope.startswith("view:plugin:"):
            self.pinned_tab_scope = self.active_scope
        inspector = inspector or self.active_scope.startswith("view:") or (moving and self.visible_inspector)
        self.queue_slot(slot, True, inspector, moving=moving)
        if moving:
            self.post(type="layout", slot=slot)
        else:
            self.refresh(update_header=False)

    def publish(self):
        tab = self.bucket.tabs.get(self.bucket.current, {})
        payload = dict(type="state", slot=self.slot or PANEL, root=str(self.tree_root) if self.tree_root else None,
                       hidden=self.hidden, treeWidth=self.tree_width, tabs=[dict(path=str(p), name=p.name, dirty="draft" in t,
                                                      workspace_id=t["workspace_id"])
                                                 for p, t in self.bucket.tabs.items()],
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

    def read_document(self, path, tab):
        if path.is_file():
            doc = preview(path, self.roots.get(tab["workspace_id"]),
                          self.settings.get("allow_edit", True), tab["revision"])
        else:
            doc = dict(kind="binary", name=path.name, path=str(path), size=0,
                       read_only=True, warning="文件已移除", dump="")
        current_digest = doc.get("digest")
        if "disk_digest" in tab and tab["disk_digest"] != current_digest:
            tab["revision"] += 1
            tab["external_revision"] = tab["revision"]
            if "draft" in tab:
                tab["conflict"] = True
        tab.update(disk_digest=current_digest, read_only=doc["read_only"])
        tab["meta"] = {k: doc[k] for k in ("kind", "width", "height", "lines", "truncated") if k in doc}
        if doc["kind"] == "sqlite":
            tables = doc["tables"]
            tab["meta"]["summary"] = f"SQLite · {len(tables)} 张表\n" + " / ".join(t["name"] for t in tables[:4])
        if not tab.get("conflict"):
            tab.update(digest=current_digest, encoding=doc.get("encoding"))
        doc.update(revision=tab["revision"], conflict=tab.get("conflict", False))
        if doc["conflict"]:
            doc["warning"] = "文件已在外部变更，草稿已保留。请先复制草稿，再重新加载磁盘版本。"
        return doc

    def refresh(self, document=None, update_header=True):
        self.release()
        self.document = None
        self.sync_popover()
        if not self.ready or not self.slot:
            return
        if self.slot == TAB and update_header and not (
                self.desired_slot_intent and not self.desired_slot_intent.header):
            self.queue_slot(TAB, True, header=True)
        path = self.bucket.current
        if path:
            doc = document if document is not None else self.read_document(path, self.bucket.tabs[path])
            self.document = doc
            if "file_url" in doc:
                self.grant(path)
                return
        self.publish()

    def message(self, m):
        action = m["type"]
        path = self.bucket.current
        if (action not in ("ready", "draft", "save", "sync_draft.ack")
                and m.get("scope", self.active_scope) != self.active_scope):
            return
        if action == "ready":
            self.ready = True
            # 只有重挂载后的首次握手可接收提前签发的授权。再次握手时宿主可能已回收旧句柄。
            first_on_mount = self.awaiting_mount_ready
            self.awaiting_mount_ready = False
            if not self.slot or self.pending_hide or (first_on_mount and self.grant_pending):
                return
            if first_on_mount and self.document and self.document.get("file_url") in self.urls:
                self.publish()
            else:
                self.refresh()
        elif action == "tree.width":
            self.tree_width = max(128, min(480, int(m["width"])))
            if self.width_file:
                self.width_file.write_text(str(self.tree_width))
        elif action == "close_panel":
            if (m.get("scope") == self.active_scope == self.visible_scope
                    and m.get("slot") == self.slot == self.visible_slot == PANEL
                    and m.get("stateSeq") == self.state_seq
                    and m.get("slot_op_id") == self.slot_op_id == self.visible_op_id):
                # 面板仍可交互，等待期间切槽或换文件会使本次关闭失效。
                sync_id = -(self.serial + 1)
                self.pending_sync[sync_id] = Sync(monotonic() + 2.5, self.active_scope, self.slot_op_id,
                                                  self.active_scope, self.state_seq)
                self.post(type="sync_draft", id=sync_id, scope=self.active_scope)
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
            elif target not in self.bucket.tabs:
                raise ValueError("标签已关闭")
            if action == "close":
                if "draft" in self.bucket.tabs[target] and not m.get("discard"):
                    raise ValueError("请先保存或确认丢弃草稿")
                tab = self.bucket.tabs.pop(target)
                watermark = max(tab["saved_seq"], tab["syncedSeq"], m.get("editSeq", 0))
                if watermark:
                    self.bucket.path_watermarks[target] = watermark
                if target == path:
                    self.bucket.current = next(reversed(self.bucket.tabs), None)
                    self.bucket.tree_workspace_id = (self.bucket.tabs[self.bucket.current]["workspace_id"]
                                                     if self.bucket.current else self.focus.get("workspace_id"))
            else:
                workspace = self.bucket.tree_workspace_id if action == "open" else self.bucket.tabs[target]["workspace_id"]
                self.bucket.select(target, workspace)
            self.refresh()
        elif action == "reload" and path and m["path"] == str(path):
            tab = self.bucket.tabs[path]
            tab["syncedSeq"] = max(tab.get("syncedSeq", 0), m.get("editSeq", 0))
            tab["saved_seq"] = max(tab.get("saved_seq", -1), tab["syncedSeq"])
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
        elif action in ("draft", "sync_draft.ack", "save"):
            scope = m.get("scope")
            bucket = self.scopes.get(scope)
            if action != "save":
                entries = m["entries"] if action == "sync_draft.ack" else [m]
                current_changed = False
                for entry in entries:
                    target = Path(entry["path"])
                    tab = bucket.tabs.get(target) if bucket else None
                    if not tab:
                        continue
                    seq = entry.get("editSeq", tab.get("syncedSeq", 0) + 1)
                    if seq <= tab.get("saved_seq", -1) or seq < tab.get("syncedSeq", 0):
                        continue
                    before = tab.get("draft"), tab.get("conflict", False)
                    tab["syncedSeq"] = seq
                    if entry["content"] is None:
                        tab["saved_seq"] = seq
                        tab.pop("draft", None)
                        tab.pop("conflict", None)
                    else:
                        tab["draft"] = entry["content"]
                        if entry.get("conflict") or entry["revision"] < tab.get("external_revision", 0):
                            tab["conflict"] = True
                    if target == path and before != (tab.get("draft"), tab.get("conflict", False)):
                        current_changed = True
                if current_changed and scope == self.active_scope:
                    self.sync_popover()
                if action == "sync_draft.ack":
                    if m.get("deactivating"):
                        accepted = bucket is not None and all(
                            Path(e["path"]) in bucket.tabs and
                            bucket.tabs[Path(e["path"])].get("syncedSeq", -1) >= e["editSeq"]
                            for e in entries)
                        self.post(type="sync_draft.done", scope=scope, id=m["id"], ok=accepted)
                        return
                    self.finish_sync(m["id"], scope)
                    if (current_changed and scope == self.active_scope == self.visible_scope
                            and self.ready and self.slot and self.visible_slot):
                        self.refresh(update_header=False)
                return

            target = Path(m["path"])
            tab = bucket.tabs.get(target) if bucket else None
            reply = dict(type="save.result", scope=scope, path=str(target), savingSeq=m.get("savingSeq"),
                         baseRevision=m["revision"])
            if not tab:
                self.post(**reply, ok=False, revision=m["revision"], error="标签已关闭")
                return
            seq = m.get("savingSeq", tab.get("syncedSeq", 0))
            active = scope == self.active_scope and target == bucket.current
            try:
                if m["revision"] != tab["revision"] or tab.get("conflict"):
                    raise ValueError("文件版本已变更，请重新加载磁盘版本")
                root = self.roots.get(tab["workspace_id"])
                if root is None or tab.get("read_only", True) or not self.settings.get("allow_edit", True):
                    raise ValueError("当前文件只读")
                content = m["content"]
                if tab["encoding"] == "utf-8-sig":
                    content = "\ufeff" + content
                save(root, target, content, tab["digest"])
            except (ValueError, OSError) as error:
                if seq >= tab.get("syncedSeq", 0) and seq > tab.get("saved_seq", -1):
                    tab.update(draft=m["content"], syncedSeq=seq)
                    if m["revision"] < tab.get("external_revision", 0):
                        tab["conflict"] = True
                updated = None
                if m["revision"] == tab["revision"] and not tab.get("conflict"):
                    updated = self.read_document(target, tab)
                self.post(**reply, ok=False, revision=tab["revision"], error=str(error),
                          conflict=tab.get("conflict", False))
                if active and updated is not None:
                    self.refresh(updated)
                return
            tab["revision"] += 1
            tab["saved_seq"] = max(seq, tab.get("saved_seq", -1))
            tab["syncedSeq"] = max(seq, tab.get("syncedSeq", 0))
            tab["disk_digest"] = tab["digest"] = digest(content.encode())
            if tab["syncedSeq"] <= seq:
                tab.pop("draft", None)
            self.post(**reply, ok=True, revision=tab["revision"])
            self.call("app.toast", tone="success", message=f"已保存 {target.name}")
            if active:
                self.refresh()
        elif path and m.get("path") == str(path):
            if action == "pdf.pages":
                self.bucket.tabs[path]["meta"]["pages"] = m["pages"]
            elif action in ("quick_look", "open_path", "reveal_in_finder", "clipboard_write"):
                def feedback(reply):
                    if not reply.get("ok"):
                        self.notice("宿主不支持此操作，请尝试系统打开或 Finder 定位")
                params = {"text" if action == "clipboard_write" else "path": str(path)}
                self.call("app." + action, feedback, **params)
            elif action == "image":
                relative = Path(m["src"])
                try:
                    image = (path.parent / relative).resolve()
                    root = self.roots.get(self.bucket.tabs[path]["workspace_id"])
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
                view = context.get("view", "command")
                workspace = context.get("workspace_id")
                session = context.get("session_id")
                scope = scope_for(context)
                if self.focus_initialized and view == "command":
                    if session and session not in self.session_workspaces:
                        return
                    if not session and workspace and workspace not in self.roots:
                        return
                    if not session and workspace is None and self.focus.get("view") == view:
                        scope = scope_for(self.focus)
                        if scope not in self.scopes:
                            return
                bucket = self.bucket_for(scope, workspace)
                path = path.resolve()
                self.delivered.pop(path, None)
                self.delivered[path] = (scope, workspace)
                if len(self.delivered) > 256:
                    self.delivered.pop(next(iter(self.delivered)))
                bucket.select(path, workspace, parse_anchor(p.get("anchor")))
                bucket.tabs[bucket.current]["awaiting_focus"] = "context" not in p and not self.focus_initialized
                if self.focus_initialized and (view != self.focus["view"] or scope != self.active_scope):
                    self.trim()
                    return
                self.active_scope, self.bucket = scope, bucket
                self.trim()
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
                self.sync_popover()
        elif event == "app.focus_changed":
            self.apply_focus(p)
        elif event == "core.session_updated":
            session = p["session"]
            self.session_workspaces[session["id"]] = session["workspace_id"]
        elif event == "core.session_deleted":
            self.session_workspaces.pop(p["session_id"], None)
            self.evict("command:" + p["session_id"])
        elif event in ("host.init", "core.workspace_changed", "settings.updated"):
            if event == "host.init":
                if p.get("data_dir"):
                    self.width_file = Path(p["data_dir"]) / "tree-width"
                    if self.width_file.is_file():
                        width = self.width_file.read_text()
                        if width.isdecimal() and len(width) <= 3:
                            self.tree_width = int(width)
                self.call("app.get_focus_context", lambda reply: self.apply_focus(reply["result"])
                          if reply.get("ok") and not self.focus_initialized else None)
            bound_id = self.bucket.tabs.get(self.bucket.current, {}).get("workspace_id")
            previous = self.tree_root, self.roots.get(bound_id)
            if "settings" in p:
                self.settings = p["settings"]
                self.hidden = self.settings.get("show_hidden", False)
            snapshot = p.get("snapshot", p)
            if event == "host.init":
                self.session_workspaces = {s["id"]: s["workspace_id"] for s in snapshot.get("sessions", [])}
            if "workspaces" in snapshot:
                old_roots = self.roots
                self.roots = {w["id"]: Path(w["path"]).resolve() for w in snapshot["workspaces"]}
                removed = old_roots.keys() - self.roots.keys()
                for workspace in removed:
                    self.evict("command_draft:" + workspace)
                for session, workspace in list(self.session_workspaces.items()):
                    if workspace in removed:
                        del self.session_workspaces[session]
                        self.evict("command:" + session)
            if previous != (self.tree_root, self.roots.get(bound_id)) or "settings" in p:
                self.refresh()
        elif event == "ui.surface_changed":
            entry_id = p.get("entry_id")
            mode = p.get("mode")
            visible = bool(p.get("visible"))
            if entry_id == "toggle_preview":
                if mode == "card":
                    self.popover_visible = visible
                    if visible:
                        self.surface_mode = "card"
                        self.render_popover()
                    else:
                        self.card_context = None
                        if self.surface_mode == "card":
                            self.surface_mode = None
                elif mode in ("panel", "tab"):
                    if visible:
                        self.surface_mode = mode
                    elif self.surface_mode == mode:
                        self.surface_mode = None
        elif event == "ui.slot_state" and p["slot"] == POPOVER:
            self.popover_visible = bool(p.get("visible"))
            if self.popover_visible:
                self.render_popover()
            else:
                self.card_context = None
        elif event == "ui.slot_state" and p["slot"] in (TAB, PANEL):
            slot = p["slot"]
            flight = self.slot_in_flight
            if flight and flight.slot == slot and flight.op_id != self.slot_op_id:
                if p["visible"] and flight.opening:
                    self.confirm_open(flight)
                # 旧通知只用于收起时对账，不改变新会话的布局或文档。
                return
            if p["visible"]:
                if self.slot is not None and self.slot != slot:
                    return
                sync = self.pending_sync.get(self.slot_op_id)
                if sync:
                    self.visible_slot, self.visible_scope = slot, sync.scope
                    if slot == TAB:
                        self.command_tab_scope = sync.scope
                    return
                if self.slot is None and (self.desired_slot_intent or flight):
                    return
                previous = self.pending_hide
                self.pending_hide = None
                confirmed = self.slot == slot
                self.slot = self.visible_slot = slot
                self.visible_scope = self.active_scope
                self.visible_op_id = self.slot_op_id
                if slot == TAB:
                    self.command_tab_scope = self.active_scope
                if self.slot_in_flight and not self.slot_in_flight.header:
                    self.visible_inspector = self.slot_in_flight.inspector
                if confirmed:
                    return
                migrating = (previous and previous[0] > monotonic() and previous[1] != slot
                             and previous[2] is self.document and previous[3:] == (self.active_scope, self.slot_op_id))
                self.slot_op_id += 1
                self.visible_op_id = self.slot_op_id
                if migrating:
                    self.awaiting_mount_ready = False
                    self.post(type="layout", slot=slot)
                else:
                    self.refresh()
            elif self.slot == slot:
                if (self.slot_in_flight and self.slot_in_flight.opening and not self.slot_in_flight.header
                        and self.visible_op_id != self.slot_op_id):
                    # 关闭回执先于隐藏通知时，新打开请求还没有可见确认。
                    return
                if slot == TAB and self.pinned_tab_scope and self.focus.get("view") == "command":
                    self.pinned_tab_scope = None
                    self.apply_focus(self.focus)
                    return
                # 宿主切槽先发隐藏再发可见，期间保留文档、媒体和正在签发的 URL。
                self.awaiting_mount_ready = True
                self.pending_hide = (monotonic() + 0.2, slot, self.document, self.active_scope, self.slot_op_id)
                self.visible_op_id = None
                self.slot = self.visible_slot = self.visible_scope = None
        elif event == "ui.action" and p["action_id"] == "toggle_preview":
            # 顶栏、宽窗自动展开与拉手迁移都由宿主选择形态，挂载通知负责 WebView。
            slot = p.get("slot")
            if slot == POPOVER or (slot is None and p.get("source") in (None, "header_action", "status_item")
                                   and self.surface_mode not in ("panel", "tab")):
                self.render_popover()
        elif event == "ui.action" and p["action_id"] == "card_close":
            self.call("ui.set_popover", open=False)
        elif event == "ui.action" and p["action_id"] in ("card_prev", "card_next"):
            self.bucket.card_page += 1 if p["action_id"] == "card_next" else -1
            self.render_popover()
        elif event == "ui.action" and p["action_id"] == "card_select_file":
            payload = p.get("payload") or {}
            target = Path(payload.get("path") or "")
            workspace = self.bucket.tree_workspace_id
            known = target in self.bucket.tabs or (not self.bucket.current and self.card_context
                                                    and (target in self.modified or target in self.mentioned))
            self.card_hint = "文件不在当前会话的授权范围内"
            if (known and payload.get("scope") == self.active_scope and payload.get("workspace_id") == workspace
                    and payload.get("session_id") == self.focus.get("session_id") and self.card_allowed(target)):
                try:
                    if target.resolve() != target:
                        self.card_hint = "文件路径已变化，请重新打开浮卡"
                    elif not target.is_file():
                        self.card_hint = "文件已移除，请选择其他文件"
                    elif not os.access(target, os.R_OK):
                        self.card_hint = "没有读取此文件的权限"
                    else:
                        self.card_hint = ""
                        self.bucket.select(target, workspace)
                        self.bucket.card_page = 0
                        self.refresh()
                        return
                except (OSError, RuntimeError):
                    self.card_hint = "无法读取文件，请检查权限"
            self.sync_popover()
        elif event == "webview.message":
            self.message(p["payload"])
        elif event == "host.shutdown":
            self.popover_visible = False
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
