/*
 * ZError Headless WebUI —— 浏览器侧的 Tauri IPC 垫片。
 *
 * 由 headless 服务注入到 index.html 的 <head> 里，先于所有模块脚本执行，
 * 因此 `window.__TAURI_INTERNALS__` 在应用启动时已经就绪。
 *
 * 约定：回调 id 从 1e9 起分配，避免与桌面 webview 自身的 id 段冲突；
 * 桌面侧 bridge.js 见到 >=1e9 的 runCallback 会转回来，于是 Channel 与
 * 事件回调在浏览器里能原样落地。
 */
(function () {
  'use strict';
  if (window.__ZERROR_HEADLESS__) return;
  window.__ZERROR_HEADLESS__ = true;

  // 非 HTTPS 局域网 IP 访问时浏览器不提供 crypto.randomUUID，补齐垫片避免 secureFetch 等调用报错
  if (typeof crypto !== 'undefined' && typeof crypto.randomUUID !== 'function' && typeof crypto.getRandomValues === 'function') {
    crypto.randomUUID = function () {
      var b = new Uint8Array(16);
      crypto.getRandomValues(b);
      b[6] = (b[6] & 0x0f) | 0x40;
      b[8] = (b[8] & 0x3f) | 0x80;
      var h = Array.from(b, function (x) { return x.toString(16).padStart(2, '0'); }).join('');
      return h.slice(0, 8) + '-' + h.slice(8, 12) + '-' + h.slice(12, 16) + '-' + h.slice(16, 20) + '-' + h.slice(20);
    };
  }

  var CALLBACK_BASE = 1000000000;
  var NOT_LOCAL = {};

  var cbSeq = CALLBACK_BASE + Math.floor(Math.random() * 1000000000);
  var callbacks = new Map();
  var pending = new Map();
  var listeners = new Map();
  var reqSeq = 0;

  var ws = null;
  var open = false;
  var queue = [];

  function tokenValue() {
    try {
      return new URL(location.href).searchParams.get('token') || '';
    } catch (error) {
      return '';
    }
  }

  function withToken(path) {
    var token = tokenValue();
    if (!token) return path;
    return path + (path.indexOf('?') >= 0 ? '&' : '?') + 'token=' + encodeURIComponent(token);
  }

  // ------------------------------------------------------------ 连接

  function sendRaw(text) {
    if (ws && ws.readyState === 1) {
      ws.send(text);
      return true;
    }
    return false;
  }

  function failAll(reason) {
    pending.forEach(function (entry) {
      try {
        entry.reject(reason);
      } catch (error) {}
    });
    pending.clear();
  }

  function connect() {
    var proto = location.protocol === 'https:' ? 'wss:' : 'ws:';
    try {
      ws = new WebSocket(proto + '//' + location.host + withToken('/__headless/ws'));
    } catch (error) {
      setTimeout(connect, 1500);
      return;
    }

    ws.onopen = function () {
      open = true;
      while (queue.length) sendRaw(queue.shift());
    };

    ws.onmessage = function (event) {
      var msg;
      try {
        msg = JSON.parse(event.data);
      } catch (error) {
        return;
      }
      if (msg.t === 'done') {
        var entry = pending.get(msg.req);
        if (!entry) return;
        pending.delete(msg.req);
        if (msg.ok) entry.resolve(msg.v);
        else entry.reject(msg.e === undefined || msg.e === null ? '命令执行失败' : msg.e);
      } else if (msg.t === 'reset') {
        failAll('桌面内核已重载，请重试');
      } else if (msg.t === 'event') {
        emitLocal(msg.name, msg.payload);
      } else if (msg.t === 'callback') {
        runCallback(msg.id, msg.args);
      }
    };

    ws.onclose = function () {
      open = false;
      failAll('连接已断开，正在重连');
      setTimeout(connect, 900);
    };
  }

  function push(text) {
    if (!sendRaw(text)) {
      if (queue.length < 512) queue.push(text);
    }
  }

  // ------------------------------------------------------------ 回调

  function transformCallback(callback, once) {
    var id = cbSeq++;
    if (typeof callback === 'function') callbacks.set(id, { fn: callback, once: !!once });
    return id;
  }

  function runCallback(id, args) {
    var entry = callbacks.get(id);
    if (!entry) return;
    if (entry.once) callbacks.delete(id);
    var list = Array.isArray(args) ? args : [args];
    try {
      entry.fn.apply(null, list);
    } catch (error) {
      console.error('[headless] 回调出错', error);
    }
  }

  // ------------------------------------------------------------ 事件

  function emitLocal(name, payload) {
    var map = listeners.get(name);
    if (!map) return;
    map.forEach(function (entry, id) {
      if (entry.once) map.delete(id);
      try {
        entry.fn({ event: name, id: id, payload: payload });
      } catch (error) {
        console.error('[headless] 事件处理器出错', error);
      }
    });
  }

  // ------------------------------------------------------------ 本地插件

  function pickFiles(options) {
    options = options || {};
    return new Promise(function (resolve) {
      var input = document.createElement('input');
      input.type = 'file';
      input.multiple = !!options.multiple;
      if (Array.isArray(options.filters) && options.filters.length) {
        var accept = [];
        options.filters.forEach(function (filter) {
          (filter.extensions || []).forEach(function (ext) {
            accept.push('.' + String(ext).replace(/^\./, ''));
          });
        });
        if (accept.length) input.accept = accept.join(',');
      }
      input.style.display = 'none';
      document.body.appendChild(input);

      var settled = false;
      function done(value) {
        if (settled) return;
        settled = true;
        if (input.parentNode) input.parentNode.removeChild(input);
        resolve(value);
      }

      input.addEventListener('cancel', function () {
        done(options.multiple ? [] : null);
      });
      input.onchange = function () {
        var files = Array.prototype.slice.call(input.files || []);
        var paths = [];
        var chain = Promise.resolve();
        files.forEach(function (file) {
          chain = chain.then(function () {
            return upload(file).then(function (path) {
              if (path) paths.push(path);
            });
          });
        });
        chain.then(function () {
          done(options.multiple ? paths : paths[0] || null);
        });
      };
      input.click();
    });
  }

  function upload(file) {
    return fetch(withToken('/__headless/upload'), {
      method: 'POST',
      headers: { 'x-zerror-name': encodeURIComponent(file.name) },
      body: file,
    })
      .then(function (response) {
        return response.json();
      })
      .then(function (data) {
        return data && data.ok ? data.path : null;
      })
      .catch(function () {
        return null;
      });
  }

  function reserve(name) {
    return fetch(withToken('/__headless/reserve?name=' + encodeURIComponent(name || 'export.bin')))
      .then(function (response) {
        return response.json();
      })
      .then(function (data) {
        if (!data || !data.ok) return null;
        watchExport(data.path);
        return data.path;
      })
      .catch(function () {
        return null;
      });
  }

  /** 桌面端把文件写到容器里之后，浏览器这边要真正把字节拿到手。 */
  function watchExport(path) {
    var started = Date.now();
    var lastSize = -1;
    var stable = 0;
    function tick() {
      if (Date.now() - started > 120000) return;
      fetch(withToken('/__headless/stat?path=' + encodeURIComponent(path)))
        .then(function (response) {
          return response.json();
        })
        .then(function (data) {
          if (data && data.ok && data.exists && data.size > 0) {
            if (data.size === lastSize) stable += 1;
            else stable = 0;
            lastSize = data.size;
            if (stable >= 1) {
              triggerDownload(path);
              return;
            }
          }
          setTimeout(tick, 400);
        })
        .catch(function () {
          setTimeout(tick, 800);
        });
    }
    setTimeout(tick, 400);
  }

  function triggerDownload(path) {
    var anchor = document.createElement('a');
    anchor.href = withToken('/__headless/download?path=' + encodeURIComponent(path));
    anchor.rel = 'noopener';
    anchor.style.display = 'none';
    document.body.appendChild(anchor);
    anchor.click();
    setTimeout(function () {
      if (anchor.parentNode) anchor.parentNode.removeChild(anchor);
    }, 4000);
  }

  function copyText(text) {
    if (navigator.clipboard && navigator.clipboard.writeText) {
      return navigator.clipboard.writeText(text);
    }
    var area = document.createElement('textarea');
    area.value = text;
    area.style.position = 'fixed';
    area.style.opacity = '0';
    document.body.appendChild(area);
    area.select();
    try {
      document.execCommand('copy');
    } catch (error) {}
    document.body.removeChild(area);
    return Promise.resolve();
  }

  function readClipboard() {
    if (navigator.clipboard && navigator.clipboard.readText) {
      return navigator.clipboard.readText();
    }
    return Promise.resolve('');
  }

  function localCall(cmd, args) {
    switch (cmd) {
      case 'plugin:event|listen': {
        var name = args.event;
        if (!listeners.has(name)) listeners.set(name, new Map());
        var entry = callbacks.get(args.handler);
        if (entry) listeners.get(name).set(args.handler, entry);
        return args.handler;
      }
      case 'plugin:event|unlisten': {
        var map = listeners.get(args.event);
        if (map) map.delete(args.eventId);
        return null;
      }
      case 'plugin:event|emit':
      case 'plugin:event|emit_to': {
        emitLocal(args.event, args.payload);
        push(JSON.stringify({ t: 'emit', name: args.event, payload: args.payload }));
        return null;
      }
      case 'plugin:dialog|open':
        return pickFiles(args.options);
      case 'plugin:dialog|save':
        return reserve((args.options && (args.options.defaultPath || args.options.title)) || 'export.bin');
      case 'plugin:dialog|message':
        window.alert(args.message);
        return null;
      case 'plugin:dialog|ask':
      case 'plugin:dialog|confirm':
        return Promise.resolve(window.confirm(args.message));
      case 'plugin:clipboard-manager|write_text':
        return copyText(args.text).catch(function () {});
      case 'plugin:clipboard-manager|read_text':
        return readClipboard();
      case 'plugin:clipboard-manager|clear':
        return null;
      case 'plugin:process|exit':
      case 'plugin:process|restart':
        return null;
      case 'plugin:app|version':
        return 'headless';
      case 'plugin:app|name':
        return 'ZError';
      case 'plugin:app|tauri_version':
        return '2';
      case 'plugin:window|close':
      case 'plugin:window|destroy':
        return null;
      default:
        return NOT_LOCAL;
    }
  }

  // ------------------------------------------------------------ 远程调用

  function replacer(key, value) {
    if (typeof value === 'function') return transformCallback(value, false);
    if (value instanceof Map) return Object.fromEntries(value);
    if (value instanceof Set) return Array.from(value);
    return value;
  }

  function remoteCall(cmd, args) {
    return new Promise(function (resolve, reject) {
      var req = 'r' + ++reqSeq + '-' + Math.random().toString(36).slice(2, 10);
      var timer = setTimeout(function () {
        if (pending.has(req)) {
          pending.delete(req);
          reject('请求超时：' + cmd);
        }
      }, 300000);
      pending.set(req, {
        resolve: function (value) {
          clearTimeout(timer);
          resolve(value);
        },
        reject: function (reason) {
          clearTimeout(timer);
          reject(reason);
        },
      });
      var payload;
      try {
        payload = JSON.stringify({ t: 'call', req: req, cmd: cmd, args: args || {} }, replacer);
      } catch (error) {
        pending.delete(req);
        clearTimeout(timer);
        reject('参数无法序列化：' + error.message);
        return;
      }
      push(payload);
    });
  }

  function invoke(cmd, args) {
    var local = localCall(cmd, args || {});
    if (local !== NOT_LOCAL) return Promise.resolve(local);
    return remoteCall(cmd, args);
  }

  // ------------------------------------------------------------ 对外接口

  var metadata = {
    currentWindow: { label: 'main' },
    currentWebview: { label: 'main', windowLabel: 'main' },
    windows: [{ label: 'main' }],
    webviews: [{ label: 'main', windowLabel: 'main' }],
  };

  window.__TAURI_INTERNALS__ = {
    invoke: invoke,
    transformCallback: transformCallback,
    runCallback: runCallback,
    metadata: metadata,
    convertFileSrc: function (path) {
      return withToken('/__headless/asset?path=' + encodeURIComponent(path));
    },
    postMessage: function () {},
    plugins: {},
  };

  // 少数代码路径靠这个判定是否处于 Tauri 环境
  if (!window.__TAURI__) {
    window.__TAURI__ = {
      core: { invoke: invoke, transformCallback: transformCallback, convertFileSrc: window.__TAURI_INTERNALS__.convertFileSrc },
      event: {
        listen: function (name, handler, options) {
          var id = transformCallback(handler, options && options.once);
          return invoke('plugin:event|listen', { event: name, target: { kind: 'Any' }, handler: id }).then(function () {
            return function () {
              return invoke('plugin:event|unlisten', { event: name, eventId: id });
            };
          });
        },
        emit: function (name, payload) {
          return invoke('plugin:event|emit', { event: name, payload: payload });
        },
      },
    };
  }

  connect();
})();
