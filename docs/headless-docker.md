# Headless Docker（WebUI 版）

把桌面端跑进容器，另开一个 HTTP 端口把**同一套界面和同一套原生能力**交给浏览器。
不是 VNC、不是截图流：浏览器加载的是真实的 `dist` 页面，所有命令走的都是原生 IPC。

## 镜像体积与裁剪

默认构建 **约 833MB**（已 strip 二进制、只留 swrast 软渲染驱动、字体用文泉驿）。

| 构建参数 | 作用 | 体积影响 |
|---|---|---|
| `--build-arg CJK_FONT=fonts-noto-cjk` | 换成完整 Noto CJK，字形最好 | +87MB |
| `--build-arg CJK_FONT=` | 完全不装中文字体 | -5MB |
| `--build-arg SLIM_GL=0` | 保留 mesa 全部 GPU 驱动 | +26MB |

大头是这几项，砍不动：

```
111MB  libLLVM-15        swrast 的 llvmpipe 依赖，删了 WebKit 直接 EGL_NOT_INITIALIZED 退出
 87MB  libwebkit2gtk
 30MB  libjavascriptcoregtk
 29MB  libicudata
 ~40MB  zerror 二进制（已 strip）
```

**字体只需要覆盖容器自己栅格化的场景**（导出 PDF/图片、文档预览、页面截图）。WebUI 的文字是访问者浏览器用本机字体渲染的，和容器字体无关——所以只要不用导出类功能，完全可以 `CJK_FONT=` 留空。

不建议换 Alpine 底座：`webkit2gtk-4.1` 在 Alpine community 里确实有（2.48.1），但要把整条 Rust 依赖链重编成 musl，省下的只是 base 的 67MB，WebKit 本体在哪个发行版上都一样大。

## 快速开始

```bash
docker compose up -d --build
# 打开 http://localhost:8080
```

或者不用 compose：

```bash
docker build -t zerror-headless:2.3.1 .
docker run -d --name zerror-headless \
  -p 8080:8080 \
  -v zerror-data:/data \
  --shm-size=1g \
  zerror-headless:2.3.1
```

## 原理

```
浏览器 ──WebSocket──> :8080 (warp) ──eval──> main webview 的 __zheadless_run()
                     <──invoke('headless_reply')──┘
```

* 容器里跑的是**完整桌面程序**，窗口开在 Xvfb 上（不可见），界面逻辑与桌面版完全一致。
* `client.js` 在页面里提供 `__TAURI_INTERNALS__`，`invoke` 打 WebSocket 到服务端。
* 服务端不重写命令分发，而是把请求 `eval` 进 webview，由 webview 调用**真正的** `__TAURI_INTERNALS__.invoke`，结果用一条 Tauri 命令回填。
  因此 200 多个命令、各插件、事件、`Channel` 都保持原生语义，新增命令零改动。
* 反过来，webview 里回调 id ≥ 1e9 的 `runCallback` 会转回浏览器执行（`Channel`/事件靠它）。

> 为什么不直接让 webview 连 WebSocket：WebKitGTK 上那条连接握手完成后数据不通（同一路由用 node 连完全正常），所以改走 Tauri 自己的 `eval` + `invoke` 通道。

## 环境变量

| 变量 | 默认 | 说明 |
|---|---|---|
| `ZERROR_HEADLESS` | `1`（镜像内） | 开关，桌面版不受影响 |
| `ZERROR_HEADLESS_PORT` | `8080` | 对外端口 |
| `ZERROR_HEADLESS_HOST` | `0.0.0.0` | 监听地址 |
| `ZERROR_HEADLESS_DIST` | `/opt/zerror/dist` | 前端静态目录 |
| `ZERROR_HEADLESS_TOKEN` | 空 | 设置后所有 HTTP/WS 需带 `?token=...` |
| `KEYRING_PASSWORD` | `zerror` | gnome-keyring 解锁口令，决定模型密钥能否持久化 |
| `ZERROR_SCREEN_WIDTH` | `1920` | 虚拟屏幕宽度 |

## 数据与持久化

全部落在 `/data`（容器内 `HOME`）：

```
/data/.local/share/zerror/     题库 SQLite、配置、加密保险库
/data/.local/share/com.zerror.app/   浏览器档案（登录态、Cookie）
/data/.cache/zerror-headless/  上传与导出中转
```

挂载 `/data` 即可跨容器重建保留一切。

## 上传与下载

浏览器没有本地路径，所以：

* **导入**：`dialog.open` 被垫片接管为文件选择器，选完的文件先 `POST /__headless/upload` 落到容器再返回路径，业务代码拿到的仍是普通路径。
* **导出**：`dialog.save` 返回 `/data/.cache/zerror-headless/exports/...` 下的路径；桥接层轮询该文件，写完后通过 `/__headless/download` 触发浏览器下载。

## 安全

* 执行器令牌只在本进程内使用，打印都不会输出；外部无法冒充执行器。
* `/__headless/asset` 只读沙箱、`~/.local/share/zerror`、`~/.local/share/com.zerror.app`、`~/.cache/zerror`。
* `/__headless/upload|reserve|stat|download` 全部限制在沙箱目录内，路径会 `canonicalize` 后校验前缀。
* 对外暴露请设置 `ZERROR_HEADLESS_TOKEN`，并通过反向代理加 TLS。

## 已知限制

* **浏览器内核类功能**（学习通自动刷课、站点抓取）依赖容器内 webkit 子视图，能跑但你看不到那个子窗口；需要人工接管的场景（登录验证码、滑块）在纯无头下无法完成，这类站点建议先在桌面版登录，再把 `/data` 搬进容器复用登录态。
* **系统对话框**：文件选择器已垫片化；系统级「检查更新」等无意义，会返回失败。
* **托盘**：容器内没有托盘宿主，headless 模式下托盘失败不阻塞启动。
* 首次启动需要十几秒初始化数据库与密钥环。

## 排障

```bash
docker logs -f zerror-headless
# 看到这三行即为正常：
#   [headless] WebUI 已启动 http://0.0.0.0:8080/
#   [headless] 主界面加载 Finished tauri://localhost/
#   [headless] 浏览器连接建立 #1
```

* 页面白屏：确认 `ZERROR_HEADLESS_DIST` 指向含 `index.html` 的目录。
* 保存模型密钥报「系统凭据保存失败」：gnome-keyring 没解锁，检查 `KEYRING_PASSWORD` 与容器日志中的「密钥环已解锁」。
* 请求一直挂起：`docker logs` 里找 `[headless] 回填无人认领` 或 `界面连接已断开`。
