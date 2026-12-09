#!/usr/bin/env bash
# ZError 纯 Rust 无头容器入口：会话总线 + 密钥环 + 应用本体（无 Xvfb / Openbox / WebKit）。
set -euo pipefail

PORT="${ZERROR_HEADLESS_PORT:-8080}"
mkdir -p "${HOME}" "${XDG_RUNTIME_DIR}"
chmod 700 "${XDG_RUNTIME_DIR}" || true

log() { printf '[headless-pure] %s\n' "$*"; }

if [ -z "${DBUS_SESSION_BUS_ADDRESS:-}" ]; then
  eval "$(dbus-launch --sh-syntax)"
  export DBUS_SESSION_BUS_ADDRESS DBUS_SESSION_BUS_PID
fi

KEYRING_PASSWORD="${KEYRING_PASSWORD:-zerror}"
printf '%s' "${KEYRING_PASSWORD}" | gnome-keyring-daemon --unlock --components=secrets >/dev/null 2>&1 || true
if printf 'ok' | secret-tool store --label zerror-probe zerror-probe headless >/dev/null 2>&1 \
   && [ "$(secret-tool lookup zerror-probe headless 2>/dev/null)" = "ok" ]; then
  log "密钥环已解锁"
else
  log "警告：密钥环未解锁（可用 KEYRING_PASSWORD 指定口令）"
fi

export ZERROR_HEADLESS=1
export ZERROR_HEADLESS_PORT="${PORT}"
export ZERROR_HEADLESS_DIST="${ZERROR_HEADLESS_DIST:-/opt/zerror/dist}"

log "WebUI 端口 ${PORT}，数据目录 ${HOME}"
exec /opt/zerror/zerror "$@"
