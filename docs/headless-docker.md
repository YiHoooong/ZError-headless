# ZError 无头部署指南（本机裸跑 / Docker / Docker Compose）

ZError 支持以无头（Headless）方式运行，对外提供两个端口：

- **`8080`**：WebUI 端口（浏览器直接访问 ZError 界面）
- **`3000`**：题库查询 API 端口（供油猴脚本 / 外部查题工具调用，无头模式下自动监听 `0.0.0.0`）

---

## 一、版本与体积对比

| 方式 / 镜像 | 体积 | 特点与适用场景 |
|---|---:|---|
| **本机裸跑（Pure Rust）** | **~60 MB** | 单个二进制 + `dist/`，无 Docker/WebKit/Xvfb，1 秒启动，资源占用最低 |
| **Docker 纯 Rust 版（`pure` / `latest`）** | **~251 MB** | 基于 `Dockerfile.pure`，无 WebKit/LLVM/Xvfb/Openbox，无需 `--shm-size=1g`，推荐默认使用 |
| **Docker WebView 瘦身版（`slim`）** | **~787 MB** | 基于 `Dockerfile`，容器内含完整 WebKit2GTK + Xvfb，100% 兼容桌面端全部特性（含 PDF/图片导出） |
| **Docker WebView 全量版（`full`）** | **~979 MB** | 在 `slim` 基础上保留完整 Noto CJK 字体与全量 Mesa 驱动 |

---

## 二、本机裸跑（Linux，~60 MB）

适合直接部署在 Linux 服务器或 WSL 中，不依赖 Docker、Xvfb 或桌面环境。

### 1. 构建

```bash
npm ci
make bare-build
```

产物为 `src-tauri/target/release/zerror`（约 35–40 MB）与 `dist/`（约 23 MB）。

### 2. 启动

```bash
make bare-run
# 或直接运行脚本
./scripts/run-headless-bare.sh
```

自定义端口、口令与数据目录：

```bash
ZERROR_HEADLESS_PORT=8080 \
ZERROR_HEADLESS_TOKEN=your-secret-token \
ZERROR_DATA_DIR=/srv/zerror-data \
./scripts/run-headless-bare.sh
```

启动后访问：`http://<服务器IP>:8080`（题库 API 为 `http://<服务器IP>:3000`）。

---

## 三、Docker 运行

### 方式 A：直接拉取 GitHub（GHCR）预构建镜像

仓库已配置 `.github/workflows/docker-headless.yml`，推送 `v*` 标签或在 GitHub Actions 手动触发 **Publish Headless Docker Images** 即可自动构建并托管至 GHCR：

```bash
# 拉取纯 Rust 版（推荐，约 251 MB）
docker pull ghcr.io/<你的GitHub用户名>/zerror-headless:pure

# 启动容器（同时映射 8080 WebUI 与 3000 题库 API）
docker run -d --name zerror-headless \
  -p 8080:8080 \
  -p 3000:3000 \
  -e ZERROR_HEADLESS_TOKEN="your-secret-token" \
  -e KEYRING_PASSWORD="zerror" \
  -v zerror-data:/data \
  --restart unless-stopped \
  ghcr.io/<你的GitHub用户名>/zerror-headless:pure
```

如需完整 WebView 兼容版（`slim`），将镜像标签换为 `:slim` 并加上 `--shm-size=1g`。

### 方式 B：本地构建并运行

```bash
# 纯 Rust 版（推荐，~251 MB）
make run-pure

# WebView 瘦身版（~787 MB）
make run

# WebView 全量版（~979 MB）
make run-full

# 查看日志 / 停止
make logs
make stop
```

---

## 四、Docker Compose 运行

编辑仓库根目录的 `docker-compose.yml`（默认同时映射 `8080:8080` 与 `3000:3000`）：

```yaml
services:
  zerror:
    # 使用 GHCR 预构建镜像（推荐）或本地 build
    # image: ghcr.io/<你的GitHub用户名>/zerror-headless:pure
    build:
      context: .
      dockerfile: Dockerfile.pure   # 如需 WebView 完整版改为 Dockerfile
    image: zerror-headless:2.3.1-pure
    container_name: zerror-headless
    ports:
      - "8080:8080"
      - "3000:3000"
    volumes:
      - zerror-data:/data
    environment:
      # 留空即不校验口令；对外暴露时务必设置
      ZERROR_HEADLESS_TOKEN: ""
      # 密钥环口令，决定模型密钥能否持久化
      KEYRING_PASSWORD: "zerror"
    restart: unless-stopped

volumes:
  zerror-data:
```

启动与管理：

```bash
docker compose up -d --build
docker compose logs -f
docker compose down
```

---

## 五、环境变量说明

| 变量 | 默认值 | 说明 |
|---|---|---|
| `ZERROR_HEADLESS` | `1` | 启用无头模式（自动将题库 API `127.0.0.1` 提升为 `0.0.0.0`） |
| `ZERROR_HEADLESS_PORT` | `8080` | WebUI 监听端口 |
| `ZERROR_HEADLESS_HOST` | `0.0.0.0` | WebUI 监听地址 |
| `ZERROR_HEADLESS_DIST` | `/opt/zerror/dist` | 前端静态资源目录 |
| `ZERROR_HEADLESS_TOKEN` | 空 | 访问口令；设置后所有 HTTP/WS 请求需带 `?token=...` |
| `KEYRING_PASSWORD` | `zerror` | 容器内 `gnome-keyring` 解锁口令 |
| `ZERROR_DATA_DIR` | `$HOME` | 本机裸跑时的数据根目录 |

---

## 六、数据持久化

容器内所有数据统一落在 `/data`（挂载卷 `zerror-data` 即可跨重建保留）：

- `/data/.local/share/zerror/`：题库 SQLite、配置、加密保险库
- `/data/.cache/zerror-headless/`：上传与导出中转
