from __future__ import annotations

import bz2
from contextlib import closing
import gzip
import io
import lzma
from pathlib import Path, PurePosixPath
import re
import shutil
import sqlite3
import tempfile
import struct
import tarfile
import xml.etree.ElementTree as ET
import zipfile

from fs_tree import natural

MAX_ENTRIES = 2000
MAX_BYTES = 16 << 20
MEMBER_LIMIT = 256 << 10
PAGE = 100
SNAPSHOT_LIMIT = 32 << 20


def database(path, table=None, page=0):
    immutable = path.as_uri() + "?mode=ro&immutable=1"
    wal = path.with_name(path.name + "-wal")
    if not wal.is_file() or not wal.stat().st_size:
        return _read_database(immutable, table, page)

    # 即使 mode=ro，SQLite 也会写共享内存索引。只让副本参与 WAL 恢复。
    shm = path.with_name(path.name + "-shm")
    files = [path, wal]
    if shm.is_file():
        files.append(shm)
    if sum(file.stat().st_size for file in files) > SNAPSHOT_LIMIT:
        snapshot = _read_database(immutable, table, page)
        snapshot.update(snapshot=True, warning="数据库较大，当前快照可能不包含最新未合并的 WAL 提交")
        return snapshot

    with tempfile.TemporaryDirectory(prefix="file-preview-sqlite-") as folder:
        for file in files:
            shutil.copyfile(file, Path(folder) / file.name)
        copy = Path(folder) / path.name
        return _read_database(copy.as_uri() + "?mode=ro", table, page)


def _read_database(uri, table, page):
    with closing(sqlite3.connect(uri, uri=True, timeout=0.2)) as db:
        db.execute("PRAGMA query_only=ON")
        db.execute("PRAGMA trusted_schema=OFF")
        budget = iter(range(5000))
        db.set_progress_handler(lambda: next(budget, None) is None, 1000)
        tables = []
        for name, schema in db.execute(
                "SELECT name,sql FROM sqlite_master WHERE type='table' ORDER BY name LIMIT 501"):
            if len(tables) == 500:
                raise ValueError("表数量超过 500")
            quoted = '"' + name.replace('"', '""') + '"'
            count = db.execute("SELECT count(*) FROM " + quoted).fetchone()[0]
            tables.append(dict(name=name, schema=schema, count=count))
        if not tables:
            return dict(tables=[], rows=[], headers=[])
        if table is None:
            table = tables[0]["name"]
        if table not in [item["name"] for item in tables]:
            raise ValueError("数据表不存在")
        quoted = '"' + table.replace('"', '""') + '"'
        cursor = db.execute("SELECT * FROM " + quoted + " LIMIT ? OFFSET ?", (PAGE, page * PAGE))
        rows = []
        for row in cursor:
            rows.append([f"[BLOB · {len(x)} B]" if isinstance(x, bytes)
                         else "NULL" if x is None else str(x)[:2048] for x in row])
        return dict(tables=tables, table=table, page=page, rows=rows,
                    headers=[x[0] for x in cursor.description])


def _safe_name(name):
    path = PurePosixPath(name.replace("\\", "/"))
    return not path.is_absolute() and ".." not in path.parts and not re.match(r"^[a-z]:", name, re.I)


def _zip(path):
    # 在 ZipFile 分配目录对象前限制中央目录，拒绝 ZIP64。
    with path.open("rb") as f:
        f.seek(max(0, path.stat().st_size - 65557))
        tail = f.read()
        pos = tail.rfind(b"PK\x05\x06")
        if pos < 0 or len(tail) - pos < 22:
            raise ValueError("ZIP 目录损坏")
        count, size = struct.unpack_from("<HI", tail, pos + 10)
        if count > MAX_ENTRIES or size > 2 << 20 or tail[max(0, pos-20):pos].startswith(b"PK\x06\x07"):
            raise ValueError("ZIP 目录超限")
    pack = zipfile.ZipFile(path)
    if any(i.compress_type not in (zipfile.ZIP_STORED, zipfile.ZIP_DEFLATED) for i in pack.infolist()):
        pack.close()
        raise ValueError("仅支持存储或 Deflate 压缩的 ZIP")
    return pack


def _tar(path):
    # 限制整个 TAR 的实际展开量，不能仅依赖各成员声明的大小。
    name = path.name.lower()
    if name.endswith(".xz"):
        decoder = lzma.LZMADecompressor(memlimit=96 << 20)
        with path.open("rb") as f:
            raw = decoder.decompress(f.read(MAX_BYTES + 1), max_length=MAX_BYTES + 1)
        if not decoder.eof:
            raise ValueError("XZ 文件超限或不完整")
    else:
        opener = gzip.open if name.endswith((".gz", ".tgz")) else bz2.open if name.endswith(".bz2") else open
        with opener(path, "rb") as f:
            raw = f.read(MAX_BYTES + 1)
    if len(raw) > MAX_BYTES:
        raise ValueError("TAR 展开大小超过 16 MiB")
    return tarfile.open(fileobj=io.BytesIO(raw), mode="r:")


def archive(path, member=None):
    zipped = path.suffix.lower() == ".zip"
    entries = []
    total = 0
    with (_zip(path) if zipped else _tar(path)) as pack:
        for index, item in enumerate(pack.infolist() if zipped else pack):
            name = item.filename if zipped else item.name
            size = item.file_size if zipped else item.size
            total += size
            if index >= MAX_ENTRIES or total > MAX_BYTES:
                raise ValueError("归档条目或展开大小超限（2000 项 / 16 MiB）")
            if not _safe_name(name) or (not zipped and not (item.isfile() or item.isdir())):
                continue
            directory = item.is_dir() if zipped else item.isdir()
            if name == member and not directory:
                if size > MEMBER_LIMIT:
                    raise ValueError("成员超过 256 KiB")
                with (pack.open(item) if zipped else pack.extractfile(item)) as stream:
                    data = stream.read(MEMBER_LIMIT + 1)
                if len(data) > MEMBER_LIMIT or b"\0" in data:
                    raise ValueError("仅支持小型文本")
                return dict(source=data.decode("utf-8-sig"))
            entries.append(dict(path=name, size=size, dir=directory,
                                compressed=item.compress_size if zipped else None))
    if member is not None:
        raise ValueError("未找到安全的普通文件")
    return dict(entries=entries)


def office(path, kind):
    budget = MAX_BYTES
    with _zip(path) as z:
        names = sorted(z.namelist(), key=natural)

        def xml(name):
            nonlocal budget
            info = z.getinfo(name)
            budget -= info.file_size
            if budget < 0:
                raise ValueError("Office XML 超过 16 MiB")
            data = z.read(info)
            if b"<!DOCTYPE" in data or b"\0" in data:
                raise ValueError("不支持 DTD 或非 UTF-8 XML")
            return ET.fromstring(data)

        def text(node):
            return "".join(t.text or "" for t in node.iterfind(".//{*}t"))

        if kind == "docx":
            blocks = []
            for node in xml("word/document.xml").find("{*}body"):
                if node.tag.endswith("}p"):
                    style = node.find("{*}pPr/{*}pStyle")
                    heading = style is not None and any(
                        v.lower().startswith(("title", "heading", "标题")) for v in style.attrib.values())
                    blocks.append(dict(text=text(node), heading=heading))
                elif node.tag.endswith("}tbl"):
                    blocks.append(dict(rows=[[text(c) for c in r.findall("{*}tc")]
                                              for r in node.findall("{*}tr")]))
            return dict(blocks=blocks)
        if kind == "pptx":
            return dict(slides=[[text(p) for p in xml(name).iterfind(".//{*}p")]
                                for name in names if re.fullmatch(r"ppt/slides/slide\d+\.xml", name)])
        shared = [text(s) for s in xml("xl/sharedStrings.xml")] if "xl/sharedStrings.xml" in names else []
        files = [(PurePosixPath(n).stem, n) for n in names if re.fullmatch(r"xl/worksheets/sheet\d+\.xml", n)]
        if "xl/_rels/workbook.xml.rels" in names:
            links = {r.get("Id"): r.get("Target") for r in xml("xl/_rels/workbook.xml.rels")}
            files = []
            for sheet in xml("xl/workbook.xml").iterfind(".//{*}sheet"):
                target = links[next(v for k, v in sheet.items() if k.endswith("}id"))]
                files.append((sheet.get("name"), target[1:] if target.startswith("/") else "xl/" + target))
        sheets = []
        cells_left = 60000
        text_left = 600000
        for title, file in files:
            rows = []
            for row in xml(file).iterfind(".//{*}row"):
                values = []
                for cell in row.findall("{*}c"):
                    col = 0
                    for ch in re.match("[A-Z]*", cell.get("r", ""))[0]:
                        col = col * 26 + ord(ch) - 64
                        if col > 512:
                            raise ValueError("工作表超过 512 列")
                    values.extend([""] * (col - 1 - len(values)))
                    val = cell.findtext("{*}v", "")
                    if cell.get("t") == "s":
                        val = shared[int(val)]
                    elif cell.get("t") == "inlineStr":
                        val = text(cell)
                    text_left -= len(val)
                    if text_left < 0:
                        raise ValueError("工作表文本超限")
                    values.append(val)
                cells_left -= len(values) + 1
                if cells_left < 0:
                    raise ValueError("工作表单元格超限")
                rows.append(values)
            sheets.append(dict(name=title, headers=rows[0] if rows else [], rows=rows[1:]))
        return dict(sheets=sheets)
