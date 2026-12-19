#!/usr/bin/env bash
# Build the bot in release mode, then start it.
#   ./script.sh          build + run
#   ./script.sh build    build only
set -euo pipefail

cd "$(dirname "$(readlink -f "$0")")"
BIN="target/release/status-discord-bot"

# Rust toolchain
if ! command -v cargo >/dev/null 2>&1; then
    if [ -f "$HOME/.cargo/env" ]; then
        # shellcheck disable=SC1091
        . "$HOME/.cargo/env"
    else
        echo "[!] cargo not found. Install Rust: https://rustup.rs" >&2
        echo "    curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh" >&2
        exit 1
    fi
fi

echo "[*] Building (release)…"
cargo build --release

[ "${1:-}" = "build" ] && { echo "[*] Built: $BIN"; exit 0; }

# ICMP ping needs either unprivileged ping sockets, root, or CAP_NET_RAW.
can_ping_unprivileged() {
    local range gid
    range=$(cat /proc/sys/net/ipv4/ping_group_range 2>/dev/null) || return 1
    read -r lo hi <<<"$range"
    for gid in $(id -G); do
        [ "$gid" -ge "$lo" ] && [ "$gid" -le "$hi" ] && return 0
    done
    return 1
}

# RackLine mode (rackline.url set in config.json) sends no ping.
rackline_mode() {
    [ -f config.json ] && grep -Eq '"url"[[:space:]]*:[[:space:]]*"[^"]+"' config.json
}

if ! rackline_mode && [ "$(id -u)" -ne 0 ] && ! can_ping_unprivileged; then
    if command -v getcap >/dev/null 2>&1 && getcap "$BIN" | grep -q cap_net_raw; then
        :
    elif command -v setcap >/dev/null 2>&1 && command -v sudo >/dev/null 2>&1; then
        echo "[*] Giving the binary CAP_NET_RAW so it can ping (sudo)…"
        sudo setcap cap_net_raw+ep "$BIN"
    else
        echo "[!] This user cannot send ICMP pings. Run as root, or allow it with:" >&2
        echo "    sudo setcap cap_net_raw+ep $BIN" >&2
    fi
fi

echo "[*] Starting the bot…"
exec "$BIN"
