"""仅消费结构化会话记录。消息正文和工具摘要不提供文件权限。"""
from __future__ import annotations

from dataclasses import dataclass, field
from pathlib import Path

from fs_tree import inside


@dataclass
class SessionOutputs:
    latest: str | None = None
    loading: bool = False
    stale: bool = True
    # 候选文件来自实际工具调用；Git 状态稍后可能变化，保留已确认的创建记录。
    files: dict = field(default_factory=dict)
    images: set = field(default_factory=set)
    created: set = field(default_factory=set)

    def scan(self, session, root, call, done):
        if self.loading or not self.stale:
            return
        self.loading, self.stale = True, False
        head = None

        def received(reply):
            nonlocal head
            if not reply.get("ok"):
                self.loading, self.stale = False, True
                done(reply["error"].get("message", "读取会话产出失败"))
                return
            page = reply["result"]
            events = page["events"]
            if events and not head:
                head = events[-1]["id"]
            for event in reversed(events):
                if event["id"] == self.latest:
                    break
                if event["session_id"] != session:
                    continue
                kind = event["kind"]
                stamp = event.get("timestamp_ms", 0)
                if kind["type"] == "prompt":
                    for image in kind.get("images", []):
                        path = Path(image["path"])
                        if path.is_absolute():
                            self.images.add(path)
                            self.files[path] = max(self.files.get(path, 0), stamp)
                if not root or kind["type"] != "tool_call" or kind.get("ok") is False:
                    continue
                writes = kind.get("kind") == "edit" or any(
                    op in kind.get("tool_name", "").lower() for op in ("write", "create", "patch", "edit"))
                targets = {loc["path"]: False for loc in kind.get("locations", []) if writes and loc.get("path")}
                for diff in kind.get("content", []):
                    if diff.get("type") == "diff" and diff.get("path"):
                        targets[diff["path"]] = diff.get("old_text") == "" and diff.get("new_text") is not None
                for raw, created in targets.items():
                    path = root / raw
                    if ".." in path.parts or not path.is_relative_to(root):
                        continue
                    if created:
                        self.created.add(path)
                    self.files[path] = max(self.files.get(path, 0), stamp)
            else:
                if events and page.get("has_older"):
                    call("core.list_session_events", received, session_id=session, before_id=events[0]["id"], limit=12)
                    return
            self.latest = head or self.latest
            self.loading = False
            done("")
            if self.stale:
                self.scan(session, root, call, done)

        call("core.list_session_events", received, session_id=session, limit=12)


def collect(scope, sessions, root, changes):
    artifacts = dict.fromkeys(Path(p) for p in scope.get("artifact_paths", []))
    ordered = {}
    for session in sessions:
        for path, stamp in session.files.items():
            if path in session.images:
                pass
            elif not inside(root, path):
                continue
            elif path in changes and changes[path][1].status in ("?", "A"):
                session.created.add(path)
            elif path not in session.created:
                continue
            ordered[path] = max(stamp, ordered.get(path, 0))
    artifacts.update(dict.fromkeys(sorted(ordered, key=ordered.get, reverse=True)))
    result = {}
    for path in artifacts:
        try:
            if not path.is_absolute() or path.resolve() != path or not path.is_file():
                continue
            result[path] = path.stat().st_size
        except (OSError, RuntimeError, ValueError):
            continue
    return result
