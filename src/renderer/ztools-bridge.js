/**
 * Xsnap 的 window.ztools 兼容层：把原 ztools 截图插件的宿主 API 映射到 Tauri 命令。
 * dbStorage 使用内存缓存，保持 translate-core.js 中同步 getItem 的语义。
 */
;(function () {
  'use strict'

  var tauri = window.__TAURI__
  var invoke = function (cmd, args) {
    return tauri.core.invoke(cmd, args || {})
  }

  var dbReady = invoke('db_get_all')
    .then(function (map) {
      window.__xsnapDb = map && typeof map === 'object' ? map : {}
      return window.__xsnapDb
    })
    .catch(function (error) {
      console.warn('[xsnap] 读取本地存储失败:', error)
      window.__xsnapDb = {}
      return window.__xsnapDb
    })

  /** 调试日志：转发到 Rust 侧 stderr，方便排查渲染进程异常。 */
  window.__xsnapLog = function (message) {
    invoke('js_log', { message: String(message) }).catch(function () {})
  }

  /** 经 Rust 侧发出的 HTTP 请求（绕过 WebView CORS，并沿用系统代理环境变量）。 */
  window.__xsnapFetch = function (url, options) {
    var opts = options || {}
    var headers = {}
    if (opts.headers) {
      Object.keys(opts.headers).forEach(function (key) {
        headers[key] = String(opts.headers[key])
      })
    }
    return invoke('http_request', {
      url: String(url),
      options: {
        method: opts.method || 'GET',
        headers: headers,
        body: opts.body != null ? String(opts.body) : null
      }
    }).then(function (res) {
      return {
        ok: res.status >= 200 && res.status < 300,
        status: res.status,
        url: typeof res.url === 'string' ? res.url : '',
        text: function () {
          return Promise.resolve(res.body || '')
        },
        json: function () {
          return Promise.resolve().then(function () {
            return JSON.parse(res.body || 'null')
          })
        }
      }
    })
  }
  window.addEventListener('error', function (event) {
    window.__xsnapLog(
      'window error: ' + (event.message || '') + ' @' + (event.filename || '') + ':' + (event.lineno || 0)
    )
  })
  window.addEventListener('unhandledrejection', function (event) {
    var reason = event.reason
    window.__xsnapLog(
      'unhandledrejection: ' + (reason && (reason.stack || reason.message) ? reason.stack || reason.message : reason)
    )
  })

  window.ztools = {
    /** 本地键值缓存就绪 Promise。 */
    ready: dbReady,

    /** 显式等待缓存就绪。 */
    initDb: function () {
      return dbReady
    },

    /** 是否 Windows（同步，读 UA）。 */
    isWindows: function () {
      return /Windows/i.test(navigator.userAgent || navigator.platform || '')
    },

    /** 获取所有显示器（含逻辑坐标与缩放比）。 */
    getAllDisplays: function () {
      return invoke('get_displays').then(function (list) {
        return (list || []).map(function (item) {
          return {
            id: String(item.id),
            bounds: { x: item.x, y: item.y, width: item.width, height: item.height },
            size: { width: item.width, height: item.height },
            scaleFactor: item.scaleFactor || 1,
            primary: Boolean(item.primary)
          }
        })
      })
    },

    /** 读取 Rust 侧预捕获的指定显示器画面（PNG data URL）。 */
    getCaptureImage: function (displayId) {
      return invoke('get_capture_image', { displayId: String(displayId) })
    },

    /** 覆盖层首帧就绪，通知 Rust 显示窗口。 */
    signalReady: function () {
      return invoke('overlay_ready')
    },

    /** 覆盖层页面心跳：页面卡死时 Rust 侧借此判断并兜底响应 Esc。 */
    heartbeat: function () {
      return invoke('overlay_heartbeat').catch(function () {
        return false
      })
    },

    /** 调试日志（写入 Rust 标准错误）。 */
    log: function (message) {
      return invoke('js_log', { message: String(message) }).catch(function () {})
    },

    /** 结束截图会话（关闭全部覆盖层）。 */
    finishSession: function () {
      return invoke('finish_session')
    },

    /** 主窗口在 Tauri 下即设置窗，截图时已由 Rust 隐藏，这里保持兼容。 */
    hideMainWindow: function () {
      return Promise.resolve(true)
    },

    /** 解析系统目录（pictures 会优先返回自定义保存目录）。 */
    getPath: function (name) {
      return invoke('get_path', { name: String(name || '') })
    },

    /** 复制图片到系统剪贴板。 */
    copyImage: function (dataURL) {
      return invoke('copy_image', { dataUrl: String(dataURL) })
    },

    /** 复制文本到系统剪贴板。 */
    copyText: function (text) {
      return invoke('copy_text', { text: String(text) })
    },

    /** 弹出保存文件对话框，返回选择的路径或 null。 */
    showSaveDialog: function (options) {
      var opts = options || {}
      return invoke('show_save_dialog', {
        title: opts.title || null,
        defaultPath: opts.defaultPath || null,
        filters: opts.filters || null
      })
    },

    /** 写入文件（支持 base64 编码）。 */
    writeFile: function (filePath, data, encoding) {
      return invoke('write_file', {
        path: String(filePath),
        data: String(data),
        encoding: encoding || null
      })
    },

    /** OCR 文字识别。 */
    ocr: function (dataURL, options) {
      var opts = options || {}
      return invoke('ocr_image', {
        dataUrl: String(dataURL),
        lang: opts.lang || null
      })
    },

    /** 创建置顶贴图窗口。 */
    createPin: function (dataURL, bounds) {
      return invoke('create_pin', { dataUrl: String(dataURL), bounds: bounds })
    },

    /** 启动滚动长截图（bounds 为选区屏幕逻辑坐标）。 */
    startLongCapture: function (bounds) {
      return invoke('longcap_start', { bounds: bounds })
    },

    /** 启动区域录屏（bounds 为选区屏幕逻辑坐标）。 */
    startRecording: function (bounds) {
      return invoke('record_start', { bounds: bounds })
    },

    dbStorage: {
      getItem: function (key) {
        var db = window.__xsnapDb
        return db && Object.prototype.hasOwnProperty.call(db, key) ? db[key] : undefined
      },
      setItem: function (key, value) {
        window.__xsnapDb = window.__xsnapDb || {}
        window.__xsnapDb[key] = value
        invoke('db_set', { key: String(key), value: value }).catch(function (error) {
          console.warn('[xsnap] 保存本地存储失败:', error)
        })
      },
      removeItem: function (key) {
        if (window.__xsnapDb) delete window.__xsnapDb[key]
        invoke('db_remove', { key: String(key) }).catch(function (error) {
          console.warn('[xsnap] 删除本地存储失败:', error)
        })
      }
    }
  }
})()
