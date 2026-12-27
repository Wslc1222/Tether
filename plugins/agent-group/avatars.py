"""头像只参与展示，不参与执行器配置、会话身份或提示词。"""

import hashlib
import json
import re
import subprocess
from pathlib import Path
from tempfile import TemporaryDirectory

VARIANTS = {"face": "几何小脸", "bauhaus": "包豪斯几何", "pixel": "像素图腾"}
SIPS = "/usr/bin/sips"
MAX_BYTES = 10 * 1024 * 1024
MANAGED_NAME = re.compile(r"[0-9a-f]{64}\.png")


def default(scope, entity_id):
    return {"variant": "bauhaus" if scope == "group" else "face", "seed": f"{scope}:{entity_id}"}


def decode(raw, directory, scope, entity_id):
    fallback = default(scope, entity_id)
    if not raw:
        return fallback
    try:
        data = json.loads(raw)
    except (ValueError, TypeError):
        return fallback
    if not isinstance(data, dict) or not isinstance(data.get("seed"), str) or not data["seed"]:
        return fallback
    variant = data.get("variant")
    if not isinstance(variant, str) or variant not in VARIANTS:
        return fallback
    result = {"seed": data["seed"], "variant": variant}
    if "file" in data:
        name = data["file"]
        if not directory or not isinstance(name, str) or not MANAGED_NAME.fullmatch(name):
            return fallback
        path = directory / "avatars" / name
        if path.is_symlink() or not path.is_file():
            return fallback
        result["src"] = str(path)
    return result


def encode(avatar):
    data = {"variant": avatar["variant"], "seed": avatar["seed"]}
    if avatar.get("src"):
        data["file"] = Path(avatar["src"]).name
    return json.dumps(data, ensure_ascii=False)


def import_image(source, directory):
    """先裁后缩。仅保存 sips 成功解码、重编码后的单帧像素，不复制原图元数据。"""
    source = Path(source)
    if not source.is_absolute() or not source.is_file():
        raise ValueError("头像图片不存在，请重新选择")
    if source.stat().st_size > MAX_BYTES:
        raise ValueError("头像图片不能超过 10 MiB")
    if not Path(SIPS).is_file():
        raise ValueError("本机缺少 sips，无法转换头像，请使用随机头像")

    def convert(*args):
        return subprocess.run([SIPS, *args], check=True, capture_output=True, timeout=20).stdout

    directory.mkdir(exist_ok=True)
    with TemporaryDirectory(dir=directory) as work:
        cropped = Path(work) / "cropped.png"
        output = Path(work) / "avatar.png"
        try:
            info = convert("-g", "pixelHeight", "-g", "pixelWidth", source)
            dims = re.findall(rb"^\s*pixel(?:Height|Width): (\d+)\s*$", info, re.M)
            if len(dims) != 2 or min(map(int, dims)) < 1:
                raise ValueError
            side = str(min(map(int, dims)))
            convert("-c", side, side, "-s", "format", "png", source, "--out", cropped)
            convert("-z", "256", "256", "-s", "format", "png", cropped, "--out", output)
            raw = output.read_bytes()
            if not raw.startswith(b"\x89PNG\r\n\x1a\n") or raw[12:24] != b"IHDR" + (256).to_bytes(4, "big") * 2:
                raise ValueError
            # sips 可能携带原图的 eXIf、文本、色彩配置或动画块，只保留静态 PNG 所需块。
            png = bytearray(raw[:8])
            offset = 8
            while offset + 12 <= len(raw):
                end = offset + int.from_bytes(raw[offset:offset + 4], "big") + 12
                kind = raw[offset + 4:offset + 8]
                if end > len(raw):
                    raise ValueError
                if kind in (b"IHDR", b"PLTE", b"tRNS", b"IDAT", b"IEND"):
                    png.extend(raw[offset:end])
                if kind == b"IEND":
                    break
                offset = end
            else:
                raise ValueError
        except (subprocess.SubprocessError, OSError, ValueError) as error:
            raise ValueError("无法解码或转换头像，请选择有效图片") from error
        target = directory / (hashlib.sha256(png).hexdigest() + ".png")
        if not target.is_file():
            output.write_bytes(png)
            output.replace(target)
        return str(target)
