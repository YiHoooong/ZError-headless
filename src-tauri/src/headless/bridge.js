/*
 * ZError Headless WebUI —— 桌面 webview 侧的执行器。
 *
 * 由 Rust 侧用 eval 注入到 main webview。它不做业务，只做三件事：
 *   1. 暴露 __zheadless_run(req, cmd, argsJson)，交给真正的 __TAURI_INTERNALS__ 执行；
 *   2. 结果用 invoke('headless_reply') 回填给 Rust，再转给浏览器；
 *   3. 把回调 id >= 1e9 的 runCallback 转回浏览器（Channel、事件都靠它）。
 *
 * 之所以不让 webview 直接连 WebSocket：WebKitGTK 上那条连接握手后数据不通
 * （同一路由在 node 里完全正常），而 eval / invoke 是 Tauri 自己的通道，稳定。
 */
(function () {
  'use strict';

  var CALLBACK_FLOOR = 1000000000;

  function internals() {
    return window.__TAURI_INTERNALS__;
  }

  function patchCallbacks() {
    try {
      var api = internals();
      if (!api || typeof api.runCallback !== 'function' || api.__zheadless_patched) return;
      var original = api.runCallback.bind(api);
      api.runCallback = function (id) {
        var args = Array.prototype.slice.call(arguments, 1);
        if (typeof id === 'number' && id >= CALLBACK_FLOOR) {
          try {
            api.invoke('headless_callback', { id: id, args: args });
          } catch (error) {}
          return undefined;
        }
        return original.apply(null, [id].concat(args));
      };
      api.__zheadless_patched = true;
    } catch (error) {}
  }

  function note(message) {
    try {
      fetch('http://127.0.0.1:' + (window.__ZHEADLESS_PORT__ || 8080) + '/__headless/diag', {
        method: 'POST',
        body: 'bridge: ' + message,
      }).catch(function () {});
    } catch (error) {}
  }

  function reply(payload) {
    var api = internals();
    if (!api || typeof api.invoke !== 'function') {
      note('no-internals');
      return;
    }
    try {
      api.invoke('headless_reply', payload).catch(function (error) {
        note('reply-failed ' + (error && error.message ? error.message : error));
      });
    } catch (error) {
      note('reply-throw ' + error);
    }
  }

  window.__zheadless_run = function (req, cmd, argsJson) {
    patchCallbacks();
    var api = internals();
    if (!api || typeof api.invoke !== 'function') {
      reply({ req: req, ok: false, error: '桌面内核尚未初始化' });
      return;
    }
    var args = {};
    try {
      args = JSON.parse(argsJson || '{}');
    } catch (error) {
      args = {};
    }
    Promise.resolve()
      .then(function () {
        return api.invoke(cmd, args);
      })
      .then(function (value) {
        reply({ req: req, ok: true, value: value === undefined ? null : value });
      })
      .catch(function (error) {
        reply({
          req: req,
          ok: false,
          error: typeof error === 'string' ? error : (error && error.message) || String(error),
        });
      });
  };

  patchCallbacks();
  // 页面可能在补丁生效前就注册了回调，重复注入时再补一次
  setInterval(patchCallbacks, 2000);

  // 心跳：用来判断 webview 里的页面是否被 WebKit 挂起（容器排障用）
  function beat() {
    try {
      fetch('http://127.0.0.1:' + (window.__ZHEADLESS_PORT__ || 8080) + '/__headless/diag', {
        method: 'POST',
        body:
          'beat vis=' +
          document.visibilityState +
          ' hidden=' +
          document.hidden +
          ' run=' +
          typeof window.__zheadless_run,
      }).catch(function () {});
    } catch (error) {}
  }
  if (!window.__zheadless_beating__) {
    window.__zheadless_beating__ = true;
    beat();
    setInterval(beat, 8000);
  }
})();
