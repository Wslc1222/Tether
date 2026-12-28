from __future__ import annotations

import difflib
import os
import stat
import subprocess
import tempfile
from dataclasses import dataclass
from hashlib import sha256
from pathlib import Path

MAX_PREVIEW_BYTES = 512 * 1024
MAX_PEEK_LINES = 4
MAX_PEEK_LINE_CHARS = 72


@dataclass(frozen=True)
class Change:
    path: str
    status: str
    additions: int
    deletions: int
    old_path: str = ""
    lines_omitted: bool = False


@dataclass(frozen=True)
class Preview:
    path: str
    original: str = ""
    modified: str = ""
    warning: str = ""
    read_only: bool = False
    disk_sha256: str | None = None


@dataclass(frozen=True)
class MicroDiff:
    lines: tuple[tuple[str, str], ...] = ()
    note: str = ""


def _truncate_peek_line(line: str, max_chars: int = MAX_PEEK_LINE_CHARS) -> str:
    cleaned = line.rstrip("\r\n").replace("\t", "  ")
    if len(cleaned) <= max_chars:
        return cleaned
    return f"{cleaned[:max_chars - 1]}…"


def git(directory: Path, *args: str, optional: bool = False) -> bytes:
    result = subprocess.run(
        ["git", "--no-optional-locks", "--literal-pathspecs", *args], cwd=directory,
        stdout=subprocess.PIPE, stderr=subprocess.PIPE, stdin=subprocess.DEVNULL,
    )
    if result.returncode:
        if optional:
            return b""
        raise OSError(result.stderr.decode(errors="replace").strip() or "Git 读取失败")
    return result.stdout


def checked_path(workspace: Path, path: str) -> Path:
    relative = Path(path)
    if not path or relative.is_absolute() or ".." in relative.parts:
        raise ValueError("无效的工作区相对路径")
    root = workspace.resolve()
    target = root / relative
    if target.is_symlink() or not Path(os.path.realpath(target)).is_relative_to(root):
        raise ValueError("无法编辑符号链接或工作区外的文件")
    return target


def save(workspace: Path, path: str, content: str, *, disk_sha256: str | None,
         overwrite: bool = False) -> str | None:
    """返回写入字节的摘要，磁盘基准冲突时返回 None。"""
    target = checked_path(workspace, path)
    mode = None
    if target.exists():
        if not target.is_file():
            raise ValueError("目标不是普通文件")
        mode = stat.S_IMODE(target.stat().st_mode)
        if not overwrite:
            digest = sha256()
            with target.open("rb") as stream:
                while chunk := stream.read(65536):
                    digest.update(chunk)
            if digest.hexdigest() != disk_sha256:
                return None
    elif not overwrite:
        return None
    data = content.encode("utf-8")
    temp = tempfile.NamedTemporaryFile(dir=target.parent, delete=False)
    name = Path(temp.name)
    try:
        with temp:
            temp.write(data)
        if mode is not None:
            name.chmod(mode)
        os.replace(name, target)
        return sha256(data).hexdigest()
    finally:
        name.unlink(missing_ok=True)


def new_lines(workspace: Path, path: str) -> int | None:
    # 未跟踪文件和没有 HEAD 时的新增文件不在 git diff HEAD 内。
    try:
        target = checked_path(workspace, path)
        if not target.is_file():
            return 0
        if target.stat().st_size > MAX_PREVIEW_BYTES:
            return None
        data = target.read_bytes()
        if not data or b"\0" in data:
            return 0
        return data.count(b"\n") + int(not data.endswith(b"\n"))
    except (OSError, ValueError):
        return 0


class Repository:
    def __init__(self, workspace: Path, root: Path):
        self.workspace = workspace
        self.root = root
        self.prefix = workspace.relative_to(root)
        head = git(root, "rev-parse", "--abbrev-ref", "HEAD", optional=True)
        self.has_head = bool(head)
        self.branch = head.decode().strip() or "尚无提交"

    @classmethod
    def discover(cls, workspace: Path) -> Repository | None:
        workspace = workspace.resolve()
        if not workspace.is_dir():
            return None
        root = git(workspace, "rev-parse", "--show-toplevel", optional=True)
        return cls(workspace, Path(root.decode().rstrip("\n"))) if root else None

    def changes(self) -> list[Change]:
        status = git(self.root, "status", "--porcelain=v1", "-z", "-uall",
                     "--find-renames", "--", str(self.prefix))
        counts = {}
        if self.has_head and status:
            raw = git(self.root, "diff", "--numstat", "-z", "--find-renames",
                      "--no-ext-diff", "--no-textconv", "HEAD", "--", str(self.prefix))
            stats = iter(raw.decode().split("\0")[:-1])
            for row in stats:
                added, deleted, name = row.split("\t", 2)
                if not name:  # -z 重命名记录后跟旧、新两个独立路径
                    next(stats)
                    name = next(stats)
                counts[name] = (int(added), int(deleted)) if added != "-" else (0, 0)

        entries = {}
        records = iter(status.decode().split("\0")[:-1])
        for row in records:
            xy, name = row[:2], row[3:]
            old = next(records) if "R" in xy or "C" in xy else ""
            if not Path(name).is_relative_to(self.prefix):
                continue
            previous, origin = entries.get(name, ("", ""))
            entries[name] = (previous + xy, old or origin)

        # 对已跟踪文件也应用两侧的预览上限。批量读取 HEAD 大小，不逐文件启动 Git。
        tracked = [old or name for name, (xy, old) in entries.items() if "?" not in xy]
        oversized = set()
        if self.has_head:
            for start in range(0, len(tracked), 128):
                tree = git(self.root, "ls-tree", "-lz", "HEAD", "--", *tracked[start:start + 128])
                for record in tree.decode().split("\0")[:-1]:
                    meta, path = record.split("\t", 1)
                    size = meta.split()[-1]
                    if size.isdigit() and int(size) > MAX_PREVIEW_BYTES:
                        oversized.add(path)

        changes = []
        for name, (xy, old) in sorted(entries.items()):
            path = str(Path(name).relative_to(self.prefix))
            code = next((c for c in "RADM?" if c in xy), "M")
            if code == "?" or not self.has_head:
                added, deleted = new_lines(self.workspace, path), 0
            elif code == "D" and (self.workspace / path).is_file():
                # rm --cached 后被忽略的文件只有 D，没有 ??。直接比较 HEAD 与磁盘字节。
                code = "M"
                added, deleted = 0, 0
                try:
                    target = checked_path(self.workspace, path)
                except ValueError:
                    target = None  # 预览中展示路径警告，不跟随符号链接。
                if target:
                    with subprocess.Popen(
                        ["git", "cat-file", "blob", f"HEAD:{name}"], cwd=self.root,
                        stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                    ) as original:
                        diff = subprocess.run(
                            ["git", "diff", "--no-index", "--numstat", "--no-ext-diff",
                             "--no-textconv", "--", "-", str(target)], cwd=self.root,
                            stdin=original.stdout, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                        )
                    if original.returncode or diff.returncode not in (0, 1):
                        raise OSError(diff.stderr.decode(errors="replace").strip())
                    if not diff.returncode:
                        continue
                    if diff.stdout:
                        plus, minus, _ = diff.stdout.split(b"\t", 2)
                        if plus != b"-":
                            added, deleted = int(plus), int(minus)
                            if not added and not deleted:
                                continue
            elif name not in counts:
                # 暂存后工作树已恢复为 HEAD，只有索引差异。
                continue
            else:
                added, deleted = counts[name]
                if old and old in counts:
                    deleted += counts[old][1]
            old_path = str(Path(old).relative_to(self.prefix)) if old else ""
            omitted = added is None or (old or name) in oversized
            if self.has_head and code != "?" and not omitted:
                target = self.workspace / path
                omitted = target.is_file() and target.lstat().st_size > MAX_PREVIEW_BYTES
            changes.append(Change(path, code, 0 if omitted else added, 0 if omitted else deleted,
                                  old_path, lines_omitted=omitted))
        return changes

    def preview(self, change: Change) -> Preview:
        path = change.path
        if not path.strip():
            return Preview(path, warning="该文件路径为空白字符，暂不支持预览", read_only=True)
        digest = None
        try:
            target = checked_path(self.workspace, path)
            current = b""
            if target.exists():
                if not target.is_file():
                    raise ValueError("仅支持预览普通文件")
                with target.open("rb") as stream:
                    current = stream.read(MAX_PREVIEW_BYTES + 1)
                if len(current) > MAX_PREVIEW_BYTES:
                    raise ValueError("文件超过 512 KiB，无法预览")
                digest = sha256(current).hexdigest()
            original = b""
            if self.has_head and change.status not in ("?", "A"):
                spec = f"HEAD:{self.prefix / (change.old_path or path)}"
                if int(git(self.root, "cat-file", "-s", spec)) > MAX_PREVIEW_BYTES:
                    raise ValueError("原文件超过 512 KiB，无法预览")
                original = git(self.root, "show", spec)
            if b"\0" in original or b"\0" in current:
                raise ValueError("二进制文件，无法预览")
            return Preview(path, original.decode(), current.decode(), read_only=digest is None,
                           disk_sha256=digest)
        except UnicodeDecodeError:
            return Preview(path, warning="非 UTF-8 文件，无法预览", read_only=True, disk_sha256=digest)
        except (ValueError, OSError) as error:
            return Preview(path, warning=str(error), read_only=True, disk_sha256=digest)

    def micro_preview(self, change: Change) -> MicroDiff:
        """按需生成最多 4 行差异片段，复用 preview() 的全部安全与大小上限。"""
        preview = self.preview(change)
        if preview.warning:
            return MicroDiff(note=preview.warning)

        if change.status == "D":
            original_lines = preview.original.splitlines()
            if not original_lines:
                return MicroDiff(note="空文件已删除")
            return MicroDiff(tuple(("del", _truncate_peek_line(line))
                                   for line in original_lines[:MAX_PEEK_LINES]))

        if change.status in ("A", "?") or not self.has_head:
            modified_lines = preview.modified.splitlines()
            if not modified_lines:
                return MicroDiff(note="空文件")
            return MicroDiff(tuple(("add", _truncate_peek_line(line))
                                   for line in modified_lines[:MAX_PEEK_LINES]))

        original_lines = preview.original.splitlines()
        modified_lines = preview.modified.splitlines()
        hunk_lines: list[tuple[str, str]] = []
        in_hunk = False
        for raw in difflib.unified_diff(original_lines, modified_lines, n=1, lineterm=""):
            if raw.startswith("@@"):
                if in_hunk:
                    break
                in_hunk = True
                continue
            if not in_hunk:
                continue
            if raw.startswith("-"):
                hunk_lines.append(("del", _truncate_peek_line(raw[1:])))
            elif raw.startswith("+"):
                hunk_lines.append(("add", _truncate_peek_line(raw[1:])))
            elif raw.startswith(" "):
                hunk_lines.append(("ctx", _truncate_peek_line(raw[1:])))
            if len(hunk_lines) >= MAX_PEEK_LINES:
                break

        if not hunk_lines:
            note = "仅重命名，内容无差异" if change.status == "R" or change.old_path else "内容无文本差异"
            return MicroDiff(note=note)
        return MicroDiff(tuple(hunk_lines))


@dataclass(frozen=True)
class RepoGroup:
    repo_id: str
    label: str
    repo: Repository
    changes: list[Change]


SKIP_DIRS = {
    "node_modules", "venv", "target", "dist", "build", "__pycache__", "vendor",
    "Pods", "DerivedData",
}


def discover_repositories(workspace: Path) -> dict[str, RepoGroup]:
    workspace = workspace.resolve()
    root = Repository.discover(workspace)
    if root:
        return {"": RepoGroup("", workspace.name, root, root.changes())}

    groups = []
    for directory, dirs, files in os.walk(workspace, followlinks=False):
        current = Path(directory)
        relative = current.relative_to(workspace)
        if ".git" in dirs or ".git" in files:
            dirs.clear()
            if (current / ".git").is_symlink():
                continue
            repo = Repository.discover(current)
            if repo and repo.root == current:
                repo_id = str(relative)
                groups.append(RepoGroup(repo_id, repo_id, repo, repo.changes()))
        elif len(relative.parts) >= 4:
            dirs.clear()
        else:
            dirs[:] = [name for name in dirs if not name.startswith(".") and name not in SKIP_DIRS]
    groups.sort(key=lambda group: (not group.changes, group.repo_id))
    return {group.repo_id: group for group in groups}
