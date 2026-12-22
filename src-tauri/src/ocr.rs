use base64::Engine;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

/// 在 PATH（及常见安装目录）中查找可执行文件。
pub fn find_executable(name: &str) -> Option<PathBuf> {
    let names: Vec<String> = if cfg!(windows) {
        vec![format!("{name}.exe")]
    } else {
        vec![name.to_string()]
    };
    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            for file in &names {
                let candidate = dir.join(file);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    if cfg!(windows) {
        for base in [
            "C:\\Program Files\\Tesseract-OCR",
            "C:\\Program Files (x86)\\Tesseract-OCR",
        ] {
            let candidate = Path::new(base).join("tesseract.exe");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    if cfg!(target_os = "macos") {
        for base in ["/opt/homebrew/bin", "/usr/local/bin"] {
            let candidate = Path::new(base).join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// 解析随包 macOS Vision OCR 辅助程序。
pub fn resolve_macos_helper(app: &tauri::AppHandle) -> Option<PathBuf> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    use tauri::Manager;
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(env_path) = std::env::var("XSNAP_MACOS_OCR_BIN") {
        if !env_path.trim().is_empty() {
            candidates.push(PathBuf::from(env_path));
        }
    }
    if let Ok(dir) = app.path().resource_dir() {
        candidates.push(dir.join("bin").join("macos-ocr"));
    }
    candidates.push(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("resources")
            .join("bin")
            .join("macos-ocr"),
    );
    candidates.into_iter().find(|path| path.is_file())
}

/// 构造子进程命令；Windows 上不创建控制台窗口，避免调用 tesseract 时闪黑框/抢焦点。
fn background_command(program: &Path) -> Command {
    let mut command = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

fn tesseract_langs(bin: &Path) -> &'static Vec<String> {
    static CACHE: OnceLock<Vec<String>> = OnceLock::new();
    CACHE.get_or_init(|| match background_command(bin).arg("--list-langs").output() {
        Ok(output) => String::from_utf8_lossy(&output.stdout)
            .lines()
            .map(|line| line.trim().to_string())
            .filter(|line| {
                !line.is_empty() && !line.to_lowercase().starts_with("list of available")
            })
            .collect(),
        Err(_) => Vec::new(),
    })
}

fn resolve_tesseract_language(requested: &str, available: &[String]) -> String {
    let trimmed = requested.trim();
    if !trimmed.is_empty() {
        return trimmed.to_string();
    }
    let usable: Vec<&String> = available.iter().filter(|lang| lang.as_str() != "osd").collect();
    let has_chi = usable.iter().any(|lang| lang.as_str() == "chi_sim");
    let has_eng = usable.iter().any(|lang| lang.as_str() == "eng");
    match (has_chi, has_eng) {
        (true, true) => "chi_sim+eng".into(),
        (true, false) => "chi_sim".into(),
        (false, true) => "eng".into(),
        _ => usable
            .first()
            .map(|lang| lang.to_string())
            .unwrap_or_else(|| "eng".into()),
    }
}

#[cfg(any(target_os = "macos", target_os = "windows", test))]
fn map_language_tag(token: &str) -> String {
    match token.trim() {
        "chi_sim" => "zh-Hans".to_string(),
        "chi_tra" => "zh-Hant".to_string(),
        "eng" => "en-US".to_string(),
        "jpn" => "ja-JP".to_string(),
        "kor" => "ko-KR".to_string(),
        "deu" => "de-DE".to_string(),
        "fra" => "fr-FR".to_string(),
        "spa" => "es-ES".to_string(),
        "rus" => "ru-RU".to_string(),
        other => other.to_string(),
    }
}

#[cfg(any(target_os = "macos", test))]
fn resolve_vision_languages(lang: &str) -> String {
    let value = lang.trim();
    if value.is_empty() {
        return "zh-Hans,en-US".into();
    }
    let mapped: Vec<String> = value
        .split(|c| c == '+' || c == ',')
        .map(map_language_tag)
        .filter(|part| !part.is_empty())
        .collect();
    if mapped.is_empty() {
        "zh-Hans,en-US".into()
    } else {
        mapped.join(",")
    }
}

/// 把 data URI（或本地路径）落成磁盘文件，供 OCR 子进程读取。
fn data_url_to_file(data_url: &str) -> Result<(PathBuf, bool), String> {
    let value = data_url.trim();
    if value.is_empty() {
        return Err("OCR 输入图片为空".into());
    }
    if let Some(rest) = value.strip_prefix("data:") {
        let comma = rest.find(',').ok_or_else(|| "无效的图片 data URI".to_string())?;
        let header = &rest[..comma];
        let payload = &rest[comma + 1..];
        let bytes = if header.to_ascii_lowercase().contains(";base64") {
            base64::engine::general_purpose::STANDARD
                .decode(payload.trim())
                .map_err(|e| format!("图片 data URI 解码失败: {e}"))?
        } else {
            payload.as_bytes().to_vec()
        };
        if bytes.is_empty() {
            return Err("无效的图片 data URI".into());
        }
        let ext = if header.contains("jpeg") {
            ".jpg"
        } else if header.contains("webp") {
            ".webp"
        } else {
            ".png"
        };
        let file = std::env::temp_dir().join(format!(
            "xsnap-ocr-{}-{}{}",
            chrono::Utc::now().timestamp_millis(),
            std::process::id(),
            ext
        ));
        std::fs::write(&file, bytes).map_err(|e| format!("写入 OCR 临时文件失败: {e}"))?;
        return Ok((file, true));
    }
    if let Some(path) = value.strip_prefix("file://") {
        return Ok((PathBuf::from(path), false));
    }
    Ok((PathBuf::from(value), false))
}

/// 执行 OCR：macOS 用系统 Vision 辅助程序，Linux/Windows 用 tesseract。
pub fn run_ocr(
    app: &tauri::AppHandle,
    data_url: &str,
    lang_override: Option<&str>,
    configured_lang: &str,
) -> Result<Value, String> {
    let (file, temporary) = data_url_to_file(data_url)?;
    if !file.exists() {
        return Err(format!("OCR 图片文件不存在: {}", file.display()));
    }
    let result = run_ocr_file(app, &file, lang_override, configured_lang);
    if temporary {
        let _ = std::fs::remove_file(&file);
    }
    result
}

fn run_ocr_file(
    app: &tauri::AppHandle,
    file: &Path,
    lang_override: Option<&str>,
    configured_lang: &str,
) -> Result<Value, String> {
    #[cfg(target_os = "macos")]
    {
        if let Some(helper) = resolve_macos_helper(app) {
            let lang = lang_override.unwrap_or(configured_lang);
            let vision_lang = resolve_vision_languages(lang);
            let output = Command::new(&helper)
                .arg(file)
                .arg(&vision_lang)
                .output()
                .map_err(|e| format!("无法启动 macOS OCR 辅助程序: {e}"))?;
            if !output.status.success() {
                let detail = String::from_utf8_lossy(&output.stderr).trim().to_string();
                let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
                if let Ok(parsed) = serde_json::from_str::<Value>(&stdout) {
                    if let Some(err) = parsed.get("error").and_then(|v| v.as_str()) {
                        return Err(format!("macOS Vision 识别失败: {err}"));
                    }
                }
                return Err(format!("macOS Vision 识别失败: {detail}"));
            }
            let stdout = String::from_utf8_lossy(&output.stdout).to_string();
            let parsed: Value = serde_json::from_str(stdout.trim())
                .map_err(|_| "macOS Vision 返回结果无法解析".to_string())?;
            if let Some(err) = parsed.get("error").and_then(|v| v.as_str()) {
                return Err(format!("macOS Vision 识别失败: {err}"));
            }
            let text = parsed
                .get("text")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            let blocks: Vec<Value> = parsed
                .get("blocks")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .filter(|block| {
                    block
                        .get("text")
                        .and_then(|v| v.as_str())
                        .map(|t| !t.trim().is_empty())
                        .unwrap_or(false)
                })
                .collect();
            let blocks_value = if blocks.is_empty() {
                json!(text
                    .lines()
                    .map(|l| l.trim())
                    .filter(|l| !l.is_empty())
                    .collect::<Vec<_>>())
            } else {
                Value::Array(blocks)
            };
            return Ok(json!({ "text": text, "blocks": blocks_value }));
        }
    }
    let _ = app;

    // Windows 优先使用系统内置 WinRT OCR（Windows.Media.Ocr），不可用时再回退 tesseract。
    #[cfg(target_os = "windows")]
    let windows_ocr_error = match windows_ocr::run(file, lang_override.unwrap_or(configured_lang)) {
        Ok(result) => return Ok(result),
        Err(err) => err,
    };

    let bin = match find_executable("tesseract") {
        Some(bin) => bin,
        None => {
            #[cfg(target_os = "windows")]
            {
                return Err(format!(
                    "Windows 系统 OCR 不可用：{windows_ocr_error}；同时未检测到 tesseract。"
                ));
            }
            #[cfg(not(target_os = "windows"))]
            {
                return Err("未检测到 tesseract：Windows/Linux 请安装 tesseract（中文需 chi_sim 语言包），macOS 使用系统 Vision 无需安装".to_string());
            }
        }
    };
    let available = tesseract_langs(&bin);
    let lang = resolve_tesseract_language(lang_override.unwrap_or(configured_lang), &available);
    let psm = std::env::var("XSNAP_OCR_PSM")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "3".into());
    let output = background_command(&bin)
        .arg(file)
        .arg("stdout")
        .arg("-l")
        .arg(&lang)
        .arg("--psm")
        .arg(&psm)
        .output()
        .map_err(|e| format!("tesseract 执行失败: {e}"))?;
    if !output.status.success() {
        let detail: String = String::from_utf8_lossy(&output.stderr)
            .trim()
            .chars()
            .take(300)
            .collect();
        return Err(if detail.is_empty() {
            "tesseract 识别失败".to_string()
        } else {
            detail
        });
    }
    let stdout = String::from_utf8_lossy(&output.stdout).replace("\r\n", "\n");
    let text = stdout.trim().to_string();
    let blocks: Vec<String> = text
        .lines()
        .map(|line| line.trim().to_string())
        .filter(|line| !line.is_empty())
        .collect();
    Ok(json!({ "text": text, "blocks": blocks }))
}

#[cfg(target_os = "windows")]
mod windows_ocr {
    use super::*;
    use windows::core::HSTRING;
    use windows::Globalization::Language;
    use windows::Graphics::Imaging::{
        BitmapAlphaMode, BitmapDecoder, BitmapInterpolationMode, BitmapPixelFormat, BitmapTransform,
        ColorManagementMode, ExifOrientationMode, SoftwareBitmap,
    };
    use windows::Media::Ocr::OcrEngine;
    use std::sync::Once;
    use windows::Storage::{FileAccessMode, StorageFile};
    use windows::Win32::System::Com::{CoIncrementMTAUsage, CoInitializeEx, COINIT_MULTITHREADED};

    thread_local! {
        static COM_APARTMENT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    /// 保证当前线程已进入 MTA（WinRT 线程模型）。
    ///
    /// 1. 进程级调用一次 `CoIncrementMTAUsage` 固定住 MTA：windows-rs 会全局缓存 WinRT
    ///    激活工厂，若 MTA 随最后一个初始化线程退出而被销毁，后续线程复用缓存工厂会崩溃。
    /// 2. 每个线程只做一次 `CoInitializeEx(MTA)`，不配对调用 `CoUninitialize`：Tauri 的
    ///    spawn_blocking 线程会被复用，线程生命周期内保持 MTA 即可。
    fn ensure_mta() {
        static MTA_PIN: Once = Once::new();
        MTA_PIN.call_once(|| {
            // 与 windows-core 内部兜底一致：持有 MTA 直到进程退出，不调用 CoDecrementMTAUsage。
            let _ = unsafe { CoIncrementMTAUsage() };
        });
        COM_APARTMENT.with(|initialized| {
            if !initialized.get() {
                // S_OK/S_FALSE 表示成功；RPC_E_CHANGED_MODE 表示线程已在 STA，WinRT 仍可用。
                let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
                initialized.set(true);
            }
        });
    }

    fn winrt_error(context: &str, err: windows::core::Error) -> String {
        format!("{context}: {} (0x{:08X})", err.message(), err.code().0 as u32)
    }

    /// 把 tesseract 风格语言码（如 "chi_sim+eng"）转成 BCP-47 候选列表。
    fn language_candidates(requested: &str) -> Vec<String> {
        requested
            .split(|c| c == '+' || c == ',')
            .map(map_language_tag)
            .filter(|tag| !tag.is_empty())
            .collect()
    }

    /// 在系统已安装的 OCR 语言标签中按请求顺序挑选最匹配的一项。
    fn match_language(requested: &str, available: &[String]) -> Option<String> {
        let candidates = language_candidates(requested);
        let lower: Vec<String> = available
            .iter()
            .map(|tag| tag.to_ascii_lowercase())
            .collect();
        for candidate in &candidates {
            let cand = candidate.to_ascii_lowercase();
            // 精确匹配，或同一语言的区域变体（zh-Hans ↔ zh-Hans-CN / en-US ↔ en-US）。
            if let Some(index) = lower.iter().position(|tag| {
                *tag == cand
                    || tag.starts_with(&format!("{cand}-"))
                    || cand.starts_with(&format!("{tag}-"))
            }) {
                return Some(available[index].clone());
            }
            // 中文简繁必须脚本一致，不能仅按 "zh" 主语言回退；其它语言允许主语言回退（en-US ↔ en-GB）。
            if cand.starts_with("zh-hans") || cand.starts_with("zh-hant") {
                continue;
            }
            let primary = cand.split('-').next().unwrap_or("");
            if primary.is_empty() {
                continue;
            }
            if let Some(index) = lower
                .iter()
                .position(|tag| tag.split('-').next().unwrap_or("") == primary)
            {
                return Some(available[index].clone());
            }
        }
        None
    }

    fn available_languages() -> Result<Vec<(String, Language)>, String> {
        let mut result = Vec::new();
        let list = OcrEngine::AvailableRecognizerLanguages()
            .map_err(|e| winrt_error("读取 Windows OCR 可用语言失败", e))?;
        for language in list {
            let tag = language
                .LanguageTag()
                .map(|value| value.to_string_lossy())
                .unwrap_or_default();
            result.push((tag, language));
        }
        Ok(result)
    }

    fn installed_list(tags: &[String]) -> String {
        if tags.is_empty() {
            "无".to_string()
        } else {
            tags.join(", ")
        }
    }

    /// 显式请求的语言缺少对应 OCR 语言包时的可读错误（中文单独提示，避免用户看不懂 BCP-47）。
    fn missing_language_error(requested: &str, candidates: &[String], tags: &[String]) -> String {
        let installed = installed_list(tags);
        let wanted = candidates.join("/");
        let chinese: Vec<&String> = candidates
            .iter()
            .filter(|tag| tag.to_ascii_lowercase().starts_with("zh"))
            .collect();
        if !chinese.is_empty() {
            let wanted_chinese = chinese
                .iter()
                .map(|tag| tag.as_str())
                .collect::<Vec<_>>()
                .join("/");
            return format!(
                "Windows 未安装中文 OCR 语言包（请求: {requested} → 需要 {wanted_chinese}；已安装: {installed}）。请在“设置 → 时间和语言 → 语言和区域”中添加中文并安装“光学字符识别”可选功能"
            );
        }
        format!(
            "Windows 未安装请求的 OCR 语言包（请求: {requested} → 需要 {wanted}；已安装: {installed}）。请在“设置 → 时间和语言 → 语言和区域”中添加对应语言并安装“光学字符识别”可选功能"
        )
    }

    fn create_engine(requested: &str) -> Result<(String, OcrEngine), String> {
        let requested = requested.trim();
        if !requested.is_empty() && !requested.eq_ignore_ascii_case("auto") {
            let available = available_languages()?;
            let tags: Vec<String> = available.iter().map(|(tag, _)| tag.clone()).collect();
            let candidates = language_candidates(requested);
            if candidates.is_empty() {
                return Err(format!(
                    "无法解析 OCR 语言设置：{requested}。请填写语言代码（如 chi_sim、eng）或留空使用系统语言"
                ));
            }
            // Windows OCR 引擎一次只识别一种语言：显式配置时只按首个候选语言创建，
            // 缺少对应语言包直接报错并回退 tesseract，不静默换成其它语言导致乱码。
            let Some(tag) = match_language(&candidates[0], &tags) else {
                return Err(missing_language_error(requested, &candidates, &tags));
            };
            if let Some((_, language)) = available
                .iter()
                .find(|(available_tag, _)| available_tag.eq_ignore_ascii_case(&tag))
            {
                if let Ok(engine) = OcrEngine::TryCreateFromLanguage(language) {
                    return Ok((tag, engine));
                }
            }
            return Err(format!(
                "创建 Windows OCR 引擎失败（请求: {requested} → {tag}；已安装: {}）",
                installed_list(&tags)
            ));
        }

        // 未配置语言（或 auto）：优先用户资料语言，其次任一已安装语言。
        let available = available_languages()?;
        if available.is_empty() {
            return Err(
                "Windows 未安装任何 OCR 识别语言包（设置 → 时间和语言 → 语言和区域 → 添加语言 → 语言选项 → 光学字符识别）"
                    .to_string(),
            );
        }
        if let Ok(engine) = OcrEngine::TryCreateFromUserProfileLanguages() {
            let tag = engine
                .RecognizerLanguage()
                .ok()
                .and_then(|language| language.LanguageTag().ok())
                .map(|tag| tag.to_string_lossy())
                .unwrap_or_default();
            let tag = if tag.is_empty() {
                "user".to_string()
            } else {
                tag
            };
            return Ok((tag, engine));
        }
        let (tag, language) = &available[0];
        OcrEngine::TryCreateFromLanguage(language)
            .map(|engine| (tag.clone(), engine))
            .map_err(|e| {
                winrt_error(
                &format!(
                    "创建 Windows OCR 引擎失败（尝试语言: {tag}；已安装: {}）",
                    installed_list(&available.iter().map(|(tag, _)| tag.clone()).collect::<Vec<_>>())
                ),
                e,
            )
        })
    }

    /// 按语言标签前缀（如 "zh" / "en"）创建系统已安装的 OCR 引擎，供自动模式跨语言补充识别。
    fn create_engine_by_prefix(prefix: &str) -> Option<OcrEngine> {
        let available = available_languages().ok()?;
        let (_, language) = available
            .into_iter()
            .find(|(tag, _)| tag.to_ascii_lowercase().starts_with(prefix))?;
        OcrEngine::TryCreateFromLanguage(&language).ok()
    }

    /// 统计文本中的中日韩字符（汉字/假名/谚文）数量，用于判断截图主要文字体系。
    fn cjk_script_count(text: &str) -> usize {
        text.chars()
            .filter(|c| {
                matches!(
                    *c,
                    '\u{3040}'..='\u{30ff}'
                        | '\u{31f0}'..='\u{31ff}'
                        | '\u{3400}'..='\u{4dbf}'
                        | '\u{4e00}'..='\u{9fff}'
                        | '\u{f900}'..='\u{faff}'
                        | '\u{ac00}'..='\u{d7af}'
                        | '\u{1100}'..='\u{11ff}'
                        | '\u{3130}'..='\u{318f}'
                )
            })
            .count()
    }

    /// 用指定引擎识别已解码位图，返回 (整段文本, 行文本列表)。
    fn recognize(engine: &OcrEngine, bitmap: &SoftwareBitmap) -> Result<(String, Vec<String>), String> {
        let result = engine
            .RecognizeAsync(bitmap)
            .map_err(|e| winrt_error("Windows OCR 启动识别失败", e))?
            .get()
            .map_err(|e| winrt_error("Windows OCR 识别失败", e))?;
        let lines = result
            .Lines()
            .map_err(|e| winrt_error("读取 Windows OCR 结果失败", e))?;
        let mut blocks: Vec<String> = Vec::new();
        for line in lines {
            if let Ok(text) = line.Text() {
                let text = text.to_string_lossy().trim().to_string();
                if !text.is_empty() {
                    blocks.push(text);
                }
            }
        }
        let text = blocks.join("\n");
        Ok((text, blocks))
    }

    fn decode_bitmap(path: &Path) -> Result<SoftwareBitmap, String> {
        let path_hstring = HSTRING::from(path.to_string_lossy().into_owned());
        let file = StorageFile::GetFileFromPathAsync(&path_hstring)
            .map_err(|e| winrt_error("打开 OCR 图片失败", e))?
            .get()
            .map_err(|e| winrt_error("打开 OCR 图片失败", e))?;
        let stream = file
            .OpenAsync(FileAccessMode::Read)
            .map_err(|e| winrt_error("读取 OCR 图片流失败", e))?
            .get()
            .map_err(|e| winrt_error("读取 OCR 图片流失败", e))?;
        let decoder = BitmapDecoder::CreateAsync(&stream)
            .map_err(|e| winrt_error("解码 OCR 图片失败", e))?
            .get()
            .map_err(|e| winrt_error("解码 OCR 图片失败", e))?;
        let width = decoder
            .PixelWidth()
            .map_err(|e| winrt_error("读取图片尺寸失败", e))?;
        let height = decoder
            .PixelHeight()
            .map_err(|e| winrt_error("读取图片尺寸失败", e))?;

        // 小图放大 2 倍可明显提升小字号识别率；同时不超过 WinRT OCR 的最大边长限制。
        let mut scale: f64 = if width.min(height) < 480 { 2.0 } else { 1.0 };
        let max_dimension = OcrEngine::MaxImageDimension().unwrap_or(0);
        if max_dimension > 0 {
            let longest = width.max(height) as f64;
            if longest > 0.0 {
                scale = scale.min(max_dimension as f64 / longest);
            }
        }
        if !(scale > 0.0) {
            scale = 1.0;
        }
        let scaled_width = ((width as f64 * scale).floor() as u32).max(1);
        let scaled_height = ((height as f64 * scale).floor() as u32).max(1);

        let converted = if scaled_width != width || scaled_height != height {
            let transform = BitmapTransform::new()
                .map_err(|e| winrt_error("创建图片缩放参数失败", e))?;
            transform
                .SetScaledWidth(scaled_width)
                .map_err(|e| winrt_error("设置图片缩放宽度失败", e))?;
            transform
                .SetScaledHeight(scaled_height)
                .map_err(|e| winrt_error("设置图片缩放高度失败", e))?;
            let _ = transform.SetInterpolationMode(BitmapInterpolationMode::Fant);
            decoder
                .GetSoftwareBitmapTransformedAsync(
                    BitmapPixelFormat::Bgra8,
                    BitmapAlphaMode::Premultiplied,
                    &transform,
                    ExifOrientationMode::RespectExifOrientation,
                    ColorManagementMode::DoNotColorManage,
                )
                .map_err(|e| winrt_error("转换 OCR 图片格式失败", e))?
                .get()
                .map_err(|e| winrt_error("转换 OCR 图片格式失败", e))?
        } else {
            decoder
                .GetSoftwareBitmapConvertedAsync(
                    BitmapPixelFormat::Bgra8,
                    BitmapAlphaMode::Premultiplied,
                )
                .map_err(|e| winrt_error("转换 OCR 图片格式失败", e))?
                .get()
                .map_err(|e| winrt_error("转换 OCR 图片格式失败", e))?
        };
        Ok(converted)
    }

    pub fn run(file: &Path, requested: &str) -> Result<Value, String> {
        ensure_mta();
        let (primary_tag, engine) = create_engine(requested)?;
        let bitmap = decode_bitmap(file)?;
        let (mut text, mut blocks) = recognize(&engine, &bitmap)?;
        let trimmed = requested.trim();
        let is_auto = trimmed.is_empty() || trimmed.eq_ignore_ascii_case("auto");
        if is_auto {
            let lower_tag = primary_tag.to_ascii_lowercase();
            if lower_tag.starts_with("zh") {
                // 中文引擎遇到纯英文截图时可能把个别单词误判成汉字：只有出现至少 2 个
                // 中日韩字符才认为截图确实含中文，否则改用英文引擎的结果（若系统已安装）。
                if cjk_script_count(&text) <= 1 {
                    if let Some(alt_engine) = create_engine_by_prefix("en") {
                        if let Ok((alt_text, alt_blocks)) = recognize(&alt_engine, &bitmap) {
                            if !alt_text.trim().is_empty()
                                && cjk_script_count(&alt_text) <= cjk_script_count(&text)
                            {
                                text = alt_text;
                                blocks = alt_blocks;
                            }
                        }
                    }
                }
            } else if cjk_script_count(&text) == 0 {
                // 默认引擎（如 en-US）读中英混合截图时只返回英文片段：若系统装有中文引擎，
                // 再用中文引擎识别一次；出现至少 2 个中日韩字符说明截图含中文，采用中文结果。
                if let Some(alt_engine) = create_engine_by_prefix("zh") {
                    if let Ok((alt_text, alt_blocks)) = recognize(&alt_engine, &bitmap) {
                        if cjk_script_count(&alt_text) >= 2 {
                            text = alt_text;
                            blocks = alt_blocks;
                        }
                    }
                }
            }
        }
        Ok(json!({ "text": text, "blocks": blocks }))
    }

    pub fn describe() -> Value {
        ensure_mta();
        match available_languages() {
            Ok(languages) if !languages.is_empty() => {
                let tags: Vec<String> = languages.into_iter().map(|(tag, _)| tag).collect();
                json!({
                    "engine": "windows-ocr",
                    "label": format!("Windows 系统 OCR（{}）", tags.join(", ")),
                    "available": true,
                    "languages": tags
                })
            }
            Ok(_) => json!({
                "engine": "windows-ocr",
                "label": "Windows 系统 OCR 不可用（未安装识别语言包）",
                "available": false,
                "languages": []
            }),
            Err(err) => json!({
                "engine": "windows-ocr",
                "label": format!("Windows 系统 OCR 不可用（{err}）"),
                "available": false
            }),
        }
    }

    #[cfg(test)]
    pub fn language_matches(requested: &str, available: &[String]) -> Option<String> {
        match_language(requested, available)
    }
}

/// 描述当前可用的 OCR 引擎（设置页面展示用）。
pub fn describe_engine(app: &tauri::AppHandle) -> Value {
    #[cfg(target_os = "macos")]
    if resolve_macos_helper(app).is_some() {
        return json!({
            "engine": "macos-vision",
            "label": "macOS Vision（系统内置）",
            "available": true
        });
    }
    let _ = app;
    #[cfg(target_os = "windows")]
    {
        let ocr = windows_ocr::describe();
        if ocr.get("available").and_then(Value::as_bool) == Some(true) {
            return ocr;
        }
    }
    if let Some(bin) = find_executable("tesseract") {
        let languages = tesseract_langs(&bin);
        return json!({
            "engine": "tesseract",
            "label": format!("tesseract（{}）", bin.display()),
            "available": true,
            "languages": languages
        });
    }
    #[cfg(target_os = "windows")]
    {
        return json!({
            "engine": "none",
            "label": "未检测到 OCR 引擎（Windows 请在“设置 → 时间和语言 → 语言和区域”中安装语言的“光学字符识别”功能，或安装 tesseract）",
            "available": false
        });
    }
    #[cfg(not(target_os = "windows"))]
    json!({
        "engine": "none",
        "label": "未检测到 OCR 引擎（Linux/Windows 请安装 tesseract）",
        "available": false
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_language_codes_to_bcp47() {
        assert_eq!(map_language_tag("chi_sim"), "zh-Hans");
        assert_eq!(map_language_tag("chi_tra"), "zh-Hant");
        assert_eq!(map_language_tag("eng"), "en-US");
        assert_eq!(map_language_tag("jpn"), "ja-JP");
        assert_eq!(map_language_tag("kor"), "ko-KR");
        assert_eq!(map_language_tag("deu"), "de-DE");
        assert_eq!(map_language_tag("fra"), "fr-FR");
        assert_eq!(map_language_tag("spa"), "es-ES");
        assert_eq!(map_language_tag("rus"), "ru-RU");
        assert_eq!(map_language_tag("en-GB"), "en-GB");
        assert_eq!(resolve_vision_languages("chi_sim+eng"), "zh-Hans,en-US");
        assert_eq!(resolve_vision_languages(""), "zh-Hans,en-US");
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn matches_installed_windows_ocr_languages() {
        let available = vec!["en-US".to_string(), "zh-Hans-CN".to_string()];
        let matched = |requested: &str| windows_ocr::language_matches(requested, &available);
        assert_eq!(matched("chi_sim").as_deref(), Some("zh-Hans-CN"));
        assert_eq!(matched("chi_sim+eng").as_deref(), Some("zh-Hans-CN"));
        assert_eq!(matched("eng").as_deref(), Some("en-US"));
        assert_eq!(matched("en-GB").as_deref(), Some("en-US"));
        assert_eq!(matched("chi_tra"), None);
        assert_eq!(matched("jpn"), None);
        assert_eq!(matched(""), None);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn describes_windows_ocr_engine() {
        let desc = windows_ocr::describe();
        println!("windows ocr describe: {desc}");
        assert_eq!(desc["engine"], "windows-ocr");
        if desc["available"].as_bool() == Some(true) {
            let languages = desc["languages"].as_array().expect("languages 应为数组");
            assert!(!languages.is_empty());
        } else {
            eprintln!("当前 Windows 未安装 OCR 语言包，跳过语言列表断言");
        }
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_ocr_reports_unreadable_image() {
        let err = windows_ocr::run(Path::new(r"C:\xsnap-does-not-exist\missing.png"), "")
            .expect_err("不存在的图片应返回错误");
        println!("missing image error: {err}");
        assert!(err.contains("打开 OCR 图片"), "错误信息不可读: {err}");
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_ocr_reads_image_from_env() {
        let Some(path) = std::env::var_os("XSNAP_WIN_OCR_TEST_IMAGE") else {
            eprintln!("XSNAP_WIN_OCR_TEST_IMAGE 未设置，跳过真实图片测试");
            return;
        };
        let started = std::time::Instant::now();
        let result = windows_ocr::run(Path::new(&path), "").expect("Windows OCR 识别失败");
        let elapsed = started.elapsed();
        println!("windows_ocr result: {result} elapsed={elapsed:?}");
        let text = result["text"].as_str().unwrap_or("").to_lowercase();
        assert!(text.contains("hello"), "unexpected OCR text: {text:?}");
        let blocks = result["blocks"].as_array().expect("blocks 应为数组");
        assert!(!blocks.is_empty());
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_ocr_explicit_missing_language_errors() {
        let Some(path) = std::env::var_os("XSNAP_WIN_OCR_TEST_IMAGE") else {
            eprintln!("XSNAP_WIN_OCR_TEST_IMAGE 未设置，跳过缺失语言包测试");
            return;
        };
        // 显式请求不存在的语言：不静默换成系统语言，而是返回可读错误（调用方回退 tesseract）。
        let err = windows_ocr::run(Path::new(&path), "zzz")
            .expect_err("显式请求不存在的语言应报错而不是静默识别");
        println!("missing language error: {err}");
        assert!(err.contains("Windows 未安装"), "错误信息不可读: {err}");
        assert!(err.contains("已安装"), "错误信息缺少已安装语言: {err}");
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_ocr_explicit_chinese_hints_language_pack() {
        let Some(path) = std::env::var_os("XSNAP_WIN_OCR_TEST_IMAGE") else {
            eprintln!("XSNAP_WIN_OCR_TEST_IMAGE 未设置，跳过中文语言包提示测试");
            return;
        };
        let desc = windows_ocr::describe();
        let has_chinese = desc["languages"]
            .as_array()
            .map(|langs| {
                langs.iter().any(|lang| {
                    lang.as_str()
                        .map(|tag| tag.to_ascii_lowercase().starts_with("zh"))
                        .unwrap_or(false)
                })
            })
            .unwrap_or(false);
        if has_chinese {
            eprintln!("本机已安装中文 OCR 语言包，跳过中文缺失错误测试");
            return;
        }
        let err = windows_ocr::run(Path::new(&path), "chi_sim")
            .expect_err("仅 en-US 语言包时请求中文应返回缺失语言包错误");
        println!("chinese missing error: {err}");
        assert!(err.contains("Windows 未安装中文 OCR 语言包"), "错误提示不明确: {err}");
        assert!(err.contains("光学字符识别"), "错误提示缺少安装指引: {err}");
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_ocr_works_on_fresh_threads() {
        let Some(path) = std::env::var_os("XSNAP_WIN_OCR_TEST_IMAGE") else {
            eprintln!("XSNAP_WIN_OCR_TEST_IMAGE 未设置，跳过多线程测试");
            return;
        };
        let handles: Vec<_> = (0..3)
            .map(|_| {
                let path = path.clone();
                std::thread::spawn(move || {
                    let result = windows_ocr::run(Path::new(&path), "").expect("线程内 OCR 失败");
                    result["text"].as_str().unwrap_or("").to_lowercase()
                })
            })
            .collect();
        for handle in handles {
            let text = handle.join().expect("OCR 线程 panic");
            assert!(text.contains("hello"), "unexpected OCR text: {text:?}");
        }
    }
}
