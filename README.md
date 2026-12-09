# ZError Headless

ZError 无头服务端版本，可在 Linux 服务器或 Docker 中以无头模式运行，对外提供两个端口：

- **`8080`**：WebUI 端口（浏览器直接访问 ZError 管理界面）
- **`3000`**：题库查询 API 端口（供油猴脚本 / 外部查题工具调用，无头模式下自动绑定 `0.0.0.0`）

---

## 版本与体积对比

| 部署方式 / 镜像标签 | 体积 | 特点与适用场景 |
|---|---:|---|
| **本机裸跑（Pure Rust）** | **~60 MB** | 单二进制 + `dist/`，无 Docker / WebKit / Xvfb，1 秒启动，资源占用最低 |
| **Docker 纯 Rust 版（`:pure` / `:latest`）** | **~251 MB** | 无 WebKit / LLVM / Xvfb / Openbox，无需 `--shm-size=1g`，**推荐默认使用** |
| **Docker WebView 瘦身版（`:slim`）** | **~787 MB** | 含完整 WebKit2GTK + Xvfb，100% 兼容桌面端特性（含 PDF / 图片导出） |
| **Docker WebView 全量版（`make run-full`）** | **~979 MB** | 在 `slim` 基础上保留完整 Noto CJK 字体与全量 Mesa 驱动 |

---

## 一、Docker 快速运行（推荐）

镜像由 GitHub Actions 自动构建并托管在 GHCR：

```bash
# 拉取纯 Rust 版（~251 MB）
docker pull ghcr.io/yihoooong/zerror-headless:pure

# 启动容器（同时映射 8080 WebUI 和 3000 题库 API）
docker run -d --name zerror-headless \
  -p 8080:8080 \
  -p 3000:3000 \
  -e ZERROR_HEADLESS_TOKEN="your-secret-token" \
  -e KEYRING_PASSWORD="zerror" \
  -v zerror-data:/data \
  --restart unless-stopped \
  ghcr.io/yihoooong/zerror-headless:pure
```

> 如需完整 WebView 兼容版，将镜像换为 `ghcr.io/yihoooong/zerror-headless:slim` 并增加 `--shm-size=1g`。

---

## 二、Docker Compose 运行

仓库已内置 `docker-compose.yml`：

```yaml
services:
  zerror:
    image: ghcr.io/yihoooong/zerror-headless:pure
    # 如需本地自行构建，取消下面注释并注释掉上面的 image
    # build:
    #   context: .
    #   dockerfile: Dockerfile.pure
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
docker compose up -d
docker compose logs -f
docker compose down
```

---

## 三、本机裸跑（Linux，~60 MB）

不依赖 Docker、Xvfb 或桌面环境，直接在 Linux 服务器 / WSL 运行：

```bash
# 1. 构建前端与纯 Rust 无头二进制
npm ci
make bare-build

# 2. 启动服务
make bare-run
```

自定义端口、口令与数据目录：

```bash
ZERROR_HEADLESS_PORT=8080 \
ZERROR_HEADLESS_TOKEN="your-secret-token" \
ZERROR_DATA_DIR=/srv/zerror-data \
./scripts/run-headless-bare.sh
```

---

## 四、本地构建 Docker 镜像

```bash
make run-pure   # 构建并运行纯 Rust 版（~251 MB）
make run        # 构建并运行 WebView 瘦身版（~787 MB）
make run-full   # 构建并运行 WebView 全量版（~979 MB）
make logs       # 查看日志
make stop       # 停止并清理容器
```

---

## 五、环境变量

| 变量 | 默认值 | 说明 |
|---|---|---|
| `ZERROR_HEADLESS` | `1` | 开启无头模式（题库 API 自动绑定 `0.0.0.0`） |
| `ZERROR_HEADLESS_PORT` | `8080` | WebUI 监听端口 |
| `ZERROR_HEADLESS_HOST` | `0.0.0.0` | WebUI 监听地址 |
| `ZERROR_HEADLESS_DIST` | `/opt/zerror/dist` | 前端静态资源目录 |
| `ZERROR_HEADLESS_TOKEN` | 空 | 访问口令；设置后所有 HTTP / WS 请求需携带 `?token=...` |
| `KEYRING_PASSWORD` | `zerror` | 容器内 `gnome-keyring` 解锁口令 |
| `ZERROR_AUTO_START_SERVER` | `0` | 设为 `1` 时容器启动后自动开启 3000 题库查询服务 |
| `ZERROR_LOCK_SERVER` | `0` | 设为 `1` 时禁止在界面关闭/停止题库查询服务 |
| `ZERROR_DATA_DIR` | `$HOME` | 本机裸跑时的数据根目录 |

---

## 六、数据持久化

所有持久化数据统一落在 `/data`（挂载卷 `zerror-data` 即可跨容器重建保留）：

- `/data/.local/share/zerror/`：题库 SQLite、配置、加密保险库
- `/data/.cache/zerror-headless/`：上传与导出中转

## 许可证

MIT
