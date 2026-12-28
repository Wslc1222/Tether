from __future__ import annotations

import hashlib
import os
from pathlib import Path
import re
import stat
import tempfile

IGNORE = {".git", "node_modules", "target", ".venv", "__pycache__", "dist", ".next", ".tether-local"}
TEXT_LIMIT = 512 * 1024


def natural(name):
    return [int(x) if x.isdecimal() else x.casefold() for x in re.split(r"(\d+)", name)]


def parse_anchor(value):
    hit = re.fullmatch(r"#?L?(\d{1,9})(?:[C:](\d{1,9}))?(?:-L?(\d{1,9}))?", value or "", re.I)
    if not hit:
        return None
    line, column, end = map(int, hit.groups("1"))
    return dict(line=max(line, 1), column=max(column, 1), end=max(1, line, end))


def inside(root: Path | None, path: Path):
    return root is not None and path.resolve().is_relative_to(root)


def browse(root, directory="", query="", hidden=False):
    if not root:
        raise ValueError("请选择工作区")
    base = (root / directory).resolve()
    if not inside(root, base):
        raise ValueError("目录越界")
    stack = [base]
    items = []
    budget = 20000 if query else 4000
    limit = 200 if query else 800
    needle = query[:128].casefold()
    while stack:
        folder = stack.pop()
        try:
            with os.scandir(folder) as files:
                for entry in files:
                    budget -= 1
                    if budget < 0:
                        return dict(items=sorted(items, key=lambda x: (not x["dir"], natural(x["name"]))),
                                    truncated=True)
                    name = entry.name
                    if name in IGNORE or (name.startswith(".") and not hidden) or entry.is_symlink():
                        continue
                    is_dir = entry.is_dir()
                    if query and is_dir:
                        stack.append(Path(entry.path))
                        continue
                    if not is_dir and not entry.is_file():
                        continue
                    chars = iter(name.casefold())
                    if all(c in chars for c in needle):
                        items.append(dict(name=name, path=entry.path, dir=is_dir))
                        if len(items) >= limit:
                            break
        except OSError:
            if folder == base:
                raise
        if len(items) >= limit:
            break
    items.sort(key=lambda x: (not x["dir"], natural(x["name"])))
    return dict(items=items, truncated=len(items) >= limit)


def digest(data):
    return hashlib.sha256(data).hexdigest()


def save(root, path, content, expected):
    if not inside(root, path) or path.is_symlink() or not path.is_file():
        raise ValueError("只能保存当前工作区内的普通文件")
    data = content.encode("utf-8")
    if len(data) > TEXT_LIMIT or b"\0" in data:
        raise ValueError("仅支持 512 KiB 以内的文本")
    with path.open("rb") as source:
        original = source.read(TEXT_LIMIT + 1)
        mode = stat.S_IMODE(os.fstat(source.fileno()).st_mode)
    if digest(original) != expected:
        raise ValueError("文件已在外部变更，请保留草稿并重新打开文件")
    with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as tmp:
        try:
            tmp.write(data)
            tmp.flush()
            os.fchmod(tmp.fileno(), mode)
            tmp.close()
            os.replace(tmp.name, path)
        finally:
            Path(tmp.name).unlink(missing_ok=True)


def recent_files(root, hidden):
    # 与目录搜索共用排除规则。限制扫描量，浮卡与草稿同步共用事件循环。
    stack = [root]
    modified = []
    budget = 4000
    while stack and budget:
        folder = stack.pop()
        try:
            with os.scandir(folder) as entries:
                for entry in entries:
                    if not budget:
                        break
                    budget -= 1
                    if entry.name in IGNORE or (not hidden and entry.name.startswith(".")) or entry.is_symlink():
                        continue
                    if entry.is_dir():
                        stack.append(entry.path)
                    elif entry.is_file():
                        modified.append((entry.stat().st_mtime_ns, Path(entry.path)))
        except OSError:
            continue
    return [path for _, path in sorted(modified, reverse=True)[:12]]
