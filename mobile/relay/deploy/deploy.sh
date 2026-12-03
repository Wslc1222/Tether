#!/usr/bin/env bash
set +x
set -euo pipefail

if [[ ${1-} == -h || ${1-} == --help ]]; then
    cat <<'HELP'
用法：SSH_HOST=vps.example.com [环境变量] ./deploy.sh [Linux 预编译二进制]

SSH_KEY             私钥路径，省略时使用 SSH 默认配置
SSH_USER            登录用户，省略时使用 SSH 默认配置
SSH_PORT            SSH 端口，省略时使用 SSH 默认配置
RELAY_DOMAIN        中继域名，配置后启用 Caddy 并验证公网 HTTPS
RELAY_ACCESS_TOKEN  中继访问令牌，省略时保留已有配置，设为空则清除

默认上传源码并在 VPS 上使用 Cargo 编译。VPS 需具备 Linux、systemd、curl，
源码模式还需 Rust 1.89 或以上版本及 C 链接器。SSH 用户需为 root 或可执行免密 sudo。
使用 RELAY_DOMAIN 时需安装带 systemd 服务的 Caddy，确保域名解析到 VPS，
且公网可访问 80 和 443 端口。中继本身监听 127.0.0.1:8787。
HELP
    exit 0
fi

if (( $# > 1 )); then
    printf '%s\n' '最多接受一个 Linux 预编译二进制路径。' >&2
    exit 2
fi
: "${SSH_HOST:?请设置 SSH_HOST}"
binary=${1-}
domain=${RELAY_DOMAIN-}
if [[ -n $domain && ! $domain =~ ^[a-zA-Z0-9][a-zA-Z0-9.-]*\.[a-zA-Z0-9]+$ ]]; then
    printf '%s\n' 'RELAY_DOMAIN 必须是域名，例如 relay.example.com。' >&2
    exit 2
fi
if [[ -n $binary && ! -f $binary ]]; then
    printf '找不到二进制文件：%s\n' "$binary" >&2
    exit 2
fi

project_dir=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
ssh_cmd=(ssh -o BatchMode=yes)
if [[ -n ${SSH_KEY-} ]]; then ssh_cmd+=(-i "$SSH_KEY"); fi
if [[ -n ${SSH_USER-} ]]; then ssh_cmd+=(-l "$SSH_USER"); fi
if [[ -n ${SSH_PORT-} ]]; then ssh_cmd+=(-p "$SSH_PORT"); fi
ssh_cmd+=(-- "$SSH_HOST")

stage=$("${ssh_cmd[@]}" 'umask 077; mktemp -d /tmp/tether-relay.XXXXXXXX')
if [[ ! $stage =~ ^/tmp/tether-relay\.[a-zA-Z0-9]{8}$ ]]; then
    printf '%s\n' '无法确定 VPS 的中继部署暂存路径。' >&2
    exit 1
fi
trap '"${ssh_cmd[@]}" "rm -rf -- $stage" >/dev/null 2>&1 || true' EXIT

files=(deploy/tether-relay.service deploy/Caddyfile.example)
if [[ -z $binary ]]; then files+=(Cargo.toml Cargo.lock src); fi
tar -czf - -C "$project_dir" "${files[@]}" |
    "${ssh_cmd[@]}" "tar -xzf - -C '$stage'"
if [[ -n $binary ]]; then
    "${ssh_cmd[@]}" "cat > '$stage/tether-relay'" < "$binary"
fi
if [[ ${RELAY_ACCESS_TOKEN+x} ]]; then
    token=${RELAY_ACCESS_TOKEN//\\/\\\\}
    token=${token//\"/\\\"}
    {
        printf '%s\n' 'RELAY_BIND=127.0.0.1:8787'
        if [[ -n $token ]]; then printf 'RELAY_ACCESS_TOKEN="%s"\n' "$token"; fi
    } | "${ssh_cmd[@]}" "umask 077; cat > '$stage/tether-relay.env'"
fi

"${ssh_cmd[@]}" "bash -s -- '$stage' '$domain'" <<'REMOTE'
set -euo pipefail
cd "$1"
stage=$1
domain=$2
admin=()
if (( EUID != 0 )); then admin=(sudo -n); fi

if [[ ! -f tether-relay ]]; then
    if ! command -v cargo >/dev/null && [[ -r $HOME/.cargo/env ]]; then
        source "$HOME/.cargo/env"
    fi
    CARGO_TARGET_DIR="$stage/target" cargo build --release --locked
    mv target/release/tether-relay tether-relay
fi

if [[ -n $domain ]]; then
    config=/etc/caddy/Caddyfile
    site=/etc/caddy/tether-relay.caddy
    import_line="import $site"
    sed "s/^relay\.example\.com /$domain /" deploy/Caddyfile.example > relay.Caddyfile
    "${admin[@]}" cat "$config" > Caddyfile
    if ! grep -Fxq "$import_line" Caddyfile; then
        printf '\n%s\n' "$import_line" >> Caddyfile
    fi
    # 校验文件位于原配置目录，已有相对 import 仍能解析。
    candidate=$("${admin[@]}" mktemp /etc/caddy/.tether-relay.XXXXXXXX)
    trap '"${admin[@]}" rm -f -- "$candidate"' EXIT
    awk -v original="$import_line" -v replacement="import $stage/relay.Caddyfile" \
        '$0 == original { print replacement; next } { print }' Caddyfile |
        "${admin[@]}" tee "$candidate" >/dev/null
    "${admin[@]}" caddy validate --config "$candidate" --adapter caddyfile
fi

if [[ -f tether-relay.env ]]; then
    "${admin[@]}" install -m 0600 tether-relay.env /etc/tether-relay.env
elif ! "${admin[@]}" test -e /etc/tether-relay.env; then
    printf '%s\n' 'RELAY_BIND=127.0.0.1:8787' > tether-relay.env
    "${admin[@]}" install -m 0600 tether-relay.env /etc/tether-relay.env
fi
"${admin[@]}" install -m 0755 tether-relay /usr/local/bin/tether-relay
"${admin[@]}" install -m 0644 deploy/tether-relay.service /etc/systemd/system/tether-relay.service
"${admin[@]}" systemctl daemon-reload
"${admin[@]}" systemctl enable tether-relay.service
"${admin[@]}" systemctl restart tether-relay.service

check_health() {
    local url=$1 body
    local ok='"ok"[[:space:]]*:[[:space:]]*true'
    local service='"service"[[:space:]]*:[[:space:]]*"tether-relay"'
    body=$(curl --noproxy '*' --fail --silent --show-error --connect-timeout 5 \
        --max-time 10 --retry 10 --retry-all-errors --retry-delay 2 "$url")
    if [[ ! $body =~ $ok || ! $body =~ $service ]]; then
        printf '健康检查返回意外响应：%s\n' "$url" >&2
        return 1
    fi
    printf '%s %s\n' "$url" "$body"
}

check_health http://127.0.0.1:8787/healthz

if [[ -n $domain ]]; then
    "${admin[@]}" install -m 0644 relay.Caddyfile "$site"
    if ! "${admin[@]}" cmp -s Caddyfile "$config"; then
        "${admin[@]}" cp Caddyfile "$config"
    fi
    "${admin[@]}" systemctl enable --now caddy.service
    "${admin[@]}" systemctl reload caddy.service
    check_health "https://$domain/healthz"
fi
REMOTE
