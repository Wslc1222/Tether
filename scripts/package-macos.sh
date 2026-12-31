#!/bin/bash
set -euo pipefail

usage() {
    cat <<EOF
用法: $0 [--install] [--archive <输出.zip路径>]

选项:
  --install              将已签名的 Tether.app 安装到 /Applications/Tether.app
  --archive <输出路径>    打包已签名的 Tether.app 为 zip 归档并校验完整性与强签名
                         （可与 --install 同用，复用同一份构建与签名产物）
  -h, --help             显示此帮助信息

环境变量:
  TETHER_SKIP_TARGET_PRUNE=1  --install 完成后跳过自动修剪过期 debug 构建缓存
EOF
}

install_mode=0
archive_mode=0
archive_path=""

while [[ $# -gt 0 ]]; do
    case "$1" in
        --install)
            install_mode=1
            shift
            ;;
        --archive)
            if [[ $# -lt 2 || -z "$2" ]]; then
                printf '错误: --archive 需要指定输出 .zip 路径。\n' >&2
                usage >&2
                exit 2
            fi
            archive_mode=1
            archive_path="$2"
            shift 2
            ;;
        --archive=*)
            archive_path="${1#--archive=}"
            if [[ -z "$archive_path" ]]; then
                printf '错误: --archive 需要指定输出 .zip 路径。\n' >&2
                usage >&2
                exit 2
            fi
            archive_mode=1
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

if [[ "$(uname -s)" != Darwin ]]; then
    printf '请在 macOS 上运行此脚本。\n' >&2
    exit 1
fi

if [[ $archive_mode -eq 1 ]]; then
    # 在切换目录前将相对路径解析为基于调用目录的绝对路径。
    archive_path=$(python3 -c 'import os, sys; print(os.path.abspath(sys.argv[1]))' "$archive_path")
fi

cd -- "$(dirname "$0")/.."

# 单源读取版本号：来自根 Cargo.toml 的 [workspace.package].version。
short_version=$(python3 - <<'PY'
import re, sys
from pathlib import Path

content = Path("Cargo.toml").read_text(encoding="utf-8")
version = None
try:
    import tomllib
    data = tomllib.loads(content)
    version = data.get("workspace", {}).get("package", {}).get("version")
except ImportError:
    in_section = False
    for line in content.splitlines():
        stripped = line.strip()
        if stripped.startswith("["):
            in_section = (stripped == "[workspace.package]")
            continue
        if in_section:
            m = re.match(r'^version\s*=\s*"([^"]+)"', stripped)
            if m:
                version = m.group(1)
                break

if not isinstance(version, str) or not version.strip():
    print("无法从 Cargo.toml 的 [workspace.package] 解析 version。", file=sys.stderr)
    sys.exit(1)
print(version.strip())
PY
)

# 单源读取构建号：优先 TETHER_VERSION_CODE，缺省读取根目录 BUILD_NUMBER。
version_code=$(python3 - <<'PYCODE'
import os, re, sys
from pathlib import Path

value = os.environ.get("TETHER_VERSION_CODE")
if value is None:
    path = Path("BUILD_NUMBER")
    if not path.is_file():
        sys.exit("错误: 未设置 TETHER_VERSION_CODE 且找不到根目录 BUILD_NUMBER 文件。")
    value = re.sub(r"\r?\n\Z", "", path.read_bytes().decode("utf-8"))
if not re.fullmatch(r"[1-9][0-9]{0,15}", value) or int(value) > 9007199254740991:
    sys.exit("错误: TETHER_VERSION_CODE / BUILD_NUMBER 必须是单行正整数，且不超过 9007199254740991。")
print(value)
PYCODE
)

printf '版本: %s (构建号: %s)\n' "$short_version" "$version_code"

# 使用 Cargo 报告的路径，兼容自定义的构建目录。
binary=$(
    MACOSX_DEPLOYMENT_TARGET=14.0 TETHER_VERSION_CODE="$version_code" \
        TETHER_DEFAULT_UPDATE_URL="${TETHER_DEFAULT_UPDATE_URL:-}" \
        cargo build --release -p tether-app --message-format=json-render-diagnostics |
        python3 -c '
import json
import sys

for line in sys.stdin:
    message = json.loads(line)
    if message["reason"] == "compiler-artifact" and message["target"]["name"] == "tether-app":
        if message.get("executable"):
            print(message["executable"])
'
)
if [[ ! -x "$binary" ]]; then
    printf 'Cargo 构建结果中找不到 tether-app 二进制。\n' >&2
    exit 1
fi

app=dist/Tether.app
tmp_archive=""
verify_dir=""
if [[ $install_mode -eq 1 || $archive_mode -eq 1 ]]; then
    staging_dir=$(mktemp -d "${TMPDIR:-/tmp}/tether-package-macos.XXXXXX")
else
    mkdir -p dist
    staging_dir=$(mktemp -d dist/.package-macos.XXXXXX)
fi
cleanup() {
    rm -rf "$staging_dir"
    if [[ -n "$verify_dir" ]]; then
        rm -rf "$verify_dir"
    fi
    if [[ -n "$tmp_archive" && -e "$tmp_archive" ]]; then
        rm -f "$tmp_archive"
    fi
}
trap cleanup EXIT
staged_app="$staging_dir/Tether.app"
contents="$staged_app/Contents"
mkdir -p "$contents/MacOS" "$contents/Resources/plugins"

install -m 755 "$binary" "$contents/MacOS/tether-app"
rsync -a --exclude='__pycache__/' --exclude='*.py[co]' --exclude='.pytest_cache/' \
    --exclude='.DS_Store' --exclude='.AppleDouble/' --exclude='._*' \
    --exclude='/hello-status/' --exclude='/hello-webview/' \
    plugins/ "$contents/Resources/plugins/"

# 在暂存目录覆盖开发时的旧桥接程序，不改动源码树。
bridge_binary=$(
    MACOSX_DEPLOYMENT_TARGET=14.0 cargo build --release --manifest-path mobile/bridge/Cargo.toml --message-format=json-render-diagnostics |
        python3 -c '
import json, sys
for line in sys.stdin:
    message = json.loads(line)
    if message.get("executable") and message["target"]["name"] == "tether-mobile-bridge":
        print(message["executable"])
'
)
install -m 755 "$bridge_binary" "$contents/Resources/plugins/mobile-bridge/tether-mobile-bridge"

# 使用 CoreGraphics 绘制各尺寸，并将 PNG 图层写入同一个 ICNS 容器。
swift -module-cache-path "$staging_dir/module-cache" - "$contents/Resources/AppIcon.icns" <<'SWIFT'
import CoreGraphics
import Foundation
import ImageIO

func icnsChunk(_ tag: String, payload: Data) -> Data {
    var chunk = Data(tag.utf8)
    var length = UInt32(payload.count + 8).bigEndian
    withUnsafeBytes(of: &length) { chunk.append(contentsOf: $0) }
    chunk.append(payload)
    return chunk
}

let colorSpace = CGColorSpace(name: CGColorSpace.sRGB)!
let background = CGPath(
    roundedRect: CGRect(x: 56, y: 56, width: 912, height: 912),
    cornerWidth: 208, cornerHeight: 208, transform: nil
)
let colors = [
    CGColor(srgbRed: 0.16, green: 0.21, blue: 0.29, alpha: 1),
    CGColor(srgbRed: 0.07, green: 0.09, blue: 0.14, alpha: 1),
]
let gradient = CGGradient(colorsSpace: colorSpace, colors: colors as CFArray, locations: nil)!
let mark = CGColor(srgbRed: 0.56, green: 0.95, blue: 0.87, alpha: 1)

let iconSizes = [
    (16, "icp4", "ic11"),
    (32, "icp5", "ic12"),
    (128, "ic07", "ic13"),
    (256, "ic08", "ic14"),
    (512, "ic09", "ic10"),
]
var images = Data()
for (size, standard, retina) in iconSizes {
    for (scale, tag) in [(1, standard), (2, retina)] {
        let pixels = size * scale
        let context = CGContext(
            data: nil, width: pixels, height: pixels, bitsPerComponent: 8,
            bytesPerRow: 0, space: colorSpace,
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
        )!
        let ratio = CGFloat(pixels) / 1024
        context.scaleBy(x: ratio, y: ratio)
        context.saveGState()
        context.addPath(background)
        context.clip()
        context.drawLinearGradient(
            gradient, start: CGPoint(x: 56, y: 968), end: CGPoint(x: 968, y: 56),
            options: [.drawsBeforeStartLocation, .drawsAfterEndLocation]
        )
        context.restoreGState()

        context.addPath(background)
        context.setStrokeColor(CGColor(srgbRed: 0.78, green: 0.86, blue: 0.97, alpha: 0.18))
        context.setLineWidth(4)
        context.strokePath()

        context.setStrokeColor(mark)
        context.setFillColor(mark)
        context.setLineWidth(66)
        context.setLineCap(.round)
        context.strokeEllipse(in: CGRect(x: 439, y: 632, width: 146, height: 146))
        context.move(to: CGPoint(x: 512, y: 632))
        context.addLine(to: CGPoint(x: 512, y: 320))
        context.move(to: CGPoint(x: 320, y: 469))
        context.addCurve(
            to: CGPoint(x: 704, y: 469),
            control1: CGPoint(x: 320, y: 270), control2: CGPoint(x: 704, y: 270)
        )
        context.strokePath()
        for x in [272, 656] {
            context.fillEllipse(in: CGRect(x: x, y: 421, width: 96, height: 96))
        }

        let png = NSMutableData()
        let destination = CGImageDestinationCreateWithData(
            png as CFMutableData, "public.png" as CFString, 1, nil
        )!
        CGImageDestinationAddImage(destination, context.makeImage()!, nil)
        guard CGImageDestinationFinalize(destination) else {
            fatalError("无法生成 \(pixels) × \(pixels) 图标")
        }
        images.append(icnsChunk(tag, payload: png as Data))
    }
}
try icnsChunk("icns", payload: images).write(to: URL(fileURLWithPath: CommandLine.arguments[1]))
SWIFT

cat > "$contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleIdentifier</key>
    <string>dev.tether.app</string>
    <key>CFBundleName</key>
    <string>Tether</string>
    <key>CFBundleDisplayName</key>
    <string>Tether</string>
    <key>CFBundleExecutable</key>
    <string>tether-app</string>
    <key>CFBundleIconFile</key>
    <string>AppIcon</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleVersion</key>
    <string>0.1.0</string>
    <key>CFBundleShortVersionString</key>
    <string>0.1.0</string>
    <key>LSMinimumSystemVersion</key>
    <string>14.0</string>
    <key>NSLocalNetworkUsageDescription</key>
    <string>发现附近的手机，邀请配对并通过局域网加密直连这台 Mac。</string>
    <key>NSBonjourServices</key>
    <array>
        <string>_tether-mobile._tcp</string>
        <string>_tether-phone._tcp</string>
    </array>
    <key>NSHighResolutionCapable</key>
    <true/>
    <key>NSSupportsAutomaticGraphicsSwitching</key>
    <true/>
</dict>
</plist>
PLIST

plutil -replace CFBundleVersion -string "$version_code" "$contents/Info.plist"
plutil -replace CFBundleShortVersionString -string "$short_version" "$contents/Info.plist"
plutil -lint "$contents/Info.plist"

identities=$(security find-identity -v -p codesigning 2>/dev/null || true)
requested_identity=${TETHER_CODESIGN_IDENTITY:-}
sign_identity=""

if [[ $archive_mode -eq 1 ]]; then
    # P0-1 强签名守卫：发布归档模式禁止 ad-hoc 或非 Apple 签名证书。
    if [[ "$requested_identity" == "-" ]]; then
        printf '错误: 发布归档模式 (--archive) 禁止使用 ad-hoc 签名 (-)。\n' >&2
        exit 1
    fi
    sign_identity=$(python3 - "$requested_identity" "$identities" <<'PY'
import re, sys

requested = sys.argv[1].strip()
pattern = re.compile(r'^\s*\d+\)\s+([0-9A-Fa-f]{40})\s+"([^"]+)"\s*$')
entries = []
for line in sys.argv[2].splitlines():
    m = pattern.match(line)
    if m:
        entries.append((m.group(1), m.group(2)))

def is_apple_identity(name: str) -> bool:
    return name.startswith("Developer ID Application:") or name.startswith("Apple Development:")

if requested:
    matches = [
        (sha, name) for sha, name in entries
        if sha.lower() == requested.lower() or name == requested
    ]
    if not matches:
        print(f"错误: 指定的 TETHER_CODESIGN_IDENTITY ({requested}) 不在有效签名身份列表中。", file=sys.stderr)
        sys.exit(1)
    sha, name = matches[0]
    if not is_apple_identity(name):
        print(
            f"错误: 发布归档模式 (--archive) 仅允许 Developer ID Application 或 Apple Development 证书（当前: {name}）。",
            file=sys.stderr,
        )
        sys.exit(1)
    print(sha)
else:
    developer = [sha for sha, name in entries if name.startswith("Developer ID Application:")]
    development = [sha for sha, name in entries if name.startswith("Apple Development:")]
    if developer:
        print(developer[0])
    elif development:
        print(development[0])
    else:
        print(
            "错误: 发布归档模式 (--archive) 未找到有效的 Developer ID Application 或 Apple Development 签名证书，禁止回退到 ad-hoc 或其他自签证书。",
            file=sys.stderr,
        )
        sys.exit(1)
PY
)
    printf '发布归档模式：使用 Apple 证书签名。\n'
else
    sign_identity="$requested_identity"
    if [[ -z "$sign_identity" ]]; then
        sign_identity=$(awk '
            $1 ~ /^[0-9]+\)$/ && length($2) == 40 && $2 ~ /^[[:xdigit:]]+$/ {
                if (first == "") first = $2
                if ($0 ~ /"Developer ID Application:/ && developer == "") developer = $2
                if ($0 ~ /"Apple Development:/ && development == "") development = $2
            }
            END {
                if (developer != "") print developer
                else if (development != "") print development
                else print first
            }
        ' <<< "$identities")
    fi
    case "$sign_identity" in
        '')
            sign_identity=-
            printf '未找到有效签名证书，回退为 ad-hoc 签名。\n'
            ;;
        -) printf '使用显式指定的 ad-hoc 签名。\n' ;;
        *) printf '使用证书签名。\n' ;;
    esac
fi

codesign --force --deep --sign "$sign_identity" "$staged_app"
codesign --verify --deep --strict "$staged_app"

if [[ $archive_mode -eq 1 ]]; then
    codesign_info=$(codesign -dv --verbose=4 "$staged_app" 2>&1)
    team_id=$(awk -F= '/^TeamIdentifier=/{print $2; exit}' <<< "$codesign_info")
    if [[ -z "$team_id" || "$team_id" == "not set" ]]; then
        printf '错误: 发布归档模式 (--archive) 签名校验失败，TeamIdentifier 无效 (%s)。\n' "${team_id:-空}" >&2
        exit 1
    fi
    printf '强签名校验通过 (TeamIdentifier=%s)。\n' "$team_id"

    archive_dir=$(dirname "$archive_path")
    mkdir -p "$archive_dir"
    tmp_archive=$(mktemp "$archive_dir/.tether-archive.XXXXXX")
    ditto -c -k --sequesterRsrc --keepParent "$staged_app" "$tmp_archive"

    verify_dir=$(mktemp -d "${TMPDIR:-/tmp}/tether-verify-archive.XXXXXX")
    ditto -x -k "$tmp_archive" "$verify_dir"
    codesign --verify --deep --strict "$verify_dir/Tether.app"
    rm -rf "$verify_dir"
    verify_dir=""

    mv -f "$tmp_archive" "$archive_path"
    tmp_archive=""
    printf '已生成并校验归档 %s\n' "$archive_path"
fi

lsregister=/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister

if [[ $install_mode -eq 1 ]]; then
    install_path=/Applications/Tether.app
    rsync -a --delete --checksum "$staged_app/" "$install_path/"
    codesign --verify --deep --strict "$install_path"
    if [[ -e "$app" ]]; then
        if [[ -x "$lsregister" ]]; then
            "$lsregister" -u "$PWD/$app" 2>/dev/null || true
        fi
        rm -rf "$app"
        rmdir dist 2>/dev/null || true
    fi
    if [[ -x "$lsregister" ]]; then
        "$lsregister" -f "$install_path" 2>/dev/null || true
    fi
    printf '已安装到 %s\n' "$install_path"
    if [[ "${TETHER_SKIP_TARGET_PRUNE:-0}" != "1" && -x ./scripts/prune-target.sh ]]; then
        ./scripts/prune-target.sh --quiet || printf '警告: 自动清理过期 Cargo 构建缓存失败，不影响已完成的安装。\n' >&2
    fi
elif [[ $archive_mode -eq 0 ]]; then
    rm -rf "$app"
    mv "$staged_app" "$app"
    printf '已生成 %s\n' "$app"
fi
