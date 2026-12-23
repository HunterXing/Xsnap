/**
 * 截图插件翻译核心：设置持久化、语言检测、翻译规则与免费/有道翻译源调用。
 * 同时被 overlay.html（快捷翻译）与 index.html（插件设置页）加载；不依赖宿主内部 API。
 */
;(function () {
  'use strict'

  /** 设置存储键（ztools.dbStorage 会按插件命名空间隔离）。 */
  var STORAGE_KEY = 'translate-settings'
  /** 默认设置：必应免费源 + 自动规则（中文→英文，其他外文→中文）。 */
  var DEFAULT_SETTINGS = {
    provider: 'bing',
    youdaoAppKey: '',
    youdaoAppSecret: '',
    rule: 'auto'
  }
  /** 支持的翻译源列表。 */
  var PROVIDERS = [
    { value: 'bing', label: '必应翻译（免费）' },
    { value: 'youdao', label: '有道智云（需 AppKey / AppSecret）' }
  ]
  /** 支持的翻译规则列表。 */
  var RULES = [
    { value: 'auto', label: '自动：中文 → 英文；英文/其他外文 → 中文' },
    { value: 'zh-en', label: '中文 → 英文（英文原文不翻）' },
    { value: 'foreign-zh', label: '外文 → 中文（中文原文不翻）' },
    { value: 'always-zh', label: '全部 → 中文' },
    { value: 'always-en', label: '全部 → 英文' }
  ]
  /** 翻译源展示名。 */
  var PROVIDER_LABELS = { bing: '必应免费', youdao: '有道智云' }
  /** 语言展示名。 */
  var LANGUAGE_LABELS = { zh: '中文', en: '英文', ja: '日文', ko: '韩文', other: '外文' }
  /** 必应网页翻译会话缓存（IG/IID/防滥用 token，约 15 分钟有效）。 */
  var bingSession = null
  /** 正在获取中的必应会话请求（避免预热与正式翻译并发重复请求页面）。 */
  var bingSessionPromise = null
  /** 跨覆盖层窗口持久化的必应会话键：每次截图都会新建覆盖层页面，localStorage 可复用未过期会话。 */
  var BING_SESSION_STORAGE_KEY = 'xsnap-bing-session-v1'
  /** 必应翻译默认站点：固定 cn.bing.com，避免 www 在部分地区 302 后 POST 被重放为 GET。 */
  var BING_URL = 'https://cn.bing.com'
  /** 必应翻译页面地址。 */
  var BING_TRANSLATOR_URL = BING_URL + '/translator'
  /**
   * 必应请求使用的 User-Agent。实测必应对「Edge UA 但缺少 sec-ch-ua」的请求返回 403，
   * 对无 UA 的客户端也可能返回 401；固定 Chrome UA 最稳。
   */
  var BING_USER_AGENT =
    'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130.0.0.0 Safari/537.36'
  /** 必应会话缓存时长（页面 token 实际有效期约 1 小时，这里保守缓存 15 分钟）。 */
  var BING_SESSION_TTL_MS = 15 * 60 * 1000

  /**
   * 校验并规范化设置对象，过滤非法 provider/rule。
   * @param {object} raw 原始设置。
   * @returns {{provider:string,youdaoAppKey:string,youdaoAppSecret:string,rule:string}} 规范化后的设置。
   */
  function sanitizeSettings(raw) {
    var input = raw && typeof raw === 'object' ? raw : {}
    var provider = input.provider === 'youdao' ? 'youdao' : 'bing'
    var rule = RULES.some(function (item) {
      return item.value === input.rule
    })
      ? input.rule
      : 'auto'
    return {
      provider: provider,
      youdaoAppKey: typeof input.youdaoAppKey === 'string' ? input.youdaoAppKey.trim().slice(0, 256) : '',
      youdaoAppSecret:
        typeof input.youdaoAppSecret === 'string' ? input.youdaoAppSecret.trim().slice(0, 256) : '',
      rule: rule
    }
  }

  /**
   * 读取插件本地保存的翻译设置。
   * @returns {{provider:string,youdaoAppKey:string,youdaoAppSecret:string,rule:string}} 设置对象。
   */
  function loadSettings() {
    try {
      var raw = window.ztools && window.ztools.dbStorage && window.ztools.dbStorage.getItem(STORAGE_KEY)
      return sanitizeSettings(raw)
    } catch (error) {
      console.warn('[ScreenshotTranslate] 读取设置失败:', error && error.message ? error.message : error)
      return sanitizeSettings(null)
    }
  }

  /**
   * 保存翻译设置到插件本地存储。
   * @param {object} settings 设置对象。
   * @returns {{provider:string,youdaoAppKey:string,youdaoAppSecret:string,rule:string}} 实际保存的设置。
   */
  function saveSettings(settings) {
    var clean = sanitizeSettings(settings)
    if (window.ztools && window.ztools.dbStorage && window.ztools.dbStorage.setItem) {
      window.ztools.dbStorage.setItem(STORAGE_KEY, clean)
    }
    return clean
  }

  /**
   * 清除自定义设置并返回默认设置。
   * @returns {{provider:string,youdaoAppKey:string,youdaoAppSecret:string,rule:string}} 默认设置。
   */
  function resetSettings() {
    try {
      if (window.ztools && window.ztools.dbStorage && window.ztools.dbStorage.removeItem) {
        window.ztools.dbStorage.removeItem(STORAGE_KEY)
      }
    } catch (error) {
      console.warn('[ScreenshotTranslate] 重置设置失败:', error && error.message ? error.message : error)
    }
    return sanitizeSettings(null)
  }

  /**
   * 根据字符构成粗略检测文本主要语言（用于自动选择翻译目标语言）。
   * @param {string} text 待检测文本。
   * @returns {'zh'|'en'|'ja'|'ko'|'other'} 检测到的语言类别。
   */
  function detectLanguage(text) {
    var clean = String(text || '').replace(/\s+/g, '')
    var han = (clean.match(/[\u3400-\u4dbf\u4e00-\u9fff\uf900-\ufaff]/g) || []).length
    var kana = (clean.match(/[\u3040-\u30ff\u31f0-\u31ff]/g) || []).length
    var hangul = (clean.match(/[\uac00-\ud7af\u1100-\u11ff\u3130-\u318f]/g) || []).length
    var latin = (clean.match(/[A-Za-z\u00c0-\u024f]/g) || []).length
    var otherScript = (
      clean.match(/[\u0400-\u04ff\u0590-\u05ff\u0600-\u06ff\u0900-\u097f\u0e00-\u0e7f]/g) || []
    ).length
    if (kana >= 2) return 'ja'
    if (hangul >= 2) return 'ko'
    if (han > 0 && han >= Math.max(2, latin * 0.35)) return 'zh'
    if (latin > 0) {
      // 带重音等非 ASCII 拉丁字符按其他外文处理；纯 ASCII 字母文本按英文处理（目标同为中文）。
      return /[^\x00-\x7f]/.test(clean) ? 'other' : 'en'
    }
    if (otherScript > 0) return 'other'
    return 'other'
  }

  /**
   * 按规则解析源语言、目标语言与展示文案；规则与原文同语言时跳过翻译。
   * @param {string} text 原文。
   * @param {string} rule 规则值（auto / zh-en / foreign-zh / always-zh / always-en）。
   * @returns {{detected:string,detectedLabel:string,from:string,to:string,target:string|null,skip:boolean,sourceLabel:string,targetLabel:string}} 路由信息。
   */
  function resolveRoute(text, rule) {
    var detected = detectLanguage(text)
    var detectedLabel = LANGUAGE_LABELS[detected] || '外文'
    var target = null
    var sourceLabel = detectedLabel
    if (rule === 'zh-en') {
      target = 'en'
      if (detected === 'en') target = null
    } else if (rule === 'foreign-zh') {
      target = detected === 'zh' ? null : 'zh'
    } else if (rule === 'always-zh') {
      target = detected === 'zh' ? null : 'zh'
    } else if (rule === 'always-en') {
      target = detected === 'en' ? null : 'en'
    } else {
      // auto：中文默认翻英文；英文与其他外文默认翻中文。
      target = detected === 'zh' ? 'en' : 'zh'
    }
    var targetLabel = target === 'zh' ? '中文' : target === 'en' ? '英文' : ''
    if (target === null) {
      // 原文已在目标语言或按规则不需要翻译。
      if (rule === 'zh-en' && detected !== 'zh') sourceLabel = detectedLabel
      return {
        detected: detected,
        detectedLabel: detectedLabel,
        from: 'auto',
        to: 'auto',
        target: null,
        skip: true,
        sourceLabel: sourceLabel,
        targetLabel: detected === 'zh' ? '中文' : detected === 'en' ? '英文' : detectedLabel
      }
    }
    return {
      detected: detected,
      detectedLabel: detectedLabel,
      from: 'auto',
      to: 'auto',
      target: target,
      skip: false,
      sourceLabel: sourceLabel,
      targetLabel: targetLabel
    }
  }

  /**
   * 将检测到的语言/目标语言映射为各翻译源的语言代码。
   * @param {string} detected 检测到的语言类别。
   * @param {string|null} target 目标语言类别（zh/en）。
   * @param {string} provider 翻译源（bing/youdao）。
   * @returns {{from:string,to:string}} 翻译源语言代码。
   */
  function providerLanguageCodes(detected, target, provider) {
    var zhCode = provider === 'youdao' ? 'zh-CHS' : 'zh-Hans'
    var toCode = target === 'en' ? 'en' : zhCode
    // 必应只接受 auto-detect（传 auto 会返回 HTTP 200 + statusCode 400）；有道使用 auto。
    var fromCode = provider === 'youdao' ? 'auto' : 'auto-detect'
    if (detected === 'zh') fromCode = zhCode
    else if (detected === 'en') fromCode = 'en'
    else if (detected === 'ja') fromCode = 'ja'
    else if (detected === 'ko') fromCode = 'ko'
    return { from: fromCode, to: toCode }
  }

  /**
   * 为翻译源请求生成可读的“原文 → 译文 · 翻译源”文案。
   * @param {object} route resolveRoute 返回的路由信息。
   * @param {string} provider 翻译源。
   * @returns {string} 展示文案。
   */
  function formatRouteLabel(route, provider) {
    var providerLabel = PROVIDER_LABELS[provider] || provider
    if (route.skip) {
      return '原文已是' + route.targetLabel + ' · 无需翻译 · ' + providerLabel
    }
    return route.sourceLabel + ' → ' + route.targetLabel + ' · ' + providerLabel
  }

  /**
   * 带超时的 fetch 封装。
   * @param {string} url 请求地址。
   * @param {RequestInit} options fetch 选项。
   * @param {number} timeoutMs 超时毫秒数。
   * @returns {Promise<Response>} 响应对象。
   */
  async function fetchWithTimeout(url, options, timeoutMs) {
    var controller = new AbortController()
    var timedOut = false
    var timer = null
    // __xsnapFetch 经 Tauri IPC 转发，不监听 AbortSignal，仅靠 abort() 无法中断等待；
    // 这里用 Promise.race 保证桥接路径也能按超时返回错误。
    var timeoutPromise = new Promise(function (_, reject) {
      timer = setTimeout(function () {
        timedOut = true
        try {
          controller.abort()
        } catch (error) {
          /* 忽略中止失败 */
        }
        reject(new Error('翻译请求超时，请检查网络后重试'))
      }, timeoutMs)
    })
    try {
      var doFetch = window.__xsnapFetch || fetch
      return await Promise.race([
        doFetch(url, Object.assign({}, options || {}, { signal: controller.signal })),
        timeoutPromise
      ])
    } catch (error) {
      if (timedOut || (error && error.name === 'AbortError')) {
        throw new Error('翻译请求超时，请检查网络后重试')
      }
      throw new Error('翻译请求失败：' + (error && error.message ? error.message : String(error)))
    } finally {
      clearTimeout(timer)
    }
  }

  /**
   * 从响应地址推断必应请求应使用的主机；响应未带最终地址时回退到 cn.bing.com。
   * @param {{url?:string}|null} response 页面响应。
   * @returns {string} 站点根地址（仅允许 https 的 bing.com 子域）。
   */
  function bingOrigin(response) {
    var finalUrl = response && typeof response.url === 'string' ? response.url : ''
    var match = /^https:\/\/([a-z0-9.-]+\.bing\.com)\//i.exec(finalUrl)
    return match ? 'https://' + match[1] : BING_URL
  }

  /**
   * 读取持久化的必应会话（仅接受结构完整且未过期的数据）。
   * @returns {object|null} 会话对象或 null。
   */
  function loadPersistedBingSession() {
    try {
      if (!window.localStorage) return null
      var raw = window.localStorage.getItem(BING_SESSION_STORAGE_KEY)
      if (!raw) return null
      var data = JSON.parse(raw)
      if (
        !data ||
        typeof data.ig !== 'string' ||
        typeof data.iid !== 'string' ||
        typeof data.key !== 'string' ||
        typeof data.token !== 'string' ||
        typeof data.origin !== 'string' ||
        typeof data.fetchedAt !== 'number' ||
        Date.now() - data.fetchedAt >= BING_SESSION_TTL_MS
      ) {
        return null
      }
      return data
    } catch (error) {
      return null
    }
  }

  /**
   * 持久化必应会话，供下一次截图会话复用（失败时静默忽略，不影响翻译）。
   * @param {object} session 会话对象。
   */
  function savePersistedBingSession(session) {
    try {
      if (window.localStorage) {
        window.localStorage.setItem(BING_SESSION_STORAGE_KEY, JSON.stringify(session))
      }
    } catch (error) {
      /* 忽略存储不可用/配额问题 */
    }
  }

  /**
   * 获取必应网页翻译会话（页面内嵌 IG/IID 与防滥用 token）。
   * @param {boolean} force 是否强制刷新。
   * @returns {Promise<{ig:string,iid:string,key:string,token:string,origin:string,fetchedAt:number}>} 会话信息。
   */
  async function getBingSession(force) {
    if (!force && !bingSession) {
      bingSession = loadPersistedBingSession()
    }
    if (!force && bingSession && Date.now() - bingSession.fetchedAt < BING_SESSION_TTL_MS) {
      return bingSession
    }
    if (!force && bingSessionPromise) {
      return bingSessionPromise
    }
    var request = fetchBingSession()
    if (!force) {
      bingSessionPromise = request
    }
    try {
      var session = await request
      bingSession = session
      savePersistedBingSession(session)
      return session
    } finally {
      if (bingSessionPromise === request) {
        bingSessionPromise = null
      }
    }
  }

  /**
   * 请求必应翻译页面并解析会话信息（不做缓存/去重）。
   * @returns {Promise<{ig:string,iid:string,key:string,token:string,origin:string,fetchedAt:number}>} 会话信息。
   */
  async function fetchBingSession() {
    var response = await fetchWithTimeout(
      BING_TRANSLATOR_URL,
      {
        method: 'GET',
        credentials: 'include',
        headers: {
          Accept: 'text/html',
          'Accept-Language': 'zh-CN,zh;q=0.9,en;q=0.8',
          'User-Agent': BING_USER_AGENT
        }
      },
      15000
    )
    if (!response.ok) {
      throw new Error('必应翻译页面加载失败（HTTP ' + response.status + '）')
    }
    var html = await response.text()
    var ig = (/IG\s*:\s*"([A-Fa-f0-9]+)"/.exec(html) || [])[1]
    // 优先取翻译主容器 #rich_tta 上的 data-iid，避免页面其它模块的 data-iid 抢先匹配。
    var iidMatch =
      /id="rich_tta"[^>]*data-iid="([^"]+)"/.exec(html) || /data-iid="([^"]+)"/.exec(html)
    // 页面上的 data-iid 偶尔带尾随杂字符（如 `translator.5023")`），这里只保留合法字符。
    var iid = iidMatch ? iidMatch[1].trim().replace(/[^A-Za-z0-9._-].*$/, '') : ''
    var helper =
      /params_AbusePreventionHelper\s*=\s*\[\s*(\d+)\s*,\s*"([^"]+)"\s*,\s*(\d+)\s*\]/.exec(html)
    if (!ig || !iid || !helper) {
      throw new Error('必应翻译页面解析失败（页面结构可能已更新），请稍后重试或切换为有道翻译')
    }
    return {
      ig: ig,
      iid: iid,
      key: helper[1],
      token: helper[2],
      origin: bingOrigin(response),
      fetchedAt: Date.now()
    }
  }

  /**
   * 预热翻译会话：在 OCR 识别期间并行获取必应会话，减少点击翻译后的等待时间。
   * 始终 resolve（失败不抛错），真正的错误留给翻译流程提示。
   * @param {object} [settings] 可选的设置对象；缺省读取本地保存的设置。
   * @returns {Promise<boolean>} 是否成功预热。
   */
  async function warmup(settings) {
    try {
      var active = sanitizeSettings(settings || loadSettings())
      if (active.provider !== 'bing') return false
      await getBingSession(false)
      return true
    } catch (error) {
      return false
    }
  }

  /**
   * 调用必应免费网页翻译（无需密钥，非官方公开接口，可能受频率/页面改版影响）。
   * @param {string} text 文本。
   * @param {{from:string,to:string}} langs 语言代码。
   * @returns {Promise<{text:string,detected?:string}>} 译文与检测到的语言。
   */
  async function translateWithBing(text, langs) {
    var session = await getBingSession(false)
    for (var attempt = 0; attempt < 2; attempt += 1) {
      var origin = session.origin || BING_URL
      var fromLang = langs.from && langs.from !== 'auto' ? langs.from : 'auto-detect'
      var body = new URLSearchParams({
        fromLang: fromLang,
        to: langs.to,
        text: text,
        token: session.token,
        key: session.key
      })
      var response = await fetchWithTimeout(
        origin +
          '/ttranslatev3?isVertical=1&&IG=' +
          encodeURIComponent(session.ig) +
          '&IID=' +
          encodeURIComponent(session.iid),
        {
          method: 'POST',
          credentials: 'include',
          headers: {
            'Content-Type': 'application/x-www-form-urlencoded',
            Accept: '*/*',
            'Accept-Language': 'zh-CN,zh;q=0.9,en;q=0.8',
            'User-Agent': BING_USER_AGENT,
            Referer: origin + '/translator',
            Origin: origin
          },
          body: body.toString()
        },
        20000
      )
      if (response.ok) {
        var data = await response.json().catch(function () {
          return null
        })
        if (Array.isArray(data)) {
          var item = data[0]
          var translated =
            item && item.translations && item.translations[0] && item.translations[0].text
          if (typeof translated === 'string' && translated.length > 0) {
            return {
              text: translated,
              detected: item.detectedLanguage && item.detectedLanguage.language
            }
          }
          if (item && item.errorMessage) {
            throw new Error('必应翻译失败：' + item.errorMessage)
          }
          throw new Error('必应翻译返回格式异常')
        }
        // 必应失败时仍可能返回 HTTP 200：statusCode 205 表示 token 失效、400 表示参数/语言不受支持。
        var statusCode = data && data.statusCode != null ? Number(data.statusCode) : null
        if (statusCode === 205 || statusCode === 401 || statusCode === 403) {
          if (attempt === 0) {
            session = await getBingSession(true)
            continue
          }
          throw new Error('必应翻译会话校验失败，请稍后重试或切换为有道翻译')
        }
        if (statusCode === 400) {
          throw new Error('必应翻译请求被拒绝（状态码 400：语言代码或文本不受支持）')
        }
        if (statusCode) {
          throw new Error('必应翻译失败（状态码 ' + statusCode + '）')
        }
        if (data && data.error) {
          throw new Error('必应翻译失败：' + (data.error.message || data.error.code || '未知错误'))
        }
        if (!data) {
          throw new Error('必应翻译返回空响应，请检查网络后重试')
        }
        throw new Error('必应翻译返回格式异常')
      }
      if (attempt === 0 && (response.status === 401 || response.status === 403 || response.status === 429)) {
        session = await getBingSession(true)
        continue
      }
      throw new Error('必应翻译请求失败（HTTP ' + response.status + '），请稍后重试或切换为有道翻译')
    }
    throw new Error('必应翻译请求失败，请稍后重试')
  }

  /**
   * 计算字符串的 SHA-256 十六进制摘要（有道 v3 签名使用）。
   * @param {string} input 输入字符串。
   * @returns {Promise<string>} 小写十六进制摘要。
   */
  async function sha256Hex(input) {
    if (!window.crypto || !window.crypto.subtle) {
      throw new Error('当前环境不支持 SHA-256，无法调用有道翻译')
    }
    var data = new TextEncoder().encode(input)
    var digest = await window.crypto.subtle.digest('SHA-256', data)
    return Array.prototype.map
      .call(new Uint8Array(digest), function (byte) {
        return byte.toString(16).padStart(2, '0')
      })
      .join('')
  }

  /**
   * 将有道错误码映射为可读提示。
   * @param {string|number} code 有道 errorCode。
   * @returns {string} 错误提示。
   */
  function youdaoErrorMessage(code) {
    var map = {
      '101': '缺少必填参数',
      '102': '不支持的语言类型',
      '108': 'AppKey 无效，请检查翻译设置',
      '110': '该应用无文本翻译权限，请在有道智云控制台确认已开通',
      '111': '账号欠费或翻译额度不足',
      '113': '应用不存在，请检查 AppKey',
      '202': '签名错误，请检查 AppSecret 是否填写正确',
      '203': '翻译服务地址不可用',
      '401': '请求参数错误',
      '411': '访问频率受限，请稍后重试',
      '1001': '文本过长'
    }
    return '有道翻译失败：' + (map[String(code)] || '错误码 ' + code)
  }

  /**
   * 调用有道智云文本翻译 API（v3 签名，需要 AppKey/AppSecret）。
   * @param {string} text 文本。
   * @param {{from:string,to:string}} langs 语言代码。
   * @param {object} settings 翻译设置。
   * @returns {Promise<{text:string,detected?:string}>} 译文与检测到的语言。
   */
  async function translateWithYoudao(text, langs, settings) {
    var appKey = String(settings.youdaoAppKey || '').trim()
    var appSecret = String(settings.youdaoAppSecret || '').trim()
    if (!appKey || !appSecret) {
      throw new Error('请先在「截图设置」中填写有道 AppKey 与 AppSecret（或改用必应免费翻译）')
    }
    var salt = String(Date.now()) + String(Math.floor(Math.random() * 100000))
    var curtime = String(Math.floor(Date.now() / 1000))
    // 有道 v3 签名对超过 20 字符的 q 取前 10 + 长度 + 后 10。
    var signedText = text.length <= 20 ? text : text.slice(0, 10) + String(text.length) + text.slice(-10)
    var sign = await sha256Hex(appKey + signedText + salt + curtime + appSecret)
    var body = new URLSearchParams({
      q: text,
      from: langs.from || 'auto',
      to: langs.to,
      appKey: appKey,
      salt: salt,
      sign: sign,
      signType: 'v3',
      curtime: curtime
    })
    var response = await fetchWithTimeout(
      'https://openapi.youdao.com/api',
      {
        method: 'POST',
        headers: { 'Content-Type': 'application/x-www-form-urlencoded' },
        body: body.toString()
      },
      20000
    )
    if (!response.ok) {
      throw new Error('有道翻译请求失败（HTTP ' + response.status + '）')
    }
    var data = await response.json().catch(function () {
      return null
    })
    if (!data) throw new Error('有道翻译返回格式异常')
    if (String(data.errorCode) !== '0') {
      throw new Error(youdaoErrorMessage(data.errorCode))
    }
    var translated = Array.isArray(data.translation) ? data.translation.join('\n') : ''
    if (!translated) throw new Error('有道翻译返回空结果')
    return { text: translated, detected: data.l }
  }

  /**
   * 按最大长度切分文本（优先按行/段，超长行再硬切），避免单次请求超限。
   * @param {string} text 原文。
   * @param {number} maxLength 每段最大字符数。
   * @returns {string[]} 分段数组。
   */
  function splitText(text, maxLength) {
    if (text.length <= maxLength) return [text]
    var chunks = []
    var current = ''
    var lines = text.split('\n')
    for (var i = 0; i < lines.length; i += 1) {
      var line = lines[i]
      if (line.length > maxLength) {
        if (current) {
          chunks.push(current)
          current = ''
        }
        for (var offset = 0; offset < line.length; offset += maxLength) {
          chunks.push(line.slice(offset, offset + maxLength))
        }
        continue
      }
      var next = current ? current + '\n' + line : line
      if (next.length > maxLength) {
        if (current) chunks.push(current)
        current = line
      } else {
        current = next
      }
    }
    if (current) chunks.push(current)
    return chunks.filter(function (chunk) {
      return chunk.trim().length > 0
    })
  }

  /**
   * 按设置与翻译规则翻译文本，自动选择必应免费或有道智云。
   * @param {string} text 原文。
   * @param {object} [settings] 可选的设置对象；缺省读取本地保存的设置。
   * @returns {Promise<{text:string,detectedFrom:string,target:string|null,skip:boolean,routeLabel:string,providerLabel:string}>} 翻译结果。
   */
  async function translateText(text, settings) {
    var active = sanitizeSettings(settings || loadSettings())
    var input = String(text || '').trim()
    if (!input) throw new Error('没有可翻译的文字')
    var provider = active.provider === 'youdao' ? 'youdao' : 'bing'
    var route = resolveRoute(input, active.rule)
    var routeLabel = formatRouteLabel(route, provider)
    var providerLabel = PROVIDER_LABELS[provider] || provider
    if (route.skip) {
      return {
        text: input,
        detectedFrom: route.detected,
        target: null,
        skip: true,
        routeLabel: routeLabel,
        providerLabel: providerLabel
      }
    }
    var langs = providerLanguageCodes(route.detected, route.target, provider)
    var chunks = splitText(input, provider === 'youdao' ? 1500 : 1200)
    var translations = []
    var detectedFrom = route.detected === 'other' ? 'auto' : route.detected
    for (var i = 0; i < chunks.length; i += 1) {
      var result =
        provider === 'youdao'
          ? await translateWithYoudao(chunks[i], langs, active)
          : await translateWithBing(chunks[i], langs)
      if (result.detected) {
        detectedFrom = String(result.detected)
      }
      translations.push(result.text)
    }
    var translated = translations.join('\n').trim()
    if (!translated) throw new Error('翻译服务返回了空结果')
    return {
      text: translated,
      detectedFrom: detectedFrom,
      target: route.target,
      skip: false,
      routeLabel: routeLabel,
      providerLabel: providerLabel
    }
  }

  window.ScreenshotTranslate = {
    STORAGE_KEY: STORAGE_KEY,
    DEFAULT_SETTINGS: DEFAULT_SETTINGS,
    PROVIDERS: PROVIDERS,
    RULES: RULES,
    PROVIDER_LABELS: PROVIDER_LABELS,
    sanitizeSettings: sanitizeSettings,
    loadSettings: loadSettings,
    saveSettings: saveSettings,
    resetSettings: resetSettings,
    detectLanguage: detectLanguage,
    resolveRoute: resolveRoute,
    formatRouteLabel: formatRouteLabel,
    translateText: translateText,
    warmup: warmup,
    splitText: splitText
  }
})()
