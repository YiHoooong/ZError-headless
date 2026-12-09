#!/usr/bin/env bash
# ZError 纯 Rust 无头裸跑脚本（不依赖 Docker / Xvfb / Openbox / WebKit）
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
BIN="${ZERROR_BIN:-${ROOT_DIR}/src-tauri/target/release/zerror}"
DIST="${ZERROR_HEADLESS_DIST:-${ROOT_DIR}/dist}"
PORT="${ZERROR_HEADLESS_PORT:-8080}"
HOST="${ZERROR_HEADLESS_HOST:-0.0.0.0}"
DATA_DIR="${ZERROR_DATA_DIR:-${HOME}}"

if [ ! -x "${BIN}" ]; then
  echo "[headless-bare] 未找到二进制: ${BIN}"
  echo "[headless-bare] 请先执行: make bare-build"
  exit 1
fi

if [ ! -f "${DIST}/index.html" ]; then
  echo "[headless-bare] 未找到前端产物: ${DIST}/index.html"
  echo "[headless-bare] 请先执行: make bare-build"
  exit 1
fi

export HOME="${DATA_DIR}"
export ZERROR_HEADLESS=1
export ZERROR_HEADLESS_PORT="${PORT}"
export ZERROR_HEADLESS_HOST="${HOST}"
export ZERROR_HEADLESS_DIST="${DIST}"

echo "[headless-bare] 启动中..."
echo "[headless-bare] WebUI: http://${HOST}:${PORT}/"
echo "[headless-bare] 数据目录: ${HOME}"
exec "${BIN}" "$@"
