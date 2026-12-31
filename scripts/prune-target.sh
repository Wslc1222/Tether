#!/bin/bash
set -euo pipefail

usage() {
    cat <<EOF
用法: $0 [选项]

自动修剪 Cargo target 目录下的过期 hash 构建产物，保留每个分组最新的 N 份缓存。
默认扫描仓库根目录 target（若设置了 CARGO_TARGET_DIR 则替换该项）与 mobile/bridge/target。

选项:
  --target-dir <目录>             指定要扫描的 Cargo target 目录（可重复传入）
  --profile <debug|release|all>   指定要修剪的 profile（默认: debug）
  --keep <N>                      每个分组保留最新的 N 份缓存（默认: 1，必须为正整数）
  --dry-run                       仅输出待清理项与预计释放空间，不实际删除
  -q, --quiet                     仅在发生清理或报错时简洁输出
  -h, --help                      显示此帮助信息
EOF
}

profile="debug"
keep="1"
dry_run=0
quiet=0
target_dirs=()

while [[ $# -gt 0 ]]; do
    case "$1" in
        --target-dir)
            if [[ $# -lt 2 || -z "$2" || "$2" == -* ]]; then
                printf '错误: --target-dir 需要指定目录路径。\n' >&2
                usage >&2
                exit 2
            fi
            target_dirs+=("$2")
            shift 2
            ;;
        --target-dir=*)
            val="${1#--target-dir=}"
            if [[ -z "$val" || "$val" == -* ]]; then
                printf '错误: --target-dir 需要指定目录路径。\n' >&2
                usage >&2
                exit 2
            fi
            target_dirs+=("$val")
            shift
            ;;
        --profile)
            if [[ $# -lt 2 || -z "$2" || "$2" == -* ]]; then
                printf '错误: --profile 需要指定 debug、release 或 all。\n' >&2
                usage >&2
                exit 2
            fi
            profile="$2"
            shift 2
            ;;
        --profile=*)
            profile="${1#--profile=}"
            if [[ -z "$profile" || "$profile" == -* ]]; then
                printf '错误: --profile 需要指定 debug、release 或 all。\n' >&2
                usage >&2
                exit 2
            fi
            shift
            ;;
        --keep)
            if [[ $# -lt 2 || -z "$2" || "$2" == -* ]]; then
                printf '错误: --keep 需要指定正整数。\n' >&2
                usage >&2
                exit 2
            fi
            keep="$2"
            shift 2
            ;;
        --keep=*)
            keep="${1#--keep=}"
            if [[ -z "$keep" || "$keep" == -* ]]; then
                printf '错误: --keep 需要指定正整数。\n' >&2
                usage >&2
                exit 2
            fi
            shift
            ;;
        --dry-run)
            dry_run=1
            shift
            ;;
        -q|--quiet)
            quiet=1
            shift
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        *)
            printf '错误: 未知参数 %s\n' "$1" >&2
            usage >&2
            exit 2
            ;;
    esac
done

case "$profile" in
    debug|release|all) ;;
    *)
        printf '错误: --profile 仅支持 debug、release 或 all（当前: %s）。\n' "$profile" >&2
        exit 2
        ;;
esac

if [[ ! "$keep" =~ ^[1-9][0-9]*$ ]]; then
    printf '错误: --keep 必须是正整数（当前: %s）。\n' "$keep" >&2
    exit 2
fi

repo_root="$(cd -- "$(dirname "$0")/.." && pwd)"

if [[ ${#target_dirs[@]} -eq 0 ]]; then
    if [[ -n "${CARGO_TARGET_DIR:-}" ]]; then
        target_dirs+=("$CARGO_TARGET_DIR")
    else
        target_dirs+=("$repo_root/target")
    fi
    target_dirs+=("$repo_root/mobile/bridge/target")
fi

python3 - "$profile" "$keep" "$dry_run" "$quiet" "$repo_root" "${target_dirs[@]}" <<'PY'
from __future__ import annotations

import errno
import fcntl
import json
import os
import re
import shutil
import sys
from pathlib import Path

HASH_RE = re.compile(r"^[0-9a-f]{16}$")
DEPS_RE = re.compile(r"^(?P<prefix>.+)-(?P<hash>[0-9a-f]{16})(?P<suffix>\..+)?$")
INC_RE = re.compile(r"^(?P<prefix>.+)-(?P<hash>[0-9A-Za-z]+)$")
LIB_EXTS = {".rlib", ".rmeta", ".dylib", ".so", ".dll", ".a", ".lib"}


def format_bytes(num_bytes: int) -> str:
    value = float(max(0, num_bytes))
    for unit in ("B", "KB", "MB", "GB", "TB"):
        if value < 1024.0 or unit == "TB":
            if unit == "B":
                return f"{int(value)} {unit}"
            return f"{value:.2f} {unit}"
        value /= 1024.0
    return f"{int(num_bytes)} B"


def stat_size(st: os.stat_result) -> int:
    blocks = getattr(st, "st_blocks", None)
    if blocks is not None:
        return int(blocks) * 512
    return int(st.st_size)


def entry_disk_size(path: Path) -> int:
    try:
        st = path.lstat()
    except OSError:
        return 0
    if not os.path.isdir(path) or os.path.islink(path):
        return stat_size(st)
    total = 0
    stack = [path]
    while stack:
        current = stack.pop()
        try:
            with os.scandir(current) as it:
                for entry in it:
                    try:
                        est = entry.stat(follow_symlinks=False)
                        if entry.is_dir(follow_symlinks=False):
                            stack.append(Path(entry.path))
                        else:
                            total += stat_size(est)
                    except OSError:
                        continue
        except OSError:
            continue
    return total


def safe_mtime_ns(path: Path) -> int:
    try:
        return path.lstat().st_mtime_ns
    except OSError:
        return 0


def dir_shallow_mtime_ns(path: Path) -> int:
    latest = safe_mtime_ns(path)
    try:
        with os.scandir(path) as it:
            for entry in it:
                try:
                    latest = max(latest, entry.stat(follow_symlinks=False).st_mtime_ns)
                except OSError:
                    continue
    except OSError:
        pass
    return latest


def remove_path(path: Path) -> None:
    if path.is_symlink() or not path.is_dir():
        path.unlink()
    else:
        shutil.rmtree(path)


def is_lock_file_held(lock_path: Path) -> bool:
    if not lock_path.exists():
        return False
    fd = None
    try:
        fd = os.open(lock_path, os.O_RDONLY)
        fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        return False
    except BlockingIOError:
        return True
    except OSError as exc:
        if exc.errno in (errno.EAGAIN, errno.EWOULDBLOCK):
            return True
        # 无法探测锁状态时按保守策略视为占用，避免误删。
        return True
    finally:
        if fd is not None:
            try:
                fcntl.flock(fd, fcntl.LOCK_UN)
            except OSError:
                pass
            try:
                os.close(fd)
            except OSError:
                pass


def session_lock_path(session_dir: Path) -> Path | None:
    name = session_dir.name
    if "-" not in name:
        return None
    base, _ = name.rsplit("-", 1)
    lock_candidate = session_dir.parent / f"{base}.lock"
    return lock_candidate


def display_path(path: Path, repo_root: Path) -> str:
    try:
        return str(path.relative_to(repo_root))
    except ValueError:
        return str(path)


def build_unit_shape(out_dir: Path, is_run_script: bool) -> tuple[str, ...]:
    if is_run_script:
        return ("run-build-script",)
    if not out_dir.is_dir():
        return ("empty",)
    exts: set[str] = set()
    try:
        with os.scandir(out_dir) as it:
            for entry in it:
                name = entry.name
                if name.endswith(".rcgu.o") or name.endswith(".d") or name.endswith(".dSYM"):
                    continue
                _, ext = os.path.splitext(name)
                exts.add(ext.lower() if ext else "<bin>")
    except OSError:
        return ("empty",)
    if not exts:
        return ("empty",)
    if exts == {".rmeta"}:
        return ("rmeta-only",)
    return tuple(sorted(exts))


def fingerprint_entry_key(fp_path: Path, is_run_script: bool) -> tuple:
    name = fp_path.name
    try:
        data = json.loads(fp_path.read_text(encoding="utf-8"))
    except (OSError, ValueError, TypeError):
        return (name,)
    if not isinstance(data, dict):
        return (name,)

    if not all(field in data for field in ("path", "target", "compile_kind")):
        return (name,)

    path_id = data.get("path")
    target_id = data.get("target")
    compile_kind = data.get("compile_kind")
    if not (
        isinstance(path_id, (int, str))
        and isinstance(target_id, (int, str))
        and isinstance(compile_kind, (int, str))
    ):
        return (name,)

    if is_run_script:
        deps = data.get("deps")
        rbs_dep_keys: list[tuple[str, str, str]] = []
        if isinstance(deps, list):
            for dep in deps:
                if (
                    isinstance(dep, list)
                    and len(dep) >= 4
                    and isinstance(dep[1], str)
                    and dep[1].startswith("build_script")
                ):
                    rbs_dep_keys.append((str(dep[0]), dep[1], str(dep[3])))
        if rbs_dep_keys:
            return (name, path_id, target_id, compile_kind, tuple(sorted(set(rbs_dep_keys))))

    return (name, path_id, target_id, compile_kind)


def inc_crate_ident_from_fp_name(json_name: str) -> str | None:
    if not json_name.endswith(".json"):
        return None
    stem = json_name[:-5]
    if stem.startswith("run-build-script-"):
        return None
    for prefix in (
        "test-integration-test-",
        "test-example-",
        "test-bench-",
        "test-bin-",
        "test-lib-",
        "build-script-",
        "lib-",
        "bin-",
        "example-",
        "bench-",
    ):
        if stem.startswith(prefix):
            ident = stem[len(prefix):]
            return ident.replace("-", "_") if ident else None
    return None


def build_unit_group_key(hash_dir: Path) -> tuple | None:
    hash_name = hash_dir.name
    fp_dir = hash_dir / "fingerprint"
    out_dir = hash_dir / "out"

    fp_paths: list[Path] = []
    if fp_dir.is_dir():
        try:
            with os.scandir(fp_dir) as it:
                fp_paths = sorted(
                    (
                        Path(entry.path)
                        for entry in it
                        if entry.name.endswith(".json") and entry.is_file(follow_symlinks=False)
                    ),
                    key=lambda p: p.name,
                )
        except OSError:
            fp_paths = []

    if fp_paths:
        is_run_script = any(p.name.startswith("run-build-script-") for p in fp_paths)
        fp_keys = tuple(fingerprint_entry_key(p, is_run_script) for p in fp_paths)
        shape = build_unit_shape(out_dir, is_run_script)
        return ("fp", fp_keys, shape)

    out_names: list[str] = []
    if out_dir.is_dir():
        strip_re = re.compile(rf"-{re.escape(hash_name)}(?=(?:\.|$))")
        try:
            with os.scandir(out_dir) as it:
                for entry in it:
                    name = entry.name
                    if name.endswith(".rcgu.o"):
                        continue
                    out_names.append(strip_re.sub("", name))
        except OSError:
            out_names = []

    if not out_names:
        return None
    return ("out-fallback", tuple(sorted(set(out_names))))


def build_unit_mtime_ns(hash_dir: Path) -> int:
    latest = 0
    fp_dir = hash_dir / "fingerprint"
    if fp_dir.is_dir():
        try:
            with os.scandir(fp_dir) as it:
                for entry in it:
                    try:
                        latest = max(latest, entry.stat(follow_symlinks=False).st_mtime_ns)
                    except OSError:
                        continue
        except OSError:
            pass

    out_dir = hash_dir / "out"
    out_primary_latest = 0
    out_any_latest = 0
    if out_dir.is_dir():
        try:
            with os.scandir(out_dir) as it:
                for entry in it:
                    try:
                        mt = entry.stat(follow_symlinks=False).st_mtime_ns
                    except OSError:
                        continue
                    out_any_latest = max(out_any_latest, mt)
                    if not entry.name.endswith(".rcgu.o"):
                        out_primary_latest = max(out_primary_latest, mt)
        except OSError:
            pass

    latest = max(latest, out_primary_latest if out_primary_latest else out_any_latest)
    if latest == 0:
        latest = safe_mtime_ns(hash_dir)
    return latest


def is_deps_companion(suffix: str | None) -> bool:
    if suffix is None:
        return False
    return (
        suffix == ".d"
        or suffix == ".dSYM"
        or suffix == ".pdb"
        or suffix.endswith(".rcgu.o")
    )


def deps_primary_kind(suffix: str | None) -> str:
    if suffix is None or suffix.lower() == ".exe":
        return "<bin>"
    return suffix.lower()


def plan_build_dir(profile_dir: Path, keep: int) -> tuple[list[tuple[Path, int, str]], dict[str, int]]:
    build_dir = profile_dir / "build"
    if not build_dir.is_dir():
        return [], {}

    removals: list[tuple[Path, int, str]] = []
    active_inc_slots: dict[str, int] = {}
    try:
        pkg_dirs = sorted(
            (Path(e.path) for e in os.scandir(build_dir) if e.is_dir(follow_symlinks=False)),
            key=lambda p: p.name,
        )
    except OSError:
        return [], {}

    for pkg_dir in pkg_dirs:
        non_rbs_groups: dict[tuple, list[tuple[int, str, Path]]] = {}
        rbs_groups: dict[tuple, list[tuple[int, str, Path]]] = {}
        try:
            with os.scandir(pkg_dir) as it:
                for entry in it:
                    if not HASH_RE.match(entry.name):
                        continue
                    if not entry.is_dir(follow_symlinks=False):
                        continue
                    hash_dir = Path(entry.path)
                    key = build_unit_group_key(hash_dir)
                    if key is None:
                        continue
                    mtime_ns = build_unit_mtime_ns(hash_dir)
                    if key[0] == "fp" and key[2] == ("run-build-script",):
                        rbs_groups.setdefault(key, []).append((mtime_ns, entry.name, hash_dir))
                    else:
                        non_rbs_groups.setdefault(key, []).append((mtime_ns, entry.name, hash_dir))
        except OSError:
            continue

        kept_build_script_groups = 0
        for key, items in non_rbs_groups.items():
            items.sort(key=lambda item: (item[0], item[1]), reverse=True)
            for _, _, stale_dir in items[keep:]:
                removals.append((stale_dir, entry_disk_size(stale_dir), "build"))

            if key[0] == "fp":
                fp_keys = key[1]
                shape = key[2]
                if any(fp_entry[0].startswith("build-script-") for fp_entry in fp_keys):
                    kept_build_script_groups += 1
                if shape not in (("rmeta-only",), ("run-build-script",)):
                    idents = {
                        ident
                        for fp_entry in fp_keys
                        if (ident := inc_crate_ident_from_fp_name(fp_entry[0])) is not None
                    }
                    for ident in idents:
                        active_inc_slots[ident] = active_inc_slots.get(ident, 0) + 1

        max_rbs_total = max(kept_build_script_groups, 1) * keep
        rbs_kept_candidates: list[tuple[int, str, Path]] = []
        for items in rbs_groups.values():
            items.sort(key=lambda item: (item[0], item[1]), reverse=True)
            rbs_kept_candidates.extend(items[:keep])
            for _, _, stale_dir in items[keep:]:
                removals.append((stale_dir, entry_disk_size(stale_dir), "build"))

        if len(rbs_kept_candidates) > max_rbs_total:
            rbs_kept_candidates.sort(key=lambda item: (item[0], item[1]), reverse=True)
            for _, _, stale_dir in rbs_kept_candidates[max_rbs_total:]:
                removals.append((stale_dir, entry_disk_size(stale_dir), "build"))

    return removals, active_inc_slots


def plan_deps_dir(profile_dir: Path, keep: int) -> list[tuple[Path, int, str]]:
    deps_dir = profile_dir / "deps"
    if not deps_dir.is_dir():
        return []

    # 两阶段归组：
    # 1) 先扫描主产物（非伴生文件），建立 hash -> 主产物 stem 列表；
    # 2) 再将伴生文件（.d / .dSYM / .pdb / .rcgu.o）按相同 hash 优先精确匹配 prefix == stem，
    #    其次匹配 prefix == f"lib{stem}"，避免把 libc 等 lib 前缀 crate 的伴生文件误剥离。
    parsed_entries: list[tuple[str, str, str | None, Path, bool]] = []
    try:
        with os.scandir(deps_dir) as it:
            for entry in it:
                m = DEPS_RE.match(entry.name)
                if not m:
                    continue
                prefix = m.group("prefix")
                h = m.group("hash")
                suffix = m.group("suffix")
                path = Path(entry.path)
                parsed_entries.append((prefix, h, suffix, path, is_deps_companion(suffix)))
    except OSError:
        return []

    units: dict[tuple[str, str], dict] = {}
    stems_by_hash: dict[str, set[str]] = {}

    for prefix, h, suffix, path, is_comp in parsed_entries:
        if is_comp:
            continue
        if prefix.startswith("lib") and len(prefix) > 3 and (
            suffix is not None and suffix.lower() in LIB_EXTS
        ):
            stem = prefix[3:]
        else:
            stem = prefix

        unit_key = (stem, h)
        info = units.setdefault(
            unit_key,
            {"paths": [], "primary_exts": set(), "mtime_ns": 0},
        )
        info["paths"].append(path)
        info["mtime_ns"] = max(info["mtime_ns"], safe_mtime_ns(path))
        info["primary_exts"].add(deps_primary_kind(suffix))
        stems_by_hash.setdefault(h, set()).add(stem)

    for prefix, h, _suffix, path, is_comp in parsed_entries:
        if not is_comp:
            continue
        candidates = stems_by_hash.get(h)
        matched_stem: str | None = None
        if candidates:
            if prefix in candidates:
                matched_stem = prefix
            else:
                for cand in sorted(candidates):
                    if prefix == f"lib{cand}":
                        matched_stem = cand
                        break
        stem = matched_stem if matched_stem is not None else prefix
        unit_key = (stem, h)
        info = units.setdefault(
            unit_key,
            {"paths": [], "primary_exts": set(), "mtime_ns": 0},
        )
        info["paths"].append(path)
        info["mtime_ns"] = max(info["mtime_ns"], safe_mtime_ns(path))

    groups: dict[tuple, list[tuple[int, str, list[Path]]]] = {}
    for (stem, h), info in units.items():
        primaries = info["primary_exts"]
        if not primaries:
            shape: tuple[str, ...] = ("companion-only",)
        elif primaries == {".rmeta"}:
            shape = ("rmeta-only",)
        else:
            shape = tuple(sorted(primaries))
        group_key = (stem, shape)
        groups.setdefault(group_key, []).append((info["mtime_ns"], h, info["paths"]))

    removals: list[tuple[Path, int, str]] = []
    for items in groups.values():
        if len(items) <= keep:
            continue
        items.sort(key=lambda item: (item[0], item[1]), reverse=True)
        for _, _, paths in items[keep:]:
            for path in sorted(paths, key=lambda p: p.name):
                removals.append((path, entry_disk_size(path), "deps"))
    return removals


def process_incremental_dir(
    profile_dir: Path,
    keep: int,
    dry_run: bool,
    quiet: bool,
    repo_root: Path,
    active_inc_slots: dict[str, int] | None = None,
) -> tuple[int, int, int]:
    inc_dir = profile_dir / "incremental"
    if not inc_dir.is_dir():
        return 0, 0, 0

    slots = active_inc_slots or {}
    groups: dict[str, list[tuple[int, str, Path]]] = {}
    try:
        with os.scandir(inc_dir) as it:
            for entry in it:
                if not entry.is_dir(follow_symlinks=False):
                    continue
                m = INC_RE.match(entry.name)
                if not m:
                    continue
                prefix = m.group("prefix")
                path = Path(entry.path)
                mtime_ns = dir_shallow_mtime_ns(path)
                groups.setdefault(prefix, []).append((mtime_ns, entry.name, path))
    except OSError:
        return 0, 0, 0

    removed_count = 0
    freed_bytes = 0
    skipped_count = 0

    def dir_has_held_lock(target_dir: Path) -> bool:
        try:
            with os.scandir(target_dir) as it:
                for entry in it:
                    if entry.name.endswith(".lock") and entry.is_file(follow_symlinks=False):
                        if is_lock_file_held(Path(entry.path)):
                            return True
        except OSError:
            return True
        return False

    for prefix, items in groups.items():
        items.sort(key=lambda item: (item[0], item[1]), reverse=True)
        effective_keep = max(slots.get(prefix, 0), 1) * keep
        kept_dirs = [item[2] for item in items[:effective_keep]]
        stale_dirs = [item[2] for item in items[effective_keep:]]

        for stale_dir in stale_dirs:
            if dir_has_held_lock(stale_dir):
                skipped_count += 1
                print(
                    f"警告: 跳过被占用的增量缓存目录 {display_path(stale_dir, repo_root)}",
                    file=sys.stderr,
                )
                continue
            size = entry_disk_size(stale_dir)
            if dry_run:
                removed_count += 1
                freed_bytes += size
                if not quiet:
                    print(f"[dry-run] 删除 {display_path(stale_dir, repo_root)} ({format_bytes(size)})")
            else:
                try:
                    remove_path(stale_dir)
                    removed_count += 1
                    freed_bytes += size
                    if not quiet:
                        print(f"已删除 {display_path(stale_dir, repo_root)} ({format_bytes(size)})")
                except OSError as exc:
                    skipped_count += 1
                    print(
                        f"警告: 删除 {display_path(stale_dir, repo_root)} 失败，已跳过 ({exc})",
                        file=sys.stderr,
                    )

        for kept_dir in kept_dirs:
            sessions: list[tuple[int, str, Path]] = []
            try:
                with os.scandir(kept_dir) as it:
                    for entry in it:
                        if entry.name.startswith("s-") and entry.is_dir(follow_symlinks=False):
                            spath = Path(entry.path)
                            sessions.append((dir_shallow_mtime_ns(spath), entry.name, spath))
            except OSError:
                continue

            if len(sessions) <= 1:
                continue

            sessions.sort(key=lambda item: (item[0], item[1]), reverse=True)
            active_lock_names: set[str] = set()
            newest_lock = session_lock_path(sessions[0][2])
            if newest_lock is not None:
                active_lock_names.add(newest_lock.name)

            for _, _, old_session in sessions[1:]:
                lock_path = session_lock_path(old_session)
                if lock_path is not None and is_lock_file_held(lock_path):
                    active_lock_names.add(lock_path.name)
                    skipped_count += 1
                    print(
                        f"警告: 跳过被占用的增量 session {display_path(old_session, repo_root)}",
                        file=sys.stderr,
                    )
                    continue

                size = entry_disk_size(old_session)
                if dry_run:
                    removed_count += 1
                    freed_bytes += size
                    if not quiet:
                        print(
                            f"[dry-run] 删除 {display_path(old_session, repo_root)} ({format_bytes(size)})"
                        )
                else:
                    try:
                        remove_path(old_session)
                        removed_count += 1
                        freed_bytes += size
                        if not quiet:
                            print(
                                f"已删除 {display_path(old_session, repo_root)} ({format_bytes(size)})"
                            )
                    except OSError as exc:
                        if lock_path is not None:
                            active_lock_names.add(lock_path.name)
                        skipped_count += 1
                        print(
                            f"警告: 删除 {display_path(old_session, repo_root)} 失败，已跳过 ({exc})",
                            file=sys.stderr,
                        )
                        continue

                if lock_path is not None and lock_path.name not in active_lock_names and lock_path.exists():
                    if not dry_run:
                        try:
                            lock_path.unlink()
                        except OSError:
                            pass

    return removed_count, freed_bytes, skipped_count


def main() -> int:
    profile = sys.argv[1]
    keep = int(sys.argv[2])
    dry_run = sys.argv[3] == "1"
    quiet = sys.argv[4] == "1"
    repo_root = Path(sys.argv[5]).resolve()
    raw_target_dirs = sys.argv[6:]

    seen_dirs: set[Path] = set()
    target_dirs: list[Path] = []
    for raw in raw_target_dirs:
        p = Path(os.path.abspath(raw))
        if p in seen_dirs:
            continue
        seen_dirs.add(p)
        target_dirs.append(p)

    profiles = ["debug", "release"] if profile == "all" else [profile]

    total_removed = 0
    total_freed = 0
    total_skipped = 0

    for target_dir in target_dirs:
        if not target_dir.is_dir():
            continue
        for prof in profiles:
            profile_dir = target_dir / prof
            if not profile_dir.is_dir():
                continue

            build_removals, active_inc_slots = plan_build_dir(profile_dir, keep)
            planned = build_removals + plan_deps_dir(profile_dir, keep)
            for path, size, _ in planned:
                if dry_run:
                    total_removed += 1
                    total_freed += size
                    if not quiet:
                        print(f"[dry-run] 删除 {display_path(path, repo_root)} ({format_bytes(size)})")
                else:
                    try:
                        remove_path(path)
                        total_removed += 1
                        total_freed += size
                        if not quiet:
                            print(f"已删除 {display_path(path, repo_root)} ({format_bytes(size)})")
                    except OSError as exc:
                        total_skipped += 1
                        print(
                            f"警告: 删除 {display_path(path, repo_root)} 失败，已跳过 ({exc})",
                            file=sys.stderr,
                        )

            inc_removed, inc_freed, inc_skipped = process_incremental_dir(
                profile_dir, keep, dry_run, quiet, repo_root, active_inc_slots
            )
            total_removed += inc_removed
            total_freed += inc_freed
            total_skipped += inc_skipped

    if total_removed > 0:
        if dry_run:
            if quiet:
                print(
                    f"[dry-run] 预计清理 Cargo 过期产物：删除 {total_removed} 项，释放 {format_bytes(total_freed)}"
                )
            else:
                suffix = f"，跳过 {total_skipped} 项" if total_skipped else ""
                print(
                    f"[dry-run] 汇总：将删除 {total_removed} 项，预计释放 {format_bytes(total_freed)}{suffix}。"
                )
        else:
            if quiet:
                print(
                    f"已清理 Cargo 过期产物：删除 {total_removed} 项，释放 {format_bytes(total_freed)}"
                )
            else:
                suffix = f"，跳过 {total_skipped} 项" if total_skipped else ""
                print(
                    f"汇总：已删除 {total_removed} 项，释放 {format_bytes(total_freed)}{suffix}。"
                )
    elif not quiet:
        if dry_run:
            print("[dry-run] 汇总：无需清理，未发现过期 Cargo 产物。")
        else:
            print("汇总：无需清理，未发现过期 Cargo 产物。")

    return 0


if __name__ == "__main__":
    raise SystemExit(main())
PY
