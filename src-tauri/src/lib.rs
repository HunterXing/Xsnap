mod longcap;
mod ocr;
mod overlay;
mod record;
mod settings;
mod windows;

use base64::Engine;
use serde::Deserialize;
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use tauri::{AppHandle, Emitter, Manager, State};

/// 选区（逻辑 DIP 屏幕坐标）。
#[derive(Debug, Clone, Copy, Deserialize)]
pub struct Bounds {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

/// 当前 Unix 毫秒时间戳。
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// 默认保存目录：优先用设置里的 saveDir，否则系统图片目录。
pub fn default_save_dir(app: &AppHandle) -> std::path::PathBuf {
    if let Some(state) = app.try_state::<AppState>() {
        let custom = state.settings.lock().unwrap().save_dir.clone();
        if !custom.is_empty() {
            return std::path::PathBuf::from(custom);
        }
    }
    app.path()
        .picture_dir()
        .or_else(|_| app.path().home_dir())
        .unwrap_or_default()
}

/// 全局应用状态。
pub struct AppState {
    pub store: settings::Store,
    pub settings: Mutex<settings::Settings>,
    pub storage: Mutex<Map<String, Value>>,
    pub session: Mutex<Option<overlay::CaptureSession>>,
    pub pin_images: Mutex<HashMap<String, String>>,
    pub pin_counter: AtomicU64,
    pub quitting: AtomicBool,
    /// 常驻剪贴板实例：X11 下需持有所有权才能让其他程序读取到内容。
    pub clipboard: Mutex<Option<arboard::Clipboard>>,
    /// 捕获控制栏状态（长截图进度 / 录屏计时）。
    pub bar: Mutex<windows::BarState>,
    /// 进行中的长截图任务（取消标志）。
    pub longcap_running: Mutex<Option<Arc<AtomicBool>>>,
    /// 最近一次长截图结果。
    pub longcap_result: Mutex<Option<longcap::LongcapResult>>,
    /// 进行中的录屏任务。
    pub recording: Mutex<Option<record::RecordingHandle>>,
    /// 截图开始时被隐藏的主窗口 label（截图结束后恢复显示）。
    pub hidden_main_windows: Mutex<Vec<String>>,
    /// 截图请求代际：快速重复触发时只允许最新一次创建/清理覆盖层。
    pub capture_generation: AtomicU64,
    /// 当前会话是否至少有一个覆盖层页面完成就绪。
    pub overlay_ready_seen: AtomicBool,
    /// 本次截图开始的时间戳（毫秒），用于诊断唤起耗时。
    pub capture_started_ms: AtomicU64,
    /// 保存对话框是否打开（打开期间 Esc 兜底关闭会话需让位给对话框）。
    pub dialog_open: AtomicBool,
    /// 覆盖层页面最近一次心跳时间戳（毫秒），用于判断 WebView 是否卡死。
    pub overlay_heartbeat_ms: AtomicU64,
}

/// 请求停止所有正在进行的后台采集任务（长截图 / 录屏）。
/// 用于关闭控制栏、退出应用等场景，避免无 UI 的后台任务继续跑或留下半截文件。
pub fn stop_active_capture_jobs(state: &AppState) {
    if let Some(flag) = state.longcap_running.lock().unwrap().as_ref() {
        flag.store(true, Ordering::SeqCst);
    }
    if let Some(recording) = state.recording.lock().unwrap().as_ref() {
        recording.stop.store(true, Ordering::SeqCst);
    }
}

// ---------------------------------------------------------------------------
// 设置
// ---------------------------------------------------------------------------

/// 渲染进程调试日志。
#[tauri::command]
fn js_log(message: String) {
    eprintln!("[xsnap:js] {message}");
}

#[tauri::command]
fn settings_get(state: State<AppState>) -> settings::Settings {
    state.settings.lock().unwrap().clone()
}

fn apply_shortcut(app: &AppHandle, accelerator: &str) -> bool {
    use tauri_plugin_global_shortcut::GlobalShortcutExt;
    let accelerator = accelerator.trim();
    if accelerator.is_empty() {
        return false;
    }
    let manager = app.global_shortcut();
    let _ = manager.unregister_all();
    match manager.register(accelerator) {
        Ok(_) => true,
        Err(err) => {
            eprintln!("[xsnap] 注册快捷键 {accelerator} 失败: {err}");
            false
        }
    }
}

#[tauri::command]
fn settings_set(app: AppHandle, state: State<AppState>, patch: Value) -> Value {
    use tauri_plugin_autostart::ManagerExt as _;
    let mut guard = state.settings.lock().unwrap();
    let mut next = guard.clone();
    let mut new_shortcut: Option<String> = None;
    let mut autostart_change: Option<bool> = None;
    if let Some(object) = patch.as_object() {
        if let Some(value) = object.get("shortcut").and_then(|v| v.as_str()) {
            let shortcut: String = value.trim().chars().take(64).collect();
            if shortcut != next.shortcut {
                next.shortcut = shortcut.clone();
                new_shortcut = Some(shortcut);
            }
        }
        if let Some(value) = object.get("autoStart").and_then(|v| v.as_bool()) {
            if value != next.auto_start {
                next.auto_start = value;
                autostart_change = Some(value);
            }
        }
        if let Some(value) = object.get("saveDir").and_then(|v| v.as_str()) {
            next.save_dir = value.trim().to_string();
        }
        if let Some(value) = object.get("ocrLang").and_then(|v| v.as_str()) {
            next.ocr_lang = value.trim().chars().take(32).collect();
        }
        if let Some(value) = object.get("autoCheckUpdate").and_then(|v| v.as_bool()) {
            next.auto_check_update = value;
        }
        if let Some(value) = object.get("captureDelay").and_then(|v| v.as_u64()) {
            // 上限 10 秒：延迟过长会让用户以为快捷键没生效。
            next.capture_delay = value.min(10) as u32;
        }
        if let Some(value) = object.get("firstRun").and_then(|v| v.as_bool()) {
            next.first_run = value;
        }
    }
    let mut shortcut_ok = true;
    let previous_shortcut = guard.shortcut.clone();
    if let Some(shortcut) = new_shortcut {
        shortcut_ok = apply_shortcut(&app, &shortcut);
        if !shortcut_ok {
            // 注册失败（被其他程序占用或组合键非法）：回滚到旧快捷键并重新注册，
            // 否则 apply_shortcut 已 unregister_all，旧快捷键也一并丢失。
            next.shortcut = previous_shortcut.clone();
            let _ = apply_shortcut(&app, &previous_shortcut);
        }
    }
    if let Some(enabled) = autostart_change {
        let manager = app.autolaunch();
        let result = if enabled {
            manager.enable()
        } else {
            manager.disable()
        };
        if let Err(err) = result {
            eprintln!("[xsnap] 应用开机自启设置失败: {err}");
        }
    }
    state.store.save_settings(&next);
    *guard = next.clone();
    json!({ "settings": next, "shortcutOk": shortcut_ok })
}

#[tauri::command]
fn app_info(app: AppHandle, state: State<AppState>) -> Value {
    let platform = match std::env::consts::OS {
        "macos" => "darwin",
        "windows" => "win32",
        other => other,
    };
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        other => other,
    };
    let save_dir = state.settings.lock().unwrap().save_dir.clone();
    let default_save_dir = app
        .path()
        .picture_dir()
        .map(|path| path.to_string_lossy().to_string())
        .unwrap_or_default();
    json!({
        "version": app.package_info().version.to_string(),
        "platform": platform,
        "arch": arch,
        "runtime": "Tauri 2",
        "electron": "",
        "ocr": ocr::describe_engine(&app),
        "defaultSaveDir": default_save_dir,
        "saveDir": save_dir,
        "sessionType": session_type(),
        "releasesUrl": "https://github.com/HunterXing/Xsnap/releases",
        "repoUrl": "https://github.com/HunterXing/Xsnap"
    })
}

/// 推断 Linux 桌面会话类型：`wayland` / `x11` / 空串（无从判断）。
///
/// Wayland 下 xcap 抓屏与滚轮模拟都可能被系统限制，需要给用户明确提示（Settings 警告 + 抓屏失败文案）。
pub fn detect_session_type(
    xdg_session_type: Option<&str>,
    wayland_display: Option<&str>,
    display: Option<&str>,
) -> &'static str {
    let non_empty = |value: Option<&str>| value.map(|v| !v.trim().is_empty()).unwrap_or(false);
    if xdg_session_type
        .map(|v| v.trim().eq_ignore_ascii_case("wayland"))
        .unwrap_or(false)
        || non_empty(wayland_display)
    {
        return "wayland";
    }
    if xdg_session_type
        .map(|v| v.trim().eq_ignore_ascii_case("x11"))
        .unwrap_or(false)
        || non_empty(display)
    {
        return "x11";
    }
    ""
}

/// 当前桌面会话类型（非 Linux 平台返回空串）。
pub fn session_type() -> &'static str {
    #[cfg(target_os = "linux")]
    {
        detect_session_type(
            std::env::var("XDG_SESSION_TYPE").ok().as_deref(),
            std::env::var("WAYLAND_DISPLAY").ok().as_deref(),
            std::env::var("DISPLAY").ok().as_deref(),
        )
    }
    #[cfg(not(target_os = "linux"))]
    {
        ""
    }
}

/// 抓屏失败时给用户的排查提示：讲清下一步该做什么，而不是静默失败。
pub fn capture_failure_tip(os: &str, session: &str) -> String {
    match os {
        "macos" => "无法截取屏幕画面。\n\n请在「系统设置 → 隐私与安全性 → 屏幕录制」中为 Xsnap 勾选权限，然后重新启动 Xsnap 再试。".into(),
        "windows" => "无法截取屏幕画面。\n\n锁屏、远程桌面断开或 UAC 安全桌面下无法抓屏，请回到普通桌面后重试。".into(),
        "linux" if session == "wayland" => "无法截取屏幕画面。\n\n当前为 Wayland 会话：抓屏可能被系统限制。请在登录界面选择 X11（Xorg）会话后再试。".into(),
        _ => "无法截取屏幕画面。\n\n请确认当前处于可用的图形桌面会话后重试。".into(),
    }
}

/// 弹出抓屏失败提示框（非阻塞，避免卡住异步任务线程）。
pub fn show_capture_failure(app: &AppHandle) {
    use tauri_plugin_dialog::DialogExt;
    let tip = capture_failure_tip(std::env::consts::OS, session_type());
    eprintln!("[xsnap] 抓屏失败：{tip}");
    let _ = app
        .dialog()
        .message(tip)
        .title("Xsnap 无法截图")
        .kind(tauri_plugin_dialog::MessageDialogKind::Warning)
        .show(|_| {});
}

/// 全局快捷键注册失败时的提示：两个键都占不上，用户按快捷键将毫无反应，必须说明原因和出路。
pub fn shortcut_failure_tip(shortcut: &str) -> String {
    let label = if shortcut.trim().is_empty() {
        "（空）"
    } else {
        shortcut
    };
    format!(
        "截图快捷键「{label}」注册失败，可能被其他程序占用。\n\n请在「设置 → 通用 → 截图快捷键」中换一个组合键，或先退出占用该快捷键的程序。"
    )
}

/// 弹出快捷键不可用提示框。
pub fn show_shortcut_failure(app: &AppHandle, shortcut: &str) {
    use tauri_plugin_dialog::DialogExt;
    let tip = shortcut_failure_tip(shortcut);
    eprintln!("[xsnap] {tip}");
    let _ = app
        .dialog()
        .message(tip)
        .title("Xsnap 快捷键不可用")
        .kind(tauri_plugin_dialog::MessageDialogKind::Warning)
        .show(|_| {});
}

#[tauri::command]
async fn choose_directory(app: AppHandle) -> Option<String> {
    use tauri_plugin_dialog::DialogExt;
    let builder = app.dialog().file();
    let folder = tauri::async_runtime::spawn_blocking(move || builder.blocking_pick_folder())
        .await
        .ok()?;
    folder
        .and_then(|file_path| file_path.into_path().ok())
        .map(|path| path.to_string_lossy().to_string())
}

#[tauri::command]
fn open_external(app: AppHandle, url: String) -> Result<(), String> {
    use tauri_plugin_opener::OpenerExt;
    app.opener()
        .open_url(url, None::<&str>)
        .map_err(|err| err.to_string())
}

#[tauri::command]
async fn open_donate(app: AppHandle) {
    // 异步命令在 worker 线程执行，避免在主线程 IPC 回调里同步创建 WebView2 窗口
    // 导致新窗口页面无法完成加载（Windows 上会显示白屏）。
    windows::show_donate(&app);
}

// ---------------------------------------------------------------------------
// 键值存储（翻译设置等）
// ---------------------------------------------------------------------------

#[tauri::command]
fn db_get_all(state: State<AppState>) -> Map<String, Value> {
    state.storage.lock().unwrap().clone()
}

#[tauri::command]
fn db_set(state: State<AppState>, key: String, value: Value) -> bool {
    let mut guard = state.storage.lock().unwrap();
    guard.insert(key, value);
    state.store.save_storage(&guard);
    true
}

#[tauri::command]
fn db_remove(state: State<AppState>, key: String) -> bool {
    let mut guard = state.storage.lock().unwrap();
    guard.remove(&key);
    state.store.save_storage(&guard);
    true
}

// ---------------------------------------------------------------------------
// 剪贴板 / 路径 / 文件 / OCR
// ---------------------------------------------------------------------------

#[tauri::command]
fn copy_text(state: State<AppState>, text: String) -> Result<bool, String> {
    // Windows 上剪贴板常被其它程序短暂占用（OpenClipboard 失败），短暂重试避免偶发复制失败。
    let mut last_err = String::new();
    for attempt in 0..3u32 {
        let result = {
            let mut guard = state.clipboard.lock().unwrap();
            if guard.is_none() {
                match arboard::Clipboard::new() {
                    Ok(clipboard) => *guard = Some(clipboard),
                    Err(err) => {
                        last_err = err.to_string();
                        drop(guard);
                        if attempt < 2 {
                            std::thread::sleep(std::time::Duration::from_millis(30 * (attempt + 1) as u64));
                        }
                        continue;
                    }
                }
            }
            guard
                .as_mut()
                .unwrap()
                .set_text(text.clone())
                .map_err(|err| err.to_string())
        };
        match result {
            Ok(_) => return Ok(true),
            Err(err) => {
                last_err = err;
                if attempt < 2 {
                    std::thread::sleep(std::time::Duration::from_millis(30 * (attempt + 1) as u64));
                }
            }
        }
    }
    Err(last_err)
}

/// 把 data URL 图片写入系统剪贴板（供截图复制与长截图复制共用）。
pub fn set_clipboard_image(state: &AppState, data_url: &str) -> Result<bool, String> {
    let encoded = data_url
        .split_once(',')
        .map(|(_, payload)| payload)
        .unwrap_or(data_url);
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(encoded.trim())
        .map_err(|err| format!("图片 data URL 解码失败: {err}"))?;
    let image = image::load_from_memory(&bytes)
        .map_err(|err| format!("图片解码失败: {err}"))?
        .to_rgba8();
    let (width, height) = (image.width() as usize, image.height() as usize);
    let raw = image.into_raw();
    let mut last_err = String::new();
    for attempt in 0..3u32 {
        let result = {
            let mut guard = state.clipboard.lock().unwrap();
            if guard.is_none() {
                match arboard::Clipboard::new() {
                    Ok(clipboard) => *guard = Some(clipboard),
                    Err(err) => {
                        last_err = err.to_string();
                        drop(guard);
                        if attempt < 2 {
                            std::thread::sleep(std::time::Duration::from_millis(30 * (attempt + 1) as u64));
                        }
                        continue;
                    }
                }
            }
            guard
                .as_mut()
                .unwrap()
                .set_image(arboard::ImageData {
                    width,
                    height,
                    // 借用已解码的 RGBA 缓冲（原先每次复制都 clone 一份 8–32MB 的像素数据）。
                    bytes: std::borrow::Cow::Borrowed(raw.as_slice()),
                })
                .map_err(|err| err.to_string())
        };
        match result {
            Ok(_) => return Ok(true),
            Err(err) => {
                last_err = err;
                if attempt < 2 {
                    std::thread::sleep(std::time::Duration::from_millis(30 * (attempt + 1) as u64));
                }
            }
        }
    }
    Err(last_err)
}

#[tauri::command]
fn copy_image(state: State<AppState>, data_url: String) -> Result<bool, String> {
    set_clipboard_image(&state, &data_url)
}

#[tauri::command]
fn get_path(app: AppHandle, state: State<AppState>, name: String) -> String {
    if name == "pictures" {
        let save_dir = state.settings.lock().unwrap().save_dir.clone();
        if !save_dir.is_empty() {
            return save_dir;
        }
    }
    let resolver = app.path();
    let result = match name.as_str() {
        "pictures" => resolver.picture_dir(),
        "home" => resolver.home_dir(),
        "downloads" => resolver.download_dir(),
        "documents" => resolver.document_dir(),
        "temp" => resolver.temp_dir(),
        _ => resolver.home_dir(),
    };
    result
        .map(|path| path.to_string_lossy().to_string())
        .unwrap_or_default()
}

#[derive(Debug, Deserialize)]
struct DialogFilter {
    name: String,
    extensions: Vec<String>,
}

#[tauri::command]
async fn show_save_dialog(
    app: AppHandle,
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
    title: Option<String>,
    default_path: Option<String>,
    filters: Option<Vec<DialogFilter>>,
) -> Result<Option<String>, String> {
    use tauri_plugin_dialog::DialogExt;
    // 覆盖层窗口是 always_on_top 的全屏窗口，若不临时取消置顶，保存对话框会被压在下面。
    let (overlay_labels, focus_label) = {
        let guard = state.session.lock().unwrap();
        match guard.as_ref() {
            Some(session) => (session.labels.clone(), session.focus_label.clone()),
            None => (Vec::new(), None),
        }
    };
    state.dialog_open.store(true, Ordering::SeqCst);
    for label in &overlay_labels {
        if let Some(window) = app.get_webview_window(label) {
            let _ = window.set_always_on_top(false);
        }
    }
    // Windows 上不设置 parent 的对话框不是模态窗口，容易被置顶覆盖层/其它窗口压住，
    // 也可能跑到任务栏后面；把保存对话框挂到发起截图的覆盖层窗口上。
    let mut builder = app.dialog().file().set_parent(&window);
    if let Some(title) = title {
        builder = builder.set_title(title);
    }
    if let Some(default_path) = default_path {
        let path = std::path::Path::new(&default_path);
        if let Some(file_name) = path.file_name() {
            builder = builder.set_file_name(file_name.to_string_lossy().to_string());
        }
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                builder = builder.set_directory(parent.to_path_buf());
            }
        }
    }
    if let Some(filters) = filters {
        for filter in filters {
            let extensions: Vec<&str> = filter.extensions.iter().map(String::as_str).collect();
            builder = builder.add_filter(filter.name, &extensions);
        }
    }
    let selected = tauri::async_runtime::spawn_blocking(move || builder.blocking_save_file())
        .await
        .ok()
        .flatten();
    state.dialog_open.store(false, Ordering::SeqCst);
    for label in &overlay_labels {
        if let Some(window) = app.get_webview_window(label) {
            let _ = window.set_always_on_top(true);
        }
    }
    // 焦点回到发起保存的窗口（多屏时不要固定焦点到光标所在屏）。
    if window.is_visible().unwrap_or(false) {
        let _ = window.set_focus();
    } else if let Some(label) = focus_label {
        if let Some(focus_window) = app.get_webview_window(&label) {
            let _ = focus_window.set_focus();
        }
    }
    Ok(selected
        .and_then(|file_path| file_path.into_path().ok())
        .map(|path| path.to_string_lossy().to_string()))
}

#[tauri::command]
async fn write_file(path: String, data: String, encoding: Option<String>) -> Value {
    // 大截图 base64 解码与写盘放到阻塞线程，避免卡住主线程/UI。
    match tauri::async_runtime::spawn_blocking(move || {
        let bytes = if encoding.as_deref() == Some("base64") {
            base64::engine::general_purpose::STANDARD.decode(data.trim())
        } else {
            Ok(data.into_bytes())
        };
        match bytes {
            Ok(bytes) => match std::fs::write(&path, bytes) {
                Ok(_) => json!({ "success": true }),
                Err(err) => json!({ "success": false, "error": err.to_string() }),
            },
            Err(err) => {
                json!({ "success": false, "error": format!("无效的 base64 数据: {err}") })
            }
        }
    })
    .await
    {
        Ok(value) => value,
        Err(err) => json!({ "success": false, "error": err.to_string() }),
    }
}

#[tauri::command]
async fn ocr_image(
    app: AppHandle,
    state: State<'_, AppState>,
    data_url: String,
    lang: Option<String>,
) -> Result<Value, String> {
    let configured = state.settings.lock().unwrap().ocr_lang.clone();
    tauri::async_runtime::spawn_blocking(move || {
        ocr::run_ocr(&app, &data_url, lang.as_deref(), &configured)
    })
    .await
    .map_err(|err| err.to_string())?
}

/// 网络请求代理：渲染进程的翻译请求经 Rust 侧发出（绕过 WebView CORS 并沿用系统代理）。
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HttpRequestOptions {
    method: Option<String>,
    headers: Option<HashMap<String, String>>,
    body: Option<String>,
}

/// 复用的 HTTP 客户端：避免每次翻译都重建连接池。
static HTTP_CLIENT: OnceLock<Result<reqwest::Client, String>> = OnceLock::new();

/// 安装 rustls 加密提供者并返回共享客户端。
/// reqwest 以 rustls-no-provider 特性编译，未安装 CryptoProvider 时 `Client::build()` 会 panic；
/// 之前只在更新检查（启动 4 秒后）里顺带安装，关闭自动更新或启动后立刻翻译会直接崩溃。
#[allow(deprecated)]
fn http_client() -> Result<reqwest::Client, String> {
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        let _ = rustls::crypto::ring::default_provider().install_default();
    }
    HTTP_CLIENT
        .get_or_init(|| {
            reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(25))
                .build()
                .map_err(|err| err.to_string())
        })
        .clone()
}

#[tauri::command]
async fn http_request(url: String, options: Option<HttpRequestOptions>) -> Result<Value, String> {
    let options = options.unwrap_or(HttpRequestOptions {
        method: None,
        headers: None,
        body: None,
    });
    let method_name = options
        .method
        .unwrap_or_else(|| "GET".into())
        .to_uppercase();
    let method = reqwest::Method::from_bytes(method_name.as_bytes())
        .map_err(|err| format!("无效的请求方法: {err}"))?;
    let client = http_client()?;
    let mut request = client.request(method, &url);
    if let Some(headers) = options.headers {
        for (key, value) in headers {
            request = request.header(&key, &value);
        }
    }
    if let Some(body) = options.body {
        request = request.body(body);
    }
    let response = request
        .send()
        .await
        .map_err(|err| format!("网络请求失败: {err}"))?;
    let status = response.status().as_u16();
    let final_url = response.url().to_string();
    let body = response.text().await.map_err(|err| err.to_string())?;
    Ok(json!({ "status": status, "body": body, "url": final_url }))
}

// ---------------------------------------------------------------------------
// 自动更新
// ---------------------------------------------------------------------------

fn emit_update_state(app: &AppHandle, payload: Value) {
    let _ = app.emit("xsnap:update-state", payload);
}

#[tauri::command]
async fn check_update(app: AppHandle) -> Value {
    use tauri_plugin_updater::UpdaterExt;
    let current = app.package_info().version.to_string();
    let updater = match app.updater() {
        Ok(updater) => updater,
        Err(err) => return json!({ "status": "error", "message": err.to_string() }),
    };
    match updater.check().await {
        Ok(Some(update)) => {
            json!({ "status": "available", "version": update.version, "current": current })
        }
        Ok(None) => json!({ "status": "not-available", "version": current }),
        Err(err) => json!({ "status": "error", "message": err.to_string() }),
    }
}

#[tauri::command]
async fn download_update(app: AppHandle) -> Value {
    use tauri_plugin_updater::UpdaterExt;
    emit_update_state(&app, json!({ "status": "checking" }));
    let updater = match app.updater() {
        Ok(updater) => updater,
        Err(err) => return json!({ "status": "error", "message": err.to_string() }),
    };
    let update = match updater.check().await {
        Ok(Some(update)) => update,
        Ok(None) => {
            emit_update_state(&app, json!({ "status": "not-available" }));
            return json!({ "status": "not-available" });
        }
        Err(err) => {
            let message = err.to_string();
            emit_update_state(&app, json!({ "status": "error", "message": message }));
            return json!({ "status": "error", "message": message });
        }
    };
    emit_update_state(&app, json!({ "status": "downloading", "percent": 0 }));
    let app_chunk = app.clone();
    let mut downloaded: u64 = 0;
    let mut last_percent: u64 = 0;
    let result = update
        .download_and_install(
            move |chunk_length, content_length| {
                downloaded += chunk_length as u64;
                if let Some(total) = content_length {
                    if total > 0 {
                        let percent = (downloaded * 100 / total).min(100);
                        if percent != last_percent {
                            last_percent = percent;
                            emit_update_state(
                                &app_chunk,
                                json!({ "status": "downloading", "percent": percent }),
                            );
                        }
                    }
                }
            },
            || {},
        )
        .await;
    match result {
        Ok(_) => {
            emit_update_state(&app, json!({ "status": "downloaded" }));
            app.restart();
        }
        Err(err) => {
            let message = err.to_string();
            emit_update_state(&app, json!({ "status": "error", "message": message }));
            json!({ "status": "error", "message": message })
        }
    }
}

// ---------------------------------------------------------------------------
// 应用入口
// ---------------------------------------------------------------------------

pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            eprintln!("[xsnap] single-instance args: {args:?}");
            if args.iter().any(|arg| arg == "--capture") {
                overlay::start_capture(app);
            } else {
                windows::show_settings(app);
            }
        }))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec!["--hidden"]),
        ))
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, _shortcut, event| {
                    if event.state() == tauri_plugin_global_shortcut::ShortcutState::Pressed {
                        overlay::start_capture(app);
                    }
                })
                .build(),
        )
        .setup(|app| {
            let config_dir = app.path().app_config_dir()?;
            let store = settings::Store::new(config_dir);
            let settings = store.load_settings();
            let storage = store.load_storage();
            let state = AppState {
                store,
                settings: Mutex::new(settings.clone()),
                storage: Mutex::new(storage),
                session: Mutex::new(None),
                pin_images: Mutex::new(HashMap::new()),
                pin_counter: AtomicU64::new(0),
                quitting: AtomicBool::new(false),
                clipboard: Mutex::new(None),
                bar: Mutex::new(windows::BarState::default()),
                longcap_running: Mutex::new(None),
                longcap_result: Mutex::new(None),
                recording: Mutex::new(None),
                hidden_main_windows: Mutex::new(Vec::new()),
                capture_generation: AtomicU64::new(0),
                overlay_ready_seen: AtomicBool::new(false),
                capture_started_ms: AtomicU64::new(0),
                dialog_open: AtomicBool::new(false),
                overlay_heartbeat_ms: AtomicU64::new(0),
            };
            app.manage(state);

            windows::setup_tray(app.handle())?;

            {
                use tauri_plugin_autostart::ManagerExt as _;
                let manager = app.autolaunch();
                if settings.auto_start {
                    if let Err(err) = manager.enable() {
                        eprintln!("[xsnap] 启用开机自启失败: {err}");
                    }
                } else {
                    let _ = manager.disable();
                }
            }

            // 注册全局快捷键：用户设置 -> 默认键回退；两者都失败时弹窗告知，
            // 否则用户按快捷键毫无反应却不知道原因。
            if !apply_shortcut(app.handle(), &settings.shortcut) {
                if apply_shortcut(app.handle(), &settings::Settings::default().shortcut) {
                    eprintln!(
                        "[xsnap] 快捷键 {} 注册失败，已回退到默认快捷键",
                        settings.shortcut
                    );
                } else {
                    let failed = settings.shortcut.clone();
                    eprintln!("[xsnap] 全局快捷键注册失败：{failed}");
                    let handle = app.handle().clone();
                    tauri::async_runtime::spawn(async move {
                        tokio_sleep(900).await;
                        crate::show_shortcut_failure(&handle, &failed);
                    });
                }
            }

            let args: Vec<String> = std::env::args().collect();
            if args.iter().any(|arg| arg == "--capture") {
                overlay::start_capture(app.handle());
            } else if !args.iter().any(|arg| arg == "--hidden") {
                windows::show_settings(app.handle());
            }

            // 后台预热覆盖层 WebView（跳过 --capture 启动，避免与首次截图竞争），
            // 让用户第一次按快捷键时也无需等待 WebView2 冷启动。
            if !args.iter().any(|arg| arg == "--capture") {
                let warm_handle = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    tokio_sleep(1200).await;
                    let main_handle = warm_handle.clone();
                    let _ = warm_handle.run_on_main_thread(move || {
                        overlay::prewarm_overlay_windows(&main_handle);
                    });
                });
            }

            // 启动后静默检查更新（可关闭）。
            if settings.auto_check_update {
                let handle = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    tokio_sleep(4000).await;
                    let value = check_update(handle.clone()).await;
                    if value.get("status").and_then(|v| v.as_str()) == Some("available") {
                        emit_update_state(&handle, value);
                    }
                });
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            settings_get,
            settings_set,
            app_info,
            choose_directory,
            open_external,
            open_donate,
            db_get_all,
            db_set,
            db_remove,
            js_log,
            copy_image,
            copy_text,
            get_path,
            show_save_dialog,
            write_file,
            ocr_image,
            http_request,
            check_update,
            download_update,
            overlay::get_displays,
            overlay::get_capture_image,
            overlay::overlay_ready,
            overlay::overlay_heartbeat,
            overlay::finish_session,
            overlay::start_capture_command,
            windows::create_pin,
            windows::pin_get_image,
            windows::get_donate_images,
            windows::bar_get_state,
            windows::bar_close,
            windows::open_in_folder,
            longcap::longcap_start,
            longcap::longcap_stop,
            longcap::longcap_get_result,
            longcap::longcap_copy,
            longcap::longcap_save,
            record::record_start,
            record::record_stop,
        ])
        .build(tauri::generate_context!())
        .expect("启动 Xsnap 失败")
        .run(|app_handle, event| {
            match event {
                tauri::RunEvent::ExitRequested { api, code, .. } => {
                    if code.is_none() {
                        let state = app_handle.state::<AppState>();
                        if !state.quitting.load(Ordering::SeqCst) {
                            api.prevent_exit();
                        }
                    }
                }
                // Alt+F4 / 任务栏关闭：外层窗口被要求关闭时取消本次截图并恢复主窗口，
                // 不能只关掉一个覆盖层窗口而把其它屏/设置窗口留在异常状态。
                tauri::RunEvent::WindowEvent {
                    label,
                    event: tauri::WindowEvent::CloseRequested { api, .. },
                    ..
                } if label.starts_with("overlay-") => {
                    api.prevent_close();
                    overlay::finish_session_inner(app_handle);
                    overlay::restore_main_windows(app_handle);
                }
                // 覆盖层被外部意外销毁时也清理会话，避免设置窗口永久隐藏。
                tauri::RunEvent::WindowEvent {
                    label,
                    event: tauri::WindowEvent::Destroyed,
                    ..
                } if label.starts_with("overlay-") => {
                    let session_has_label = app_handle
                        .try_state::<AppState>()
                        .map(|state| {
                            state
                                .session
                                .lock()
                                .unwrap()
                                .as_ref()
                                .map(|session| session.labels.iter().any(|item| item == &label))
                                .unwrap_or(false)
                        })
                        .unwrap_or(false);
                    if session_has_label {
                        overlay::finish_session_inner(app_handle);
                        overlay::restore_main_windows(app_handle);
                    }
                }
                // 关闭控制栏（Alt+F4 / 系统关闭）：不让任务失去 UI 后继续采集，改为请求停止，
                // 由任务自身收尾（长截图出结果窗、录屏保存后显示完成态）。
                tauri::RunEvent::WindowEvent {
                    label,
                    event: tauri::WindowEvent::CloseRequested { api, .. },
                    ..
                } if label == "capture-bar" => {
                    api.prevent_close();
                    if let Some(state) = app_handle.try_state::<AppState>() {
                        stop_active_capture_jobs(&state);
                    }
                }
                // 关闭长截图结果窗口时释放大图缓存，避免长图 data URL 常驻内存。
                tauri::RunEvent::WindowEvent {
                    label,
                    event: tauri::WindowEvent::CloseRequested { .. },
                    ..
                } if label == "longcap-result" => {
                    if let Some(state) = app_handle.try_state::<AppState>() {
                        *state.longcap_result.lock().unwrap() = None;
                    }
                }
                _ => {}
            }
        });
}

async fn tokio_sleep(ms: u64) {
    tauri::async_runtime::spawn_blocking(move || std::thread::sleep(std::time::Duration::from_millis(ms)))
        .await
        .ok();
}

#[cfg(test)]
mod tests {
    use super::{capture_failure_tip, detect_session_type, shortcut_failure_tip};

    #[test]
    fn session_type_detection_prefers_wayland() {
        assert_eq!(detect_session_type(Some("wayland"), None, Some(":0")), "wayland");
        assert_eq!(detect_session_type(None, Some("wayland-0"), Some(":0")), "wayland");
        assert_eq!(detect_session_type(Some("x11"), None, Some(":0")), "x11");
        assert_eq!(detect_session_type(None, None, Some(":0")), "x11");
        assert_eq!(detect_session_type(Some(""), None, None), "");
        assert_eq!(detect_session_type(Some(" Wayland "), None, None), "wayland");
    }

    #[test]
    fn capture_failure_tips_are_actionable() {
        assert!(capture_failure_tip("macos", "").contains("屏幕录制"));
        assert!(capture_failure_tip("linux", "wayland").contains("X11"));
        assert!(capture_failure_tip("linux", "x11").contains("无法截取屏幕画面"));
        assert!(capture_failure_tip("windows", "").contains("无法截取屏幕画面"));
    }

    #[test]
    fn shortcut_failure_tip_mentions_shortcut_and_fix() {
        let tip = shortcut_failure_tip("Ctrl+Shift+X");
        assert!(tip.contains("Ctrl+Shift+X"));
        assert!(tip.contains("截图快捷键"));
        assert!(shortcut_failure_tip("").contains("（空）"));
    }
}
