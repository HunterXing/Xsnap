/**
 * Xsnap 设置页逻辑：通用设置（快捷键 / 开机自启 / 保存目录 / OCR 语言 / 自动更新）、
 * 翻译设置（复用 translate-core.js）与关于（版本 / 更新检查 / 链接）。
 */
;(function () {
  'use strict'

  var api = window.xsnap
  var state = {
    settings: null,
    info: null,
    platform: 'linux',
    recording: false,
    pendingUpdate: null
  }

  /** 按 id 取元素。 */
  function byId(id) {
    var node = document.getElementById(id)
    if (!node) throw new Error('缺少设置页元素: ' + id)
    return node
  }

  var toastTimer = null

  /** 底部 toast 提示。 */
  function toast(text, isError) {
    var node = byId('toast')
    node.textContent = text
    node.classList.toggle('error', Boolean(isError))
    node.classList.remove('hidden')
    if (toastTimer) clearTimeout(toastTimer)
    toastTimer = setTimeout(function () {
      node.classList.add('hidden')
    }, 2200)
  }

  /** 切换分栏。 */
  function activateTab(tab) {
    var target = tab || 'general'
    var buttons = document.querySelectorAll('.nav-item')
    for (var i = 0; i < buttons.length; i += 1) {
      buttons[i].classList.toggle('active', buttons[i].getAttribute('data-tab') === target)
    }
    var panels = document.querySelectorAll('.panel')
    for (var j = 0; j < panels.length; j += 1) {
      panels[j].classList.toggle('active', panels[j].getAttribute('data-panel') === target)
    }
  }

  // ---------------------------------------------------------------------------
  // 快捷键
  // ---------------------------------------------------------------------------

  /** 把 Electron accelerator 转成更好看的按键文案。 */
  function prettyShortcut(accelerator, platform) {
    if (!accelerator) return ''
    var isMac = platform === 'darwin'
    return accelerator
      .split('+')
      .map(function (part) {
        var token = part.trim()
        if (token === 'CommandOrControl' || token === 'CmdOrCtrl') return isMac ? '⌘' : 'Ctrl'
        if (token === 'Command' || token === 'Cmd') return '⌘'
        if (token === 'Control' || token === 'Ctrl') return isMac ? '⌃' : 'Ctrl'
        if (token === 'Alt' || token === 'Option') return isMac ? '⌥' : 'Alt'
        if (token === 'Shift') return isMac ? '⇧' : 'Shift'
        if (token === 'Super' || token === 'Meta') return isMac ? '⌘' : 'Super'
        return token
      })
      .join(isMac ? ' ' : ' + ')
  }

  /**
   * 从键盘事件生成 Electron accelerator。
   * @returns {{value:string}|{error:string}|null} null = 纯修饰键按键，继续等待。
   */
  function buildAccelerator(event, platform) {
    var modifierNames = ['Control', 'Shift', 'Alt', 'Meta', 'CapsLock']
    if (modifierNames.indexOf(event.key) >= 0) return null

    var modifiers = []
    if (event.ctrlKey) modifiers.push(platform === 'darwin' ? 'Control' : 'Ctrl')
    if (event.metaKey) modifiers.push(platform === 'darwin' ? 'Command' : 'Super')
    if (event.altKey) modifiers.push('Alt')
    if (event.shiftKey) modifiers.push('Shift')

    var key = event.key
    if (event.code && /^Key[A-Z]$/.test(event.code)) key = event.code.slice(3)
    else if (event.code && /^Digit[0-9]$/.test(event.code)) key = event.code.slice(5)
    else if (key === ' ') key = 'Space'
    else if (key.length === 1) key = key.toUpperCase()

    var specials = [
      'Space',
      'Tab',
      'Backspace',
      'Delete',
      'Enter',
      'Escape',
      'Up',
      'Down',
      'Left',
      'Right',
      'Home',
      'End',
      'PageUp',
      'PageDown',
      'Insert',
      'PrintScreen'
    ]
    var isFunctionKey = /^F([1-9]|1[0-9]|2[0-4])$/.test(key)
    var isCharKey = /^[A-Z0-9]$/.test(key)
    if (!isFunctionKey && !isCharKey && specials.indexOf(key) < 0) {
      return { error: '不支持的按键，请使用字母、数字或功能键' }
    }
    if (modifiers.length === 0 && !isFunctionKey) {
      return { error: '请同时按下修饰键（Ctrl / Alt / Shift / ⌘）' }
    }
    return { value: modifiers.concat([key]).join('+') }
  }

  /** 刷新快捷键输入框的显示值。 */
  function renderShortcut() {
    var input = byId('shortcut-input')
    if (state.recording) return
    input.value = prettyShortcut(state.settings.shortcut, state.platform)
  }

  /** 初始化快捷键录制交互。 */
  function initShortcut() {
    var input = byId('shortcut-input')

    input.addEventListener('focus', function () {
      state.recording = true
      input.classList.add('recording')
      input.value = '按下组合键…'
    })

    input.addEventListener('blur', function () {
      state.recording = false
      input.classList.remove('recording')
      renderShortcut()
    })

    input.addEventListener('keydown', async function (event) {
      if (!state.recording) return
      event.preventDefault()
      event.stopPropagation()
      if (event.key === 'Escape') {
        input.blur()
        return
      }
      var result = buildAccelerator(event, state.platform)
      if (!result) return
      if (result.error) {
        toast(result.error, true)
        return
      }
      var response = await api.setSettings({ shortcut: result.value })
      if (response && response.shortcutOk) {
        state.settings = response.settings
        state.recording = false
        input.classList.remove('recording')
        input.blur()
        toast('已保存快捷键：' + prettyShortcut(result.value, state.platform))
      } else {
        toast('该快捷键被其它程序占用或无法注册，请换一个', true)
      }
    })
  }

  // ---------------------------------------------------------------------------
  // 通用设置
  // ---------------------------------------------------------------------------

  /** 刷新保存目录显示。 */
  function renderSaveDir() {
    var label = byId('save-dir-label')
    var custom = state.settings.saveDir
    if (custom) {
      label.textContent = custom
    } else {
      var fallback = state.info && state.info.defaultSaveDir ? state.info.defaultSaveDir : ''
      label.textContent = fallback ? fallback + '（默认）' : '（系统图片目录）'
    }
  }

  /** 初始化通用设置控件。 */
  function initGeneral() {
    var autostart = byId('autostart-toggle')
    var autoupdate = byId('autoupdate-toggle')
    var ocrLang = byId('ocr-lang')
    var captureDelay = byId('capture-delay')

    captureDelay.addEventListener('change', async function () {
      var delay = Number(captureDelay.value) || 0
      var response = await api.setSettings({ captureDelay: delay })
      state.settings = response.settings
      toast(delay > 0 ? '已开启截图延迟：' + delay + ' 秒' : '已关闭截图延迟')
    })

    autostart.addEventListener('change', async function () {
      var response = await api.setSettings({ autoStart: autostart.checked })
      state.settings = response.settings
      toast(autostart.checked ? '已开启开机自启' : '已关闭开机自启')
    })

    autoupdate.addEventListener('change', async function () {
      var response = await api.setSettings({ autoCheckUpdate: autoupdate.checked })
      state.settings = response.settings
      toast(autoupdate.checked ? '已开启自动检查更新' : '已关闭自动检查更新')
    })

    ocrLang.addEventListener('change', async function () {
      var response = await api.setSettings({ ocrLang: ocrLang.value })
      state.settings = response.settings
      toast('已保存 OCR 语言设置')
    })

    byId('choose-dir').addEventListener('click', async function () {
      var dir = await api.chooseDirectory()
      if (!dir) return
      var response = await api.setSettings({ saveDir: dir })
      state.settings = response.settings
      renderSaveDir()
      toast('已更新默认保存目录')
    })

    byId('reset-dir').addEventListener('click', async function () {
      var response = await api.setSettings({ saveDir: '' })
      state.settings = response.settings
      renderSaveDir()
      toast('已恢复为系统图片目录')
    })
  }

  // ---------------------------------------------------------------------------
  // 翻译设置（复用 translate-core.js）
  // ---------------------------------------------------------------------------

  function initTranslate() {
    var core = window.ScreenshotTranslate
    if (!core) return
    var providerSelect = byId('provider')
    var ruleSelect = byId('rule')

    core.PROVIDERS.forEach(function (item) {
      var option = document.createElement('option')
      option.value = item.value
      option.textContent = item.label
      providerSelect.appendChild(option)
    })
    core.RULES.forEach(function (item) {
      var option = document.createElement('option')
      option.value = item.value
      option.textContent = item.label
      ruleSelect.appendChild(option)
    })

    function readForm() {
      return {
        provider: providerSelect.value,
        youdaoAppKey: byId('youdao-app-key').value,
        youdaoAppSecret: byId('youdao-app-secret').value,
        rule: ruleSelect.value
      }
    }

    function fillForm(settings) {
      var clean = core.sanitizeSettings(settings)
      providerSelect.value = clean.provider
      byId('youdao-app-key').value = clean.youdaoAppKey
      byId('youdao-app-secret').value = clean.youdaoAppSecret
      ruleSelect.value = clean.rule
      syncProviderFields()
    }

    function syncProviderFields() {
      var isYoudao = providerSelect.value === 'youdao'
      byId('youdao-fields').classList.toggle('hidden', !isYoudao)
    }

    function setStatus(node, text, isError) {
      node.textContent = text
      node.classList.toggle('error', Boolean(isError))
    }

    fillForm(core.loadSettings())
    providerSelect.addEventListener('change', syncProviderFields)

    byId('save-form').addEventListener('submit', function (event) {
      event.preventDefault()
      try {
        core.saveSettings(readForm())
        setStatus(byId('save-status'), '已保存，截图翻译会立即使用新设置')
        toast('翻译设置已保存')
      } catch (error) {
        setStatus(
          byId('save-status'),
          '保存失败：' + (error && error.message ? error.message : String(error)),
          true
        )
      }
    })

    byId('reset').addEventListener('click', function () {
      var defaults = core.resetSettings()
      fillForm(defaults)
      setStatus(byId('save-status'), '已恢复默认设置')
    })

    var testButton = byId('test-btn')
    testButton.addEventListener('click', async function () {
      var input = byId('test-input').value
      var output = byId('test-output')
      testButton.disabled = true
      setStatus(byId('test-status'), '正在翻译…')
      byId('test-route').textContent = ''
      output.value = ''
      try {
        var result = await core.translateText(input, readForm())
        output.value = result.text
        byId('test-route').textContent = result.routeLabel
        setStatus(
          byId('test-status'),
          result.skip ? '按规则无需翻译' : '翻译完成 · ' + result.text.length + ' 个字符'
        )
      } catch (error) {
        setStatus(
          byId('test-status'),
          error && error.message ? error.message : String(error),
          true
        )
      } finally {
        testButton.disabled = false
      }
    })
  }

  // ---------------------------------------------------------------------------
  // 关于 / 更新
  // ---------------------------------------------------------------------------

  function setUpdateStatus(text, isError) {
    var node = byId('update-status')
    node.textContent = text
    node.classList.toggle('error', Boolean(isError))
  }

  function showProgress(percent) {
    var wrap = byId('update-progress')
    var bar = byId('update-progress-bar')
    if (percent === null) {
      wrap.classList.add('hidden')
      return
    }
    wrap.classList.remove('hidden')
    bar.style.width = Math.max(0, Math.min(100, percent)) + '%'
  }

  function initAbout() {
    var info = state.info
    byId('about-version').textContent = 'v' + info.version
    var platformName = { darwin: 'macOS', win32: 'Windows', linux: 'Linux' }[info.platform] || info.platform
    byId('env-info').textContent =
      (info.runtime || 'Tauri') + ' · ' + platformName + ' · ' + info.arch
    byId('ocr-engine-label').textContent = 'OCR 引擎：' + (info.ocr && info.ocr.label ? info.ocr.label : '')

    byId('open-github').addEventListener('click', function () {
      api.openExternal(info.repoUrl)
    })
    byId('open-issue').addEventListener('click', function () {
      api.openExternal(info.repoUrl + '/issues')
    })
    byId('open-donate').addEventListener('click', function () {
      api.openDonate()
    })

    var checkButton = byId('check-update')
    checkButton.addEventListener('click', async function () {
      if (state.pendingUpdate) {
        checkButton.disabled = true
        setUpdateStatus('正在下载更新…')
        var started = await api.downloadUpdate()
        if (started && started.status === 'error') {
          checkButton.disabled = false
          setUpdateStatus('下载更新失败：' + (started.message || '未知错误'), true)
        }
        return
      }
      checkButton.disabled = true
      setUpdateStatus('正在检查更新…')
      showProgress(null)
      var result = await api.checkUpdate()
      checkButton.disabled = false
      if (result.status === 'available') {
        state.pendingUpdate = result.version
        setUpdateStatus('发现新版本 v' + result.version + '（当前 v' + result.current + '）')
        checkButton.textContent = '下载并安装'
      } else if (result.status === 'not-available') {
        setUpdateStatus('已是最新版本（v' + result.version + '）')
      } else {
        var message = result.message || '未知错误'
        if (/code signature|Code signature|not signed/i.test(message)) {
          message =
            '当前构建未签名，无法使用自动更新；请前往 GitHub Releases 手动下载新版本。'
        }
        setUpdateStatus('检查更新失败：' + message, true)
      }
    })

    if (api.onUpdateState) {
      api.onUpdateState(function (updateState) {
        if (!updateState) return
        if (updateState.status === 'available') {
          state.pendingUpdate = updateState.version
          setUpdateStatus('发现新版本 v' + updateState.version)
          checkButton.textContent = '下载并安装'
        } else if (updateState.status === 'downloading') {
          setUpdateStatus('正在下载更新… ' + (updateState.percent || 0) + '%')
          showProgress(updateState.percent || 0)
        } else if (updateState.status === 'downloaded') {
          setUpdateStatus('下载完成，正在重启安装…')
          showProgress(100)
        } else if (updateState.status === 'error') {
          setUpdateStatus('更新失败：' + (updateState.message || '未知错误'), true)
        } else if (updateState.status === 'checking') {
          setUpdateStatus('正在检查更新…')
        } else if (updateState.status === 'not-available') {
          setUpdateStatus('已是最新版本')
        }
      })
    }
  }

  // ---------------------------------------------------------------------------
  // 初始化
  // ---------------------------------------------------------------------------

  async function init() {
    if (window.__xsnapDbReady) {
      try {
        await window.__xsnapDbReady
      } catch (error) {
        /* 忽略本地存储读取异常 */
      }
    }
    state.settings = await api.getSettings()
    state.info = await api.getAppInfo()
    state.platform = state.info.platform

    byId('version-badge').textContent = 'v' + state.info.version

    // Wayland 会话兼容性提示（xcap 抓屏 / 滚轮模拟在 Wayland 下可能受限）。
    if (state.info.sessionType === 'wayland') {
      byId('wayland-notice').classList.remove('hidden')
    }

    // 通用
    byId('autostart-toggle').checked = Boolean(state.settings.autoStart)
    byId('autoupdate-toggle').checked = Boolean(state.settings.autoCheckUpdate)
    byId('ocr-lang').value = state.settings.ocrLang || ''
    var delaySelect = byId('capture-delay')
    delaySelect.value = String(state.settings.captureDelay || 0)
    if (!delaySelect.value) delaySelect.value = '0'
    renderSaveDir()
    renderShortcut()
    initShortcut()
    initGeneral()

    // 翻译
    initTranslate()

    // 关于
    initAbout()

    // 分栏导航
    var buttons = document.querySelectorAll('.nav-item')
    for (var i = 0; i < buttons.length; i += 1) {
      buttons[i].addEventListener('click', function (event) {
        activateTab(event.currentTarget.getAttribute('data-tab'))
      })
    }

    if (api.onNavigate) {
      api.onNavigate(function (tab) {
        activateTab(tab)
      })
    }
  }

  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', init)
  } else {
    init()
  }
})()
