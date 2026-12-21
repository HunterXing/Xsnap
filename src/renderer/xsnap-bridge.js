/**
 * window.xsnap：设置页 / 赞赏页使用的 Tauri 桥接 API（对应原预加载脚本暴露的接口）。
 */
;(function () {
  'use strict'

  var tauri = window.__TAURI__
  var invoke = function (cmd, args) {
    return tauri.core.invoke(cmd, args || {})
  }

  // 确保 ztools.dbStorage 的缓存就绪（settings 页的翻译设置依赖它）。
  window.__xsnapDbReady = invoke('db_get_all')
    .then(function (map) {
      window.__xsnapDb = map && typeof map === 'object' ? map : {}
      return window.__xsnapDb
    })
    .catch(function (error) {
      console.warn('[xsnap] 读取本地存储失败:', error)
      window.__xsnapDb = {}
      return window.__xsnapDb
    })

  window.xsnap = {
    getSettings: function () {
      return invoke('settings_get')
    },
    setSettings: function (patch) {
      return invoke('settings_set', { patch: patch || {} })
    },
    getAppInfo: function () {
      return invoke('app_info')
    },
    chooseDirectory: function () {
      return invoke('choose_directory')
    },
    checkUpdate: function () {
      return invoke('check_update')
    },
    downloadUpdate: function () {
      return invoke('download_update')
    },
    openExternal: function (url) {
      return invoke('open_external', { url: String(url) })
    },
    openDonate: function () {
      return invoke('open_donate')
    },
    getDonateImages: function () {
      return invoke('get_donate_images')
    },
    onUpdateState: function (callback) {
      return tauri.event.listen('xsnap:update-state', function (event) {
        callback(event.payload)
      })
    },
    onNavigate: function (callback) {
      return tauri.event.listen('xsnap:navigate', function (event) {
        callback(event.payload)
      })
    }
  }
})()
