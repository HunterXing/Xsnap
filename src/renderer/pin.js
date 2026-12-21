/**
 * 贴图窗口脚本：展示 Rust 侧注入的图片，支持拖动、关闭与 Esc 关闭。
 */
;(function () {
  'use strict'

  var tauri = window.__TAURI__
  var invoke = function (cmd, args) {
    return tauri.core.invoke(cmd, args || {})
  }
  var currentWindow = tauri.window.getCurrentWindow()

  var img = document.getElementById('pin-img')
  var view = document.getElementById('pin-view')
  var closeBtn = document.getElementById('pin-close')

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

  /** 拖动窗口。 */
  view.addEventListener('mousedown', function (event) {
    if (event.button !== 0) return
    if (closeBtn && (event.target === closeBtn || closeBtn.contains(event.target))) return
    event.preventDefault()
    currentWindow.startDragging().catch(function () {
      /* 忽略拖动异常 */
    })
  })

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

  window.addEventListener('keydown', function (event) {
    if (event.key === 'Escape') {
      event.preventDefault()
      closePin()
    }
  })
})()
