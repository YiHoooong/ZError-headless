#!/usr/bin/env bash
# ZError headless 容器入口：虚拟显示 + 会话总线 + 已解锁的密钥环 + 应用本体。
set -euo pipefail

PORT="${ZERROR_HEADLESS_PORT:-8080}"
WIDTH="${ZERROR_SCREEN_WIDTH:-1920}"
DEPTH="${ZERROR_SCREEN_DEPTH:-24}"

mkdir -p "${HOME}" "${XDG_RUNTIME_DIR}"
chmod 700 "${XDG_RUNTIME_DIR}" || true

log() { printf '[headless] %s\n' "$*"; }

# ---------------------------------------------------------------- D-Bus
# secret-tool 与 gnome-keyring 必须共用同一个会话总线。
if [ -z "${DBUS_SESSION_BUS_ADDRESS:-}" ]; then
  eval "$(dbus-launch --sh-syntax)"
  export DBUS_SESSION_BUS_ADDRESS DBUS_SESSION_BUS_PID
  log "会话总线 ${DBUS_SESSION_BUS_ADDRESS}"
fi

# ---------------------------------------------------------------- 密钥环
# 模型密钥、网站密码由 libsecret 保管，容器里靠 gnome-keyring 提供 Secret Service。
KEYRING_PASSWORD="${KEYRING_PASSWORD:-zerror}"
printf '%s' "${KEYRING_PASSWORD}" | gnome-keyring-daemon --unlock --components=secrets >/dev/null 2>&1 || true
# --unlock 不带 --start 时不会打印环境变量，用一次真实读写确认服务可用
if printf 'ok' | secret-tool store --label zerror-probe zerror-probe headless >/dev/null 2>&1 \
   && [ "$(secret-tool lookup zerror-probe headless 2>/dev/null)" = "ok" ]; then
  log "密钥环已解锁"
else
  log "警告：密钥环未解锁，保存模型密钥会失败（可用 KEYRING_PASSWORD 指定口令）"
fi

# ---------------------------------------------------------------- 显示
XSOCKET="/tmp/.X11-unix/X${DISPLAY#:}"
if [ ! -S "${XSOCKET}" ]; then
  log "启动 Xvfb ${DISPLAY} ${WIDTH}x1080x${DEPTH}"
  Xvfb "${DISPLAY}" -screen 0 "${WIDTH}x1080x${DEPTH}" -nolisten tcp >/tmp/xvfb.log 2>&1 &
  for _ in $(seq 1 50); do
    [ -S "${XSOCKET}" ] && break
    sleep 0.2
  done
fi

# 没有窗口管理器时 GTK 窗口可能不被 map，WebKit 会把页面当成不可见
if ! pgrep -x openbox >/dev/null 2>&1; then
  openbox >/tmp/openbox.log 2>&1 &
  sleep 0.5
fi

# ---------------------------------------------------------------- 应用
export ZERROR_HEADLESS=1
export ZERROR_HEADLESS_PORT="${PORT}"
export ZERROR_HEADLESS_DIST="${ZERROR_HEADLESS_DIST:-/opt/zerror/dist}"
# 容器内没有用户命名空间，WebKit 的沙箱在这里起不来。
export WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS="${WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS:-1}"
export WEBKIT_DISABLE_COMPOSITING_MODE="${WEBKIT_DISABLE_COMPOSITING_MODE:-1}"

log "WebUI 端口 ${PORT}，数据目录 ${HOME}"
exec /opt/zerror/zerror "$@"
