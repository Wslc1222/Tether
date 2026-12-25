#!/bin/bash
set -euo pipefail

if [[ $# -gt 1 || ( $# -eq 1 && "$1" != --install ) ]]; then
    printf '用法 %s [--install]\n' "$0" >&2
    exit 2
fi
if [[ "$(uname -s)" != Darwin ]]; then
    printf '请在 macOS 上运行此脚本。\n' >&2
    exit 1
fi

cd -- "$(dirname "$0")/.."

# 使用 Cargo 报告的路径，兼容自定义的构建目录。
binary=$(
    MACOSX_DEPLOYMENT_TARGET=14.0 cargo build --release -p tether-app --message-format=json-render-diagnostics |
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
install_mode=0
if [[ $# -eq 1 ]]; then
    install_mode=1
fi
if [[ $install_mode -eq 1 ]]; then
    staging_dir=$(mktemp -d "${TMPDIR:-/tmp}/tether-package-macos.XXXXXX")
else
    mkdir -p dist
    staging_dir=$(mktemp -d dist/.package-macos.XXXXXX)
fi
trap 'rm -rf "$staging_dir"' EXIT
staged_app="$staging_dir/Tether.app"
contents="$staged_app/Contents"
mkdir -p "$contents/MacOS" "$contents/Resources/plugins"

install -m 755 "$binary" "$contents/MacOS/tether-app"
rsync -a --exclude='__pycache__/' --exclude='*.py[co]' --exclude='.pytest_cache/' \
    --exclude='.DS_Store' --exclude='.AppleDouble/' --exclude='._*' \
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

plutil -lint "$contents/Info.plist"
sign_identity=${TETHER_CODESIGN_IDENTITY:-}
if [[ -z "$sign_identity" ]]; then
    identities=$(security find-identity -v -p codesigning 2>/dev/null || true)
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
codesign --force --deep --sign "$sign_identity" "$staged_app"
codesign --verify --deep --strict "$staged_app"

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
else
    rm -rf "$app"
    mv "$staged_app" "$app"
    printf '已生成 %s\n' "$app"
fi
