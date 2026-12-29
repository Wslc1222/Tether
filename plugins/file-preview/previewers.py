from __future__ import annotations

import codecs
import csv
import io
import json
import math
from pathlib import Path
import struct

from containers import archive, database, office
from fs_tree import TEXT_LIMIT, digest, inside

IMAGES = set("png jpg jpeg webp gif avif bmp ico svg".split())
LANG = dict(py="python", js="javascript", jsx="javascript", mjs="javascript",
            ts="typescript", tsx="typescript", rs="rust", rb="ruby", sh="shell",
            yml="yaml", md="markdown", mdx="markdown", htm="html", h="c",
            cc="cpp", cs="csharp", kt="kotlin", ipynb="json", jsonl="json")


def dimensions(b):
    if b.startswith(b"\x89PNG\r\n\x1a\n") and len(b) >= 24:
        return struct.unpack_from(">II", b, 16)
    if b.startswith((b"GIF87a", b"GIF89a")) and len(b) >= 10:
        return struct.unpack_from("<HH", b, 6)
    if b[8:12] == b"WEBP" and len(b) >= 30:
        if b[12:16] == b"VP8X":
            return tuple(int.from_bytes(b[i:i+3], "little") + 1 for i in (24, 27))
        if b[12:16] == b"VP8L":
            bits = int.from_bytes(b[21:25], "little")
            return (bits & 16383) + 1, ((bits >> 14) & 16383) + 1
        if b[12:16] == b"VP8 ":
            return tuple(n & 16383 for n in struct.unpack_from("<HH", b, 26))
    if b.startswith(b"\xff\xd8"):
        i = 2
        while i + 8 < len(b) and b[i] == 255:
            tag = b[i+1]
            if tag in (192, 193, 194, 195):
                return struct.unpack_from(">HH", b, i+5)[::-1]
            i += 2 + int.from_bytes(b[i+2:i+4], "big")
    return None, None


def notebook(obj):
    def text(value, field, separator=""):
        if isinstance(value, str):
            return value
        if isinstance(value, list) and all(isinstance(line, str) for line in value):
            return separator.join(value)
        raise ValueError(f"Notebook 的 {field} 应为文本或文本数组")

    if not isinstance(obj, dict) or not isinstance(obj.get("cells"), list):
        raise ValueError("Notebook 的 cells 应为数组")
    cells = []
    for index, cell in enumerate(obj["cells"], 1):
        if not isinstance(cell, dict) or cell.get("cell_type") not in ("code", "markdown", "raw"):
            raise ValueError(f"Notebook 第 {index} 个单元类型无效")
        source = text(cell.get("source"), "source")
        raw_outputs = cell.get("outputs", [])
        if not isinstance(raw_outputs, list):
            raise ValueError(f"Notebook 第 {index} 个单元的 outputs 应为数组")
        outputs = []
        for out in raw_outputs:
            if not isinstance(out, dict) or not isinstance(out.get("data", {}), dict):
                raise ValueError(f"Notebook 第 {index} 个单元的输出格式无效")
            data = out.get("data", {})
            if out.get("output_type") == "error":
                plain = text(out.get("traceback", []), "traceback", "\n") or text(out.get("evalue", ""), "evalue")
            else:
                plain = text(data.get("text/plain", out.get("text", "")), "text/plain")
            png = text(data.get("image/png", ""), "image/png")
            outputs.append(dict(text=plain, image="data:image/png;base64," + png if png else None))
        cells.append(dict(type=cell["cell_type"], source=source, outputs=outputs))
    return cells


def finite(value):
    number = float(value)
    if not math.isfinite(number):
        raise ValueError("JSON 数字超出范围")
    return number


def preview(path: Path, root=None, allow_edit=True, revision=1):
    stat = path.stat()
    ext = path.suffix[1:].lower()
    result = dict(name=path.name, path=str(path), size=stat.st_size, modified=stat.st_mtime,
                  extension=ext, read_only=True, revision=revision, kind="text")
    try:
        if ext in ("htm", "html"):
            result.update(kind="html", file_url=None)
            if stat.st_size > TEXT_LIMIT:
                return dict(result, large=True)
        elif ext in ("dmg", "pkg", "ipa", "apk", "exe", "iso", "bin", "pages", "key", "psd", "usdz", "numbers"):
            return dict(result, kind="binary")
        elif ext in IMAGES:
            with path.open("rb") as f:
                w, h = dimensions(f.read(65536))
            result.update(kind="image", width=w, height=h, file_url=None)
            if ext != "svg":
                return result
        elif ext in ("mp4", "mov", "m4v", "webm", "mp3", "m4a", "wav", "ogg", "flac"):
            result.update(kind="media", media_type="video" if ext in ("mp4", "mov", "m4v", "webm") else "audio",
                          file_url=None)
            return result
        elif ext in ("pdf", "ttf", "otf", "woff", "woff2"):
            result.update(kind="pdf" if ext == "pdf" else "font", file_url=None)
            return result
        elif ext in ("sqlite", "sqlite3", "db"):
            result.update(kind="sqlite", **database(path))
            return result
        elif ext in ("zip", "tar", "tgz") or path.name.lower().endswith((".tar.gz", ".tar.bz2", ".tar.xz")):
            result.update(kind="archive", **archive(path))
            return result
        elif ext in ("docx", "xlsx", "pptx"):
            result.update(kind=ext, **office(path, ext))
            return result
        with path.open("rb") as f:
            data = f.read(TEXT_LIMIT + 1)
        if b"\0" in data:
            if result["kind"] != "html":
                result.update(kind="binary")
            return result
        truncated = len(data) > TEXT_LIMIT
        encoding = "utf-8-sig" if data.startswith(codecs.BOM_UTF8) else "utf-8"
        try:
            source = codecs.getincrementaldecoder(encoding)().decode(data[:TEXT_LIMIT], final=not truncated)
        except UnicodeDecodeError:
            if result["kind"] != "html":
                result.update(kind="binary")
            return result
        result.update(source=source, language=LANG.get(ext, ext or "text"), lines=source.count("\n")+1,
                      encoding=encoding, truncated=truncated, digest=digest(data),
                      read_only=truncated or not allow_edit or not inside(root, path) or path.is_symlink())
        if truncated:
            result.update(kind="text", warning="仅显示前 512 KiB，已切换为只读")
            return result
        result.update(parse_source(path, source))
    except Exception as error:
        # 格式解析库的异常类型各异，坏文件不应终止插件。
        result["warning"] = f"无法完整解析 · {error}"
        if "source" not in result and result["kind"] != "html":
            result.update(kind="binary")
    return result


def parse_source(path, source):
    """磁盘和草稿共用同一套文本格式解析规则。"""
    ext = path.suffix[1:].lower()
    result = {}
    try:
        if ext in ("md", "mdx"):
            result.update(kind="markdown", base_dir=str(path.parent))
        elif ext == "svg":
            result.update(kind="image", mime_type="image/svg+xml")
        elif ext in ("html", "htm"):
            result.update(kind="html")
        elif ext in ("csv", "tsv"):
            reader = csv.reader(io.StringIO(source, newline=""), strict=True, delimiter="," if ext == "csv" else "\t")
            headers = next(reader, [])
            rows = []
            count = 0
            for count, row in enumerate(reader, 1):
                if count <= 500:
                    rows.append(row)
            result.update(kind="csv", headers=headers, rows=rows, count=count)
            if count > 500:
                result["warning"] = f"共 {count} 行，仅展示前 500 行"
        elif ext in ("json", "jsonl", "ipynb"):
            if ext == "jsonl":
                obj = []
                for n, line in enumerate(source.splitlines(), 1):
                    if line.strip():
                        try:
                            obj.append(json.loads(line, parse_float=finite, parse_constant=finite))
                        except json.JSONDecodeError as error:
                            raise ValueError(f"第 {n} 行，第 {error.colno} 列 · {error.msg}") from error
            else:
                obj = json.loads(source, parse_float=finite, parse_constant=finite)
            if ext == "ipynb":
                result.update(kind="notebook", cells=notebook(obj))
            else:
                pretty = json.dumps(obj, ensure_ascii=False, indent=2)
                pretty.encode("utf-8")
                result.update(kind="json", data=obj, pretty=pretty)
    except (ValueError, TypeError, KeyError, csv.Error, RecursionError) as error:
        return dict(kind="text", warning=f"无法完整解析 · {error}")
    return result
