/**
 * 贴图窗口脚本：展示 Rust 侧注入的图片，支持拖动、滚轮缩放、复制、关闭与 Esc 关闭。
 */
;(function () {
  'use strict'

  var tauri = window.__TAURI__
  var invoke = function (cmd, args) {
    return tauri.core.invoke(cmd, args || {})
  }
  var currentWindow = tauri.window.getCurrentWindow()
  var SizeCtor =
    (tauri.window && tauri.window.PhysicalSize) || (tauri.dpi && tauri.dpi.PhysicalSize) || null
  var MIN_ZOOM = 0.25
  var MAX_ZOOM = 4

  var img = document.getElementById('pin-img')
  var view = document.getElementById('pin-view')
  var actions = document.getElementById('pin-actions')
  var closeBtn = document.getElementById('pin-close')
  var copyBtn = document.getElementById('pin-copy')
  var zoomLabel = document.getElementById('pin-zoom')

  var zoom = 1
  var baseSize = null
  var zoomLabelTimer = null

  /** 从 Rust 侧读取本贴图窗口的图片数据。 */
  invoke('pin_get_image')
    .then(function (dataURL) {
      if (img && dataURL) {
        img.src = dataURL
      }
    })
    .catch(function (error) {
      console.warn('[xsnap] 读取贴图图片失败:', error)
    })

  /** 记录初始尺寸（物理像素），作为滚轮缩放的基准。 */
  currentWindow
    .innerSize()
    .then(function (size) {
      baseSize = { width: size.width, height: size.height }
    })
    .catch(function (error) {
      console.warn('[xsnap] 读取贴图尺寸失败:', error)
    })

  /** 提示当前缩放比例。 */
  function showZoomLabel() {
    if (!zoomLabel) return
    zoomLabel.textContent = Math.round(zoom * 100) + '%'
    zoomLabel.classList.add('show')
    if (zoomLabelTimer) clearTimeout(zoomLabelTimer)
    zoomLabelTimer = setTimeout(function () {
      zoomLabel.classList.remove('show')
      zoomLabelTimer = null
    }, 1200)
  }

  /** 按比例缩放贴图窗口（保持原始宽高比）。 */
  function applyZoom(next) {
    next = Math.min(MAX_ZOOM, Math.max(MIN_ZOOM, next))
    if (!baseSize || !SizeCtor || Math.abs(next - zoom) < 0.001) return
    zoom = next
    var width = Math.max(48, Math.round(baseSize.width * zoom))
    var height = Math.max(48, Math.round(baseSize.height * zoom))
    currentWindow.setSize(new SizeCtor(width, height)).catch(function (error) {
      console.warn('[xsnap] 缩放贴图失败:', error)
    })
    showZoomLabel()
  }

  view.addEventListener(
    'wheel',
    function (event) {
      event.preventDefault()
      if (event.deltaY === 0) return
      applyZoom(zoom * (event.deltaY < 0 ? 1.12 : 1 / 1.12))
    },
    { passive: false }
  )

  /** 拖动窗口。 */
  view.addEventListener('mousedown', function (event) {
    if (event.button !== 0) return
    if (actions && actions.contains(event.target)) return
    event.preventDefault()
    currentWindow.startDragging().catch(function () {
      /* 忽略拖动异常 */
    })
  })

  /** 复制贴图图片到剪贴板。 */
  function copyPin() {
    if (!img || !img.src) return
    invoke('copy_image', { dataUrl: img.src })
      .then(function (ok) {
        if (!ok) return
        if (zoomLabel) {
          zoomLabel.textContent = '已复制'
          zoomLabel.classList.add('show')
          if (zoomLabelTimer) clearTimeout(zoomLabelTimer)
          zoomLabelTimer = setTimeout(function () {
            zoomLabel.classList.remove('show')
            zoomLabelTimer = null
          }, 1200)
        }
      })
      .catch(function (error) {
        console.warn('[xsnap] 复制贴图失败:', error)
      })
  }

  /** 关闭贴图窗口。 */
  function closePin() {
    currentWindow.close().catch(function () {
      /* 忽略关闭异常 */
    })
  }

  closeBtn.addEventListener('click', function (event) {
    event.stopPropagation()
    closePin()
  })

  if (copyBtn) {
    copyBtn.addEventListener('click', function (event) {
      event.stopPropagation()
      copyPin()
    })
  }

  window.addEventListener('keydown', function (event) {
    if (event.key === 'Escape') {
      event.preventDefault()
      closePin()
      return
    }
    if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === 'c') {
      event.preventDefault()
      copyPin()
    }
  })
})()
