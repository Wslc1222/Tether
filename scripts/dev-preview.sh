#!/bin/bash
set -euo pipefail

usage() {
    cat <<'EOF'
用法: ./scripts/dev-preview.sh [选项]

以完全隔离的沙箱环境直接启动已编译的 tether-app（不打包 .app、不污染正式数据与插件配置），
适用于插件开发调试、界面预览和 AI 自动验收。

选项:
  --plugin <名称或路径>      仅加载指定插件（可重复传入）；名称会查找 plugins/<名称>
  --plugins-dir <目录>       指定 TETHER_PLUGINS_DIR（默认使用仓库 plugins/，与 --plugin 互斥）
  --view <视图>              设置 TETHER_INITIAL_VIEW（command | bot_web | plugins | settings）
  --open-plugins             启动时自动展开右侧插件面板（TETHER_OPEN_PLUGINS=1）
  --debug                    使用 target/debug/tether-app（不存在时自动构建）
  --release                  使用 target/release/tether-app（不存在时自动构建）
  --build, -b                启动前强制重新编译对应版本的 tether-app
  --sandbox <目录>           复用指定沙箱目录（退出时不删除）
  --keep-sandbox             保留自动创建的临时沙箱目录，便于排查数据库与插件状态
  --use-keychain             使用真实 macOS Keychain（默认使用内存密钥存储）
  --print-env                仅打印解析后的二进制路径与环境变量，不启动窗口
  -h, --help                 显示本帮助
EOF
}

die() {
    printf '错误: %s\n' "$*" >&2
    exit 1
}

repo_root="$(cd -- "$(dirname "$0")/.." && pwd)"
cd -- "$repo_root"

mode="auto"
force_build=0
initial_view="command"
open_plugins=0
custom_plugins_dir=""
sandbox_dir=""
keep_sandbox=0
use_keychain=0
print_env=0
selected_plugins=()

while [[ $# -gt 0 ]]; do
    case "$1" in
        --plugin)
            [[ $# -ge 2 ]] || die "--plugin 需要参数"
            selected_plugins+=("$2")
            shift 2
            ;;
        --plugins-dir)
            [[ $# -ge 2 ]] || die "--plugins-dir 需要参数"
            custom_plugins_dir="$2"
            shift 2
            ;;
        --view)
            [[ $# -ge 2 ]] || die "--view 需要参数"
            initial_view="$2"
            shift 2
            ;;
        --open-plugins)
            open_plugins=1
            shift
            ;;
        --debug)
            [[ "$mode" != "release" ]] || die "--debug 与 --release 不能同时指定"
            mode="debug"
            shift
            ;;
        --release)
            [[ "$mode" != "debug" ]] || die "--debug 与 --release 不能同时指定"
            mode="release"
            shift
            ;;
        --build|-b)
            force_build=1
            shift
            ;;
        --sandbox)
            [[ $# -ge 2 ]] || die "--sandbox 需要参数"
            sandbox_dir="$2"
            keep_sandbox=1
            shift 2
            ;;
        --keep-sandbox)
            keep_sandbox=1
            shift
            ;;
        --use-keychain)
            use_keychain=1
            shift
            ;;
        --print-env)
            print_env=1
            shift
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        *)
            die "未知参数: $1（运行 --help 查看用法）"
            ;;
    esac
done

case "$initial_view" in
    command|bot_web|bot-web|brain_web|brain-web|web|plugins|bridge|settings) ;;
    *)
        die "不支持的 --view 值: $initial_view（可选: command | bot_web | plugins | settings）"
        ;;
esac

if [[ ${#selected_plugins[@]} -gt 0 && -n "$custom_plugins_dir" ]]; then
    die "--plugin 与 --plugins-dir 不能同时使用"
fi

find_cargo() {
    if command -v cargo >/dev/null 2>&1; then
        command -v cargo
    elif [[ -x "${HOME:-}/.cargo/bin/cargo" ]]; then
        printf '%s\n' "${HOME}/.cargo/bin/cargo"
    else
        die "找不到 cargo，请先安装 Rust 工具链或配置 PATH"
    fi
}

abs_dir() {
    local target="$1"
    [[ -d "$target" ]] || die "目录不存在: $target"
    (cd -- "$target" && pwd)
}

resolve_plugin_dir() {
    local spec="$1"
    local candidate=""
    if [[ -d "$spec" ]]; then
        candidate="$spec"
    elif [[ -d "$repo_root/plugins/$spec" ]]; then
        candidate="$repo_root/plugins/$spec"
    else
        die "找不到插件目录: $spec（未匹配路径或 plugins/$spec）"
    fi
    local resolved
    resolved="$(abs_dir "$candidate")"
    [[ -f "$resolved/plugin.toml" ]] || die "插件目录缺少 plugin.toml: $resolved"
    printf '%s\n' "$resolved"
}

target_dir="${CARGO_TARGET_DIR:-$repo_root/target}"
debug_bin="$target_dir/debug/tether-app"
release_bin="$target_dir/release/tether-app"

build_target=""
binary=""

case "$mode" in
    auto)
        if [[ $force_build -eq 1 ]]; then
            build_target="debug"
            binary="$debug_bin"
        elif [[ -x "$release_bin" && -x "$debug_bin" ]]; then
            if [[ "$release_bin" -nt "$debug_bin" ]]; then
                binary="$release_bin"
            else
                binary="$debug_bin"
            fi
        elif [[ -x "$release_bin" ]]; then
            binary="$release_bin"
        elif [[ -x "$debug_bin" ]]; then
            binary="$debug_bin"
        else
            build_target="debug"
            binary="$debug_bin"
        fi
        ;;
    debug)
        binary="$debug_bin"
        if [[ $force_build -eq 1 || ! -x "$binary" ]]; then
            build_target="debug"
        fi
        ;;
    release)
        binary="$release_bin"
        if [[ $force_build -eq 1 || ! -x "$binary" ]]; then
            build_target="release"
        fi
        ;;
esac

if [[ -n "$build_target" ]]; then
    cargo_bin="$(find_cargo)"
    if [[ "$build_target" == "release" ]]; then
        printf '[dev-preview] 构建 release 版本 tether-app...\n' >&2
        MACOSX_DEPLOYMENT_TARGET=14.0 "$cargo_bin" build --release -p tether-app
    else
        printf '[dev-preview] 构建 debug 版本 tether-app...\n' >&2
        "$cargo_bin" build -p tether-app
    fi
fi

[[ -x "$binary" ]] || die "找不到可执行的 tether-app 二进制: $binary"

auto_sandbox=0
if [[ -z "$sandbox_dir" ]]; then
    tmp_root="${TMPDIR:-/tmp}"
    tmp_root="${tmp_root%/}"
    sandbox_dir="$(mktemp -d "$tmp_root/tether-preview.XXXXXX")"
    auto_sandbox=1
else
    mkdir -p "$sandbox_dir"
    sandbox_dir="$(abs_dir "$sandbox_dir")"
fi

cleanup() {
    if [[ $auto_sandbox -eq 1 && $keep_sandbox -eq 0 && -d "$sandbox_dir" ]]; then
        rm -rf "$sandbox_dir"
    fi
}
trap cleanup EXIT

if [[ ${#selected_plugins[@]} -gt 0 ]]; then
    plugins_dir="$sandbox_dir/plugins"
    rm -rf "$plugins_dir"
    mkdir -p "$plugins_dir"
    for spec in "${selected_plugins[@]}"; do
        src_dir="$(resolve_plugin_dir "$spec")"
        link_name="$(basename "$src_dir")"
        [[ ! -e "$plugins_dir/$link_name" ]] || die "重复的插件目录名: $link_name"
        ln -s "$src_dir" "$plugins_dir/$link_name"
    done
elif [[ -n "$custom_plugins_dir" ]]; then
    plugins_dir="$(abs_dir "$custom_plugins_dir")"
else
    plugins_dir="$repo_root/plugins"
fi

db_path="$sandbox_dir/tether.db"
plugin_settings_path="$sandbox_dir/plugin-settings.json"
bots_config_path="$sandbox_dir/bots.json"

env_args=(
    "TETHER_PLUGINS_DIR=$plugins_dir"
    "TETHER_PREFS_ISOLATED=1"
    "TETHER_DB_PATH=$db_path"
    "TETHER_UPDATE_CONFIG_PATH=$sandbox_dir/updater.json"
    "TETHER_UPDATE_CACHE_DIR=$sandbox_dir/updates"
    "TETHER_PLUGIN_SETTINGS_PATH=$plugin_settings_path"
    "TETHER_BOTS_CONFIG_PATH=$bots_config_path"
    "TETHER_INITIAL_VIEW=$initial_view"
)
if [[ $open_plugins -eq 1 ]]; then
    env_args+=("TETHER_OPEN_PLUGINS=1")
fi
if [[ $use_keychain -eq 1 ]]; then
    unset TETHER_SECRET_STORE
else
    env_args+=("TETHER_SECRET_STORE=memory")
fi

if [[ $print_env -eq 1 ]]; then
    printf 'TETHER_BIN=%s\n' "$binary"
    printf 'TETHER_SANDBOX_DIR=%s\n' "$sandbox_dir"
    printf '%s\n' "${env_args[@]}"
    exit 0
fi

printf '[dev-preview] 二进制: %s\n' "$binary" >&2
printf '[dev-preview] 插件目录: %s\n' "$plugins_dir" >&2
printf '[dev-preview] 沙箱目录: %s\n' "$sandbox_dir" >&2
if [[ -z "$build_target" ]]; then
    printf '[dev-preview] 提示: 已复用现有二进制（改动 Rust 代码后请加 --build 重新编译）\n' >&2
fi

if [[ $auto_sandbox -eq 1 && $keep_sandbox -eq 0 ]]; then
    env "${env_args[@]}" "$binary" &
    child_pid=$!
    trap 'kill "$child_pid" 2>/dev/null || true' INT TERM
    wait "$child_pid"
else
    exec env "${env_args[@]}" "$binary"
fi
