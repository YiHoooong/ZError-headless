//! Headless WebUI 服务。
//!
//! 桌面端的界面逻辑全部跑在 webview 里，所有原生能力都经过
//! `window.__TAURI_INTERNALS__.invoke`。这里把 main webview 当成 IPC 执行器：
//!
//!   浏览器 ──WebSocket──> 本服务 ──eval──> webview 里的 __zheadless_run
//!                        <──invoke('headless_reply')──
//!
//! 走 eval 下发、invoke 回填，是因为 WebKitGTK 的 WebSocket 在本项目里握手后
//! 数据不通（同一条路径 node 正常），而 eval / invoke 是 Tauri 自己的通道，稳定。
//!
//! 好处：不需要为两百多个命令逐个写分发，插件、Channel、事件、回调保持原生语义。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use parking_lot::Mutex;
use serde_json::{json, Value};
use tauri::{Listener, Manager};
use tokio::sync::{mpsc, oneshot};
use warp::ws::{Message, WebSocket};
use warp::{Filter, Reply};

type Tx = mpsc::UnboundedSender<String>;

static SANDBOX: OnceLock<PathBuf> = OnceLock::new();
/// 请求 id -> 等待 webview 回填的通道
static PENDING: OnceLock<Mutex<HashMap<String, oneshot::Sender<String>>>> = OnceLock::new();

fn pending() -> &'static Mutex<HashMap<String, oneshot::Sender<String>>> {
    PENDING.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn enabled() -> bool {
    matches!(
        std::env::var("ZERROR_HEADLESS").ok().as_deref(),
        Some("1") | Some("true") | Some("yes")
    )
}

pub fn port() -> u16 {
    std::env::var("ZERROR_HEADLESS_PORT")
        .ok()
        .and_then(|v| v.trim().parse::<u16>().ok())
        .filter(|p| *p > 0)
        .unwrap_or(8080)
}

fn host() -> String {
    std::env::var("ZERROR_HEADLESS_HOST")
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "0.0.0.0".to_string())
}

fn access_token() -> Option<String> {
    std::env::var("ZERROR_HEADLESS_TOKEN")
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

fn assets_dir() -> Result<PathBuf, String> {
    if let Some(dir) = std::env::var("ZERROR_HEADLESS_DIST")
        .ok()
        .filter(|v| !v.trim().is_empty())
    {
        let path = PathBuf::from(dir.trim());
        if path.join("index.html").is_file() {
            return Ok(path);
        }
        return Err(format!(
            "ZERROR_HEADLESS_DIST 下没有 index.html: {}",
            path.display()
        ));
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let dir = exe.parent().ok_or("无法定位可执行文件目录")?.join("dist");
    if dir.join("index.html").is_file() {
        return Ok(dir);
    }
    Err(format!("找不到前端资源目录: {}", dir.display()))
}

fn sandbox_root() -> &'static PathBuf {
    SANDBOX.get_or_init(|| {
        let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
        let root = PathBuf::from(home).join(".cache/zerror-headless");
        let _ = std::fs::create_dir_all(root.join("uploads"));
        let _ = std::fs::create_dir_all(root.join("exports"));
        root
    })
}

fn safe_path(raw: &str) -> Option<PathBuf> {
    let root = sandbox_root().canonicalize().ok()?;
    let candidate = PathBuf::from(raw);
    let joined = if candidate.is_absolute() {
        candidate
    } else {
        root.join(candidate)
    };
    let normalized = joined.canonicalize().ok()?;
    normalized.starts_with(&root).then_some(normalized)
}

/// `convertFileSrc` 用到的只读通道：仅限沙箱与应用自己的数据目录。
fn asset_path(raw: &str) -> Option<PathBuf> {
    let normalized = PathBuf::from(raw).canonicalize().ok()?;
    if !normalized.is_file() {
        return None;
    }
    if safe_path(raw).is_some() {
        return Some(normalized);
    }
    let home = PathBuf::from(std::env::var("HOME").ok()?);
    for root in [
        home.join(".local/share/zerror"),
        home.join(".local/share/com.zerror.app"),
        home.join(".cache/zerror"),
    ] {
        if let Ok(root) = root.canonicalize() {
            if normalized.starts_with(&root) {
                return Some(normalized);
            }
        }
    }
    None
}

fn mime_for(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|v| v.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
        .as_str()
    {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "ico" => "image/x-icon",
        "pdf" => "application/pdf",
        "json" => "application/json",
        "txt" | "log" => "text/plain; charset=utf-8",
        "css" => "text/css",
        "js" => "application/javascript",
        "html" => "text/html; charset=utf-8",
        _ => "application/octet-stream",
    }
}

fn parse_name(raw: Option<String>, fallback: &str) -> String {
    let name = raw
        .map(|v| urlencoding::decode(&v).map(|d| d.to_string()).unwrap_or(v))
        .unwrap_or_else(|| fallback.to_string());
    let flat: String = name
        .chars()
        .map(|c| {
            if std::path::is_separator(c) || c == '\0' {
                '_'
            } else {
                c
            }
        })
        .collect();
    if flat.trim().is_empty() {
        fallback.to_string()
    } else {
        flat
    }
}

fn content_disposition(name: &str) -> String {
    let ascii: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    format!(
        "attachment; filename=\"{}\"; filename*=UTF-8''{}",
        if ascii.is_empty() { "download" } else { &ascii },
        urlencoding::encode(name)
    )
}

// ---------------------------------------------------------------- 回填入口

/// webview 侧完成一次调用后回填结果，只有 bridge.js 用。
#[tauri::command]
pub fn headless_reply(req: String, ok: bool, value: Option<Value>, error: Option<String>) {
    let Some(sender) = pending().lock().remove(&req) else {
        println!("[headless] 回填无人认领 {req}");
        return;
    };
    let payload = if ok {
        json!({"t": "done", "req": req, "ok": true, "v": value.unwrap_or(Value::Null)})
    } else {
        json!({
            "t": "done",
            "req": req,
            "ok": false,
            "e": error.unwrap_or_else(|| "命令执行失败".into()),
        })
    };
    let _ = sender.send(payload.to_string());
}

/// webview 收到浏览器那侧的回调 id 时回传，浏览器再执行本地回调。
#[tauri::command]
pub fn headless_callback(state: tauri::State<'_, Arc<Hub>>, id: u64, args: Vec<Value>) {
    state.broadcast(json!({"t": "callback", "id": id, "args": args}).to_string());
}

// ---------------------------------------------------------------- 中继中心

#[derive(Default)]
struct Inner {
    clients: HashMap<u64, Tx>,
}

pub struct Hub {
    inner: Mutex<Inner>,
    seq: AtomicU64,
    app: crate::AppHandle,
}

impl Hub {
    fn new(app: crate::AppHandle) -> Self {
        Self {
            inner: Mutex::new(Inner::default()),
            seq: AtomicU64::new(0),
            app,
        }
    }

    fn add_client(&self, tx: Tx) -> u64 {
        let id = self.seq.fetch_add(1, Ordering::Relaxed) + 1;
        self.inner.lock().clients.insert(id, tx);
        id
    }

    fn remove_client(&self, id: u64) {
        self.inner.lock().clients.remove(&id);
    }

    fn broadcast(&self, payload: String) {
        let inner = self.inner.lock();
        for tx in inner.clients.values() {
            let _ = tx.send(payload.clone());
        }
    }

    fn client_count(&self) -> usize {
        self.inner.lock().clients.len()
    }

    fn senders(&self) -> Vec<Tx> {
        self.inner.lock().clients.values().cloned().collect()
    }

    #[cfg(all(not(feature = "desktop"), feature = "pure-headless"))]
    fn dispatch(&self, req: String, cmd: String, args: Value) {
        let app = self.app.clone();
        let targets = self.senders();
        tauri::async_runtime::spawn(async move {
            let req_id = req.clone();
            let payload = tokio::task::spawn_blocking(move || {
                let Some(webview) = app.get_webview_window("main") else {
                    return json!({"t":"done","req":req,"ok":false,"e":"无头运行时未就绪"}).to_string();
                };
                let ipc_req = tauri::webview::InvokeRequest {
                    cmd,
                    callback: tauri::ipc::CallbackFn(0),
                    error: tauri::ipc::CallbackFn(1),
                    url: "http://tauri.localhost".parse().unwrap(),
                    body: tauri::ipc::InvokeBody::Json(args),
                    headers: Default::default(),
                    invoke_key: tauri::test::INVOKE_KEY.to_string(),
                };
                match tauri::test::get_ipc_response(&webview, ipc_req) {
                    Ok(tauri::ipc::InvokeResponseBody::Json(s)) => {
                        let v: Value = serde_json::from_str(&s).unwrap_or(Value::String(s));
                        json!({"t":"done","req":req,"ok":true,"v":v}).to_string()
                    }
                    Ok(tauri::ipc::InvokeResponseBody::Raw(bytes)) => {
                        json!({"t":"done","req":req,"ok":true,"v":bytes}).to_string()
                    }
                    Err(err) => {
                        let msg = err.as_str().map(|s| s.to_string()).unwrap_or_else(|| err.to_string());
                        json!({"t":"done","req":req,"ok":false,"e":msg}).to_string()
                    }
                }
            })
            .await
            .unwrap_or_else(|e| {
                json!({"t":"done","req":req_id,"ok":false,"e":e.to_string()}).to_string()
            });
            for tx in targets {
                let _ = tx.send(payload.clone());
            }
        });
    }


    /// 把一次浏览器调用交给 main webview 执行。
    #[cfg(feature = "desktop")]
    fn dispatch(&self, req: String, cmd: String, args: Value) {
        let (tx, rx) = oneshot::channel::<String>();
        pending().lock().insert(req.clone(), tx);

        let args_json = serde_json::to_string(&args).unwrap_or_else(|_| "{}".into());
        let script = format!("window.__zheadless_run({:?},{:?},{:?})", req, cmd, args_json);

        let evaluated = match self.app.get_webview_window("main") {
            Some(window) => window.eval(script).is_ok(),
            None => false,
        };

        if !evaluated {
            pending().lock().remove(&req);
            self.broadcast(
                json!({"t":"done","req":req,"ok":false,"e":"主界面尚未就绪，请稍后重试"}).to_string(),
            );
            return;
        }

        let targets = self.senders();
        tauri::async_runtime::spawn(async move {
            let payload = match tokio::time::timeout(Duration::from_secs(300), rx).await {
                Ok(Ok(payload)) => payload,
                Ok(Err(_)) => json!({"t":"done","req":req,"ok":false,"e":"界面连接已断开"}).to_string(),
                Err(_) => {
                    pending().lock().remove(&req);
                    json!({"t":"done","req":req,"ok":false,"e":"执行超时"}).to_string()
                }
            };
            for tx in targets {
                let _ = tx.send(payload.clone());
            }
        });
    }
}

// ---------------------------------------------------------------- WebSocket（浏览器侧）

async fn run_browser(socket: WebSocket, hub: Arc<Hub>) {
    let (mut sink, mut stream) = socket.split();
    let (tx, mut rx) = mpsc::unbounded_channel::<String>();
    let client = hub.add_client(tx);
    println!("[headless] 浏览器连接建立 #{client}");

    let writer = tokio::spawn(async move {
        while let Some(text) = rx.recv().await {
            if sink.send(Message::text(text)).await.is_err() {
                break;
            }
        }
    });

    while let Some(incoming) = stream.next().await {
        let message = match incoming {
            Ok(message) => message,
            Err(_) => break,
        };
        if message.is_close() {
            break;
        }
        let Some(text) = message.to_str().ok() else {
            continue;
        };
        let Ok(value) = serde_json::from_str::<Value>(text) else {
            continue;
        };
        match value.get("t").and_then(|v| v.as_str()).unwrap_or_default() {
            "call" => {
                let req = value
                    .get("req")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .to_string();
                let cmd = value
                    .get("cmd")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .to_string();
                if req.is_empty() || cmd.is_empty() {
                    continue;
                }
                let args = value.get("args").cloned().unwrap_or_else(|| json!({}));
                hub.dispatch(req, cmd, args);
            }
            "emit" => {
                let name = value.get("name").cloned().unwrap_or(Value::Null);
                let payload = value.get("payload").cloned().unwrap_or(Value::Null);
                if let Some(window) = hub.app.get_webview_window("main") {
                    let script = format!(
                        "window.__TAURI_INTERNALS__&&window.__TAURI_INTERNALS__.invoke('plugin:event|emit',{{event:{:?},payload:{}}})",
                        name.as_str().unwrap_or_default(),
                        payload
                    );
                    let _ = window.eval(script);
                }
            }
            _ => {}
        }
    }

    hub.remove_client(client);
    println!("[headless] 浏览器连接关闭 #{client}");
    writer.abort();
}

// ---------------------------------------------------------------- HTTP

fn with_hub(hub: Arc<Hub>) -> impl Filter<Extract = (Arc<Hub>,), Error = std::convert::Infallible> + Clone
{
    warp::any().map(move || hub.clone())
}

fn with_assets(dir: PathBuf) -> impl Filter<Extract = (PathBuf,), Error = std::convert::Infallible> + Clone
{
    warp::any().map(move || dir.clone())
}

fn token_ok(query: &HashMap<String, String>) -> bool {
    match access_token() {
        None => true,
        Some(expected) => query.get("token").map(|v| v == &expected).unwrap_or(false),
    }
}

fn serve_index(dir: &Path) -> warp::reply::Response {
    let html = match std::fs::read_to_string(dir.join("index.html")) {
        Ok(html) if html.contains("__headless/client.js") => html,
        Ok(html) => html.replacen(
            "</head>",
            "    <script src=\"/__headless/client.js\"></script>\n  </head>",
            1,
        ),
        Err(error) => format!(
            "<!doctype html><meta charset=\"utf-8\"><h1>ZError WebUI</h1><p>读取 index.html 失败：{error}</p>"
        ),
    };
    warp::http::Response::builder()
        .header("content-type", "text/html; charset=utf-8")
        .header("cache-control", "no-store")
        .body(html.into())
        .unwrap_or_else(|_| warp::reply::Response::new("".into()))
}

fn text_response(content_type: &str, body: Vec<u8>) -> warp::reply::Response {
    warp::http::Response::builder()
        .header("content-type", content_type)
        .body(body.into())
        .unwrap_or_else(|_| warp::reply::Response::new("".into()))
}

fn deny() -> warp::reply::Response {
    warp::http::Response::builder()
        .status(warp::http::StatusCode::FORBIDDEN)
        .header("content-type", "text/plain; charset=utf-8")
        .body("需要访问口令：在地址后追加 ?token=<ZERROR_HEADLESS_TOKEN>".into())
        .unwrap()
}

fn reply_json(value: Value) -> warp::reply::Response {
    text_response("application/json", value.to_string().into_bytes())
}

pub fn spawn(app: crate::AppHandle) -> Result<(), String> {
    let dir = assets_dir()?;
    let hub = Arc::new(Hub::new(app.clone()));
    let _ = GLOBAL_HUB.set(hub.clone());
    app.manage(hub.clone());
    let bind_host = host();
    let bind_port = port();

    let index_route = warp::get()
        .and(warp::path::end())
        .and(warp::query::<HashMap<String, String>>())
        .and(with_assets(dir.clone()))
        .map(|query: HashMap<String, String>, assets: PathBuf| {
            if token_ok(&query) {
                serve_index(&assets)
            } else {
                deny()
            }
        })
        .boxed();

    let client_js = warp::get()
        .and(warp::path!("__headless" / "client.js"))
        .map(|| {
            text_response(
                "application/javascript; charset=utf-8",
                CLIENT_JS.as_bytes().to_vec(),
            )
        })
        .boxed();

    let ws_browser = warp::get()
        .and(warp::path!("__headless" / "ws"))
        .and(warp::query::<HashMap<String, String>>())
        .and(warp::ws())
        .and(with_hub(hub.clone()))
        .map(|query: HashMap<String, String>, ws: warp::ws::Ws, hub: Arc<Hub>| {
            let allowed = token_ok(&query);
            ws.on_upgrade(move |socket| async move {
                if allowed {
                    run_browser(socket, hub).await;
                } else {
                    let _ = socket.close().await;
                }
            })
            .into_response()
        })
        .boxed();

    let upload = warp::post()
        .and(warp::path!("__headless" / "upload"))
        .and(warp::query::<HashMap<String, String>>())
        .and(warp::header::optional::<String>("x-zerror-name"))
        .and(warp::body::content_length_limit(512 * 1024 * 1024))
        .and(warp::body::bytes())
        .map(
            |query: HashMap<String, String>, name: Option<String>, body: bytes::Bytes| {
                if !token_ok(&query) {
                    return deny();
                }
                let name = parse_name(name, "upload.bin");
                let dir = sandbox_root()
                    .join("uploads")
                    .join(uuid::Uuid::new_v4().simple().to_string());
                if std::fs::create_dir_all(&dir).is_err() {
                    return reply_json(json!({"ok": false, "error": "无法创建上传目录"}));
                }
                let path = dir.join(name);
                match std::fs::write(&path, &body) {
                    Ok(_) => reply_json(
                        json!({"ok": true, "path": path.to_string_lossy(), "size": body.len()}),
                    ),
                    Err(error) => reply_json(json!({"ok": false, "error": error.to_string()})),
                }
            },
        )
        .boxed();

    let reserve = warp::get()
        .and(warp::path!("__headless" / "reserve"))
        .and(warp::query::<HashMap<String, String>>())
        .map(|query: HashMap<String, String>| {
            if !token_ok(&query) {
                return deny();
            }
            let name = parse_name(query.get("name").cloned(), "export.bin");
            let dir = sandbox_root()
                .join("exports")
                .join(uuid::Uuid::new_v4().simple().to_string());
            if std::fs::create_dir_all(&dir).is_err() {
                return reply_json(json!({"ok": false, "error": "无法创建导出目录"}));
            }
            let path = dir.join(name);
            reply_json(json!({"ok": true, "path": path.to_string_lossy()}))
        })
        .boxed();

    let stat = warp::get()
        .and(warp::path!("__headless" / "stat"))
        .and(warp::query::<HashMap<String, String>>())
        .map(|query: HashMap<String, String>| {
            if !token_ok(&query) {
                return deny();
            }
            let Some(raw) = query.get("path") else {
                return reply_json(json!({"ok": false, "error": "缺少 path"}));
            };
            let Some(path) = safe_path(raw) else {
                return reply_json(json!({"ok": false, "error": "路径不在沙箱内"}));
            };
            match std::fs::metadata(&path) {
                Ok(meta) => {
                    reply_json(json!({"ok": true, "exists": meta.is_file(), "size": meta.len()}))
                }
                Err(_) => reply_json(json!({"ok": true, "exists": false, "size": 0})),
            }
        })
        .boxed();

    let download = warp::get()
        .and(warp::path!("__headless" / "download"))
        .and(warp::query::<HashMap<String, String>>())
        .map(|query: HashMap<String, String>| {
            if !token_ok(&query) {
                return deny();
            }
            let Some(path) = query.get("path").and_then(|raw| safe_path(raw)) else {
                return deny();
            };
            let Ok(body) = std::fs::read(&path) else {
                return deny();
            };
            let name = path
                .file_name()
                .map(|v| v.to_string_lossy().to_string())
                .unwrap_or_else(|| "download.bin".into());
            warp::http::Response::builder()
                .header("content-type", "application/octet-stream")
                .header("content-disposition", content_disposition(&name))
                .body(body.into())
                .unwrap_or_else(|_| deny())
        })
        .boxed();

    let asset = warp::get()
        .and(warp::path!("__headless" / "asset"))
        .and(warp::query::<HashMap<String, String>>())
        .map(|query: HashMap<String, String>| {
            if !token_ok(&query) {
                return deny();
            }
            let Some(path) = query.get("path").and_then(|raw| asset_path(raw)) else {
                return deny();
            };
            let Ok(body) = std::fs::read(&path) else {
                return deny();
            };
            warp::http::Response::builder()
                .header("content-type", mime_for(&path))
                .header("cache-control", "private, max-age=60")
                .body(body.into())
                .unwrap_or_else(|_| deny())
        })
        .boxed();

    let diag = warp::post()
        .and(warp::path!("__headless" / "diag"))
        .and(warp::body::content_length_limit(64 * 1024))
        .and(warp::body::bytes())
        .map(|body: bytes::Bytes| {
            println!("[headless][diag] {}", String::from_utf8_lossy(&body));
            reply_json(json!({"ok": true}))
        })
        .boxed();

    let proxy = warp::get()
        .and(warp::path!("__headless" / "proxy"))
        .and(warp::query::<HashMap<String, String>>())
        .and_then(|query: HashMap<String, String>| async move {
            if !token_ok(&query) {
                return Err(warp::reject::not_found());
            }
            let Some(target) = query.get("url") else {
                return Err(warp::reject::not_found());
            };
            if !(target.starts_with("http://") || target.starts_with("https://")) {
                return Err(warp::reject::not_found());
            }
            let Ok(response) = reqwest::get(target).await else {
                return Err(warp::reject::not_found());
            };
            let code = response.status().as_u16();
            let content_type = response
                .headers()
                .get("content-type")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("application/octet-stream")
                .to_string();
            let Ok(body) = response.bytes().await else {
                return Err(warp::reject::not_found());
            };
            if body.len() > 32 * 1024 * 1024 {
                return Err(warp::reject::not_found());
            }
            Ok::<_, warp::Rejection>(
                warp::http::Response::builder()
                    .status(
                        warp::http::StatusCode::from_u16(code)
                            .unwrap_or(warp::http::StatusCode::OK),
                    )
                    .header("content-type", content_type)
                    .header("access-control-allow-origin", "*")
                    .body(body.into())
                    .unwrap_or_else(|_| deny()),
            )
        })
        .boxed();

    let assets = warp::get()
        .and(warp::fs::dir(dir.clone()))
        .map(|file: warp::fs::File| file.into_response())
        .boxed();

    let fallback = warp::get()
        .and(warp::path::full())
        .and(warp::query::<HashMap<String, String>>())
        .and(with_assets(dir.clone()))
        .map(
            |path: warp::path::FullPath, query: HashMap<String, String>, assets: PathBuf| {
                if !token_ok(&query) {
                    return deny();
                }
                if path.as_str().trim_start_matches('/').contains('.') {
                    return warp::http::Response::builder()
                        .status(warp::http::StatusCode::NOT_FOUND)
                        .body("".into())
                        .unwrap();
                }
                serve_index(&assets)
            },
        )
        .boxed();

    let routes = index_route
        .or(client_js)
        .or(ws_browser)
        .or(upload)
        .or(reserve)
        .or(stat)
        .or(download)
        .or(asset)
        .or(diag)
        .or(proxy)
        .or(assets)
        .or(fallback)
        .with(warp::log("headless"));

    // 原生侧主动发出的事件转发给所有浏览器。
    for name in [
        "request-log-local-matches",
        "question-correction-marked",
        "ocs-head-received",
        "model-call-request",
        "app-browser-control",
    ] {
        let hub = hub.clone();
        let event_name = name.to_string();
        app.listen_any(name, move |event| {
            let payload: Value = serde_json::from_str(event.payload()).unwrap_or(Value::Null);
            hub.broadcast(
                json!({"t": "event", "name": event_name, "payload": payload}).to_string(),
            );
        });
    }

    // bridge 靠 eval 注入，页面重载会丢，定时补一次（幂等，代价极小）。
    let bridge = BRIDGE_JS.to_string();
    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        for delay in [1500u64, 3000, 6000] {
            tokio::time::sleep(Duration::from_millis(delay)).await;
            if let Some(window) = handle.get_webview_window("main") {
                let _ = window.eval(bridge.clone());
            }
        }
        loop {
            tokio::time::sleep(Duration::from_secs(15)).await;
            if let Some(window) = handle.get_webview_window("main") {
                let _ = window.eval(bridge.clone());
            }
        }
    });

    let probe = hub.clone();
    tauri::async_runtime::spawn(async move {
        let addr: std::net::SocketAddr = match format!("{bind_host}:{bind_port}").parse() {
            Ok(addr) => addr,
            Err(error) => {
                eprintln!("[headless] 监听地址无效: {error}");
                return;
            }
        };
        println!("[headless] WebUI 已启动 http://{bind_host}:{bind_port}/");
        warp::serve(routes).run(addr).await;
    });

    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(60)).await;
            let count = probe.client_count();
            if count > 0 {
                println!("[headless] 在线浏览器连接: {count}");
            }
        }
    });

    Ok(())
}

const CLIENT_JS: &str = include_str!("client.js");
const BRIDGE_JS: &str = include_str!("bridge.js");


static GLOBAL_HUB: OnceLock<Arc<Hub>> = OnceLock::new();
static CHANNEL_INDEX: OnceLock<Mutex<HashMap<u64, usize>>> = OnceLock::new();

pub fn push_channel(id: u64, payload: Value) {
    if let Some(hub) = GLOBAL_HUB.get() {
        let is_done = payload.get("type").and_then(|v| v.as_str()) == Some("done");
        let idx = {
            let map = CHANNEL_INDEX.get_or_init(|| Mutex::new(HashMap::new()));
            let mut guard = map.lock();
            let entry = guard.entry(id).or_insert(0);
            let current = *entry;
            if is_done {
                guard.remove(&id);
            } else {
                *entry += 1;
            }
            current
        };
        hub.broadcast(
            json!({
                "t": "callback",
                "id": id,
                "args": [{"index": idx, "message": payload}]
            })
            .to_string(),
        );
    }
}

pub fn push_event(name: &str, payload: Value) {
    if let Some(hub) = GLOBAL_HUB.get() {
        hub.broadcast(json!({"t": "event", "name": name, "payload": payload}).to_string());
    }
}
