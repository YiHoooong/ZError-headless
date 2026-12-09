# syntax=docker/dockerfile:1.7

# ---------------------------------------------------------------- 前端
FROM node:22-bookworm-slim AS web

WORKDIR /build
COPY package.json package-lock.json ./
RUN npm ci --no-audit --no-fund
COPY . .
RUN npm run build

# ---------------------------------------------------------------- 原生
FROM rust:1.97-bookworm AS native

RUN apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
      libwebkit2gtk-4.1-dev \
      libayatana-appindicator3-dev \
      librsvg2-dev \
      libxdo-dev \
      patchelf \
      pkg-config \
      build-essential \
      libssl-dev \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /build
# Rust 侧有 include_str!("../../src/...") 引用前端源文件，整仓拷入最稳
COPY . .
# tauri-codegen 在编译期把前端打进二进制，dist 必须先就位
COPY --from=web /build/dist ./dist

RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/build/src-tauri/target \
    cargo build --manifest-path src-tauri/Cargo.toml \
      --locked --release --bin zerror --features custom-protocol \
    && strip src-tauri/target/release/zerror -o /tmp/zerror

# ---------------------------------------------------------------- 运行
FROM debian:bookworm-slim

# 字体只需覆盖容器自己栅格化的场景（导出 PDF/图片、页面截图）。
# 浏览器里的界面用客户端字体，跟这里无关。
#   --build-arg CJK_FONT=fonts-noto-cjk   完整 Noto（+92MB，字形最好）
#   --build-arg CJK_FONT=fonts-wqy-microhei  文泉驿（+5MB，默认）
#   --build-arg CJK_FONT=                完全不装（省 5MB，容器内导出会出方块）
ARG CJK_FONT=fonts-wqy-microhei
# 无头容器只需要 swrast 软渲染，GPU 专用驱动（zink/vmwgfx/virtio_gpu/...）可以删。
# 注意 libLLVM 必须留着：swrast 的 llvmpipe 依赖它，删了 WebKit 会 EGL_NOT_INITIALIZED 直接退出。
ARG SLIM_GL=1

ENV DEBIAN_FRONTEND=noninteractive \
    LANG=C.UTF-8 \
    LC_ALL=C.UTF-8

RUN apt-get update && apt-get install -y --no-install-recommends \
      libwebkit2gtk-4.1-0 \
      libayatana-appindicator3-1 \
      librsvg2-2 \
      libxdo3 \
      libgtk-3-0 \
      libssl3 \
      libsecret-1-0 \
      xvfb \
      openbox \
      dbus-x11 \
      gnome-keyring \
      libsecret-tools \
      ca-certificates \
      curl \
      tini \
      fontconfig \
      ${CJK_FONT:+$CJK_FONT} \
    && rm -rf /var/lib/apt/lists/* \
    && if [ "$SLIM_GL" = "1" ]; then \
         find /usr/lib/x86_64-linux-gnu/dri -type f \
           ! -name 'swrast_dri.so' ! -name 'kms_swrast_dri.so' -delete; \
         rm -rf /usr/share/icons/* /usr/share/themes/* /usr/share/poppler/* \
                /usr/share/ghostscript/* /usr/share/iso-codes/* /usr/share/hunspell/* \
                /usr/lib/x86_64-linux-gnu/gstreamer-1.0/*; \
       fi \
    && rm -rf /usr/share/doc/* /usr/share/man/* /usr/share/fonts/type1 /usr/share/fonts/X11 \
    && fc-cache -f >/dev/null 2>&1 || true

COPY --from=native /tmp/zerror /opt/zerror/zerror
COPY --from=web /build/dist /opt/zerror/dist
COPY docker/entrypoint.sh /usr/local/bin/zerror-headless
RUN chmod +x /opt/zerror/zerror /usr/local/bin/zerror-headless

# 数据（题库、配置、模型密钥、浏览器档案）全部落在 /data
ENV HOME=/data \
    USER=zerror \
    LOGNAME=zerror \
    ZERROR_HEADLESS=1 \
    ZERROR_HEADLESS_PORT=8080 \
    ZERROR_HEADLESS_HOST=0.0.0.0 \
    ZERROR_HEADLESS_DIST=/opt/zerror/dist \
    XDG_RUNTIME_DIR=/tmp/runtime \
    DISPLAY=:99

VOLUME ["/data"]
EXPOSE 8080 3000

HEALTHCHECK --interval=30s --timeout=5s --start-period=40s --retries=3 \
  CMD curl -fsS "http://127.0.0.1:${ZERROR_HEADLESS_PORT}/__headless/client.js" >/dev/null || exit 1

ENTRYPOINT ["/usr/bin/tini", "--", "/usr/local/bin/zerror-headless"]
