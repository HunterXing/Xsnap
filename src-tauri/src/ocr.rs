use base64::Engine;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Command;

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

fn tesseract_langs(bin: &Path) -> Vec<String> {
    match Command::new(bin).arg("--list-langs").output() {
        Ok(output) => String::from_utf8_lossy(&output.stdout)
            .lines()
            .map(|line| line.trim().to_string())
            .filter(|line| {
                !line.is_empty() && !line.to_lowercase().starts_with("list of available")
            })
            .collect(),
        Err(_) => Vec::new(),
    }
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

fn resolve_vision_languages(lang: &str) -> String {
    let value = lang.trim();
    if value.is_empty() {
        return "zh-Hans,en-US".into();
    }
    let mapped: Vec<String> = value
        .split(|c| c == '+' || c == ',')
        .map(|part| match part.trim() {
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
        })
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

    let bin = find_executable("tesseract").ok_or_else(|| {
        "未检测到 tesseract：Windows/Linux 请安装 tesseract（中文需 chi_sim 语言包），macOS 使用系统 Vision 无需安装".to_string()
    })?;
    let available = tesseract_langs(&bin);
    let lang = resolve_tesseract_language(lang_override.unwrap_or(configured_lang), &available);
    let psm = std::env::var("XSNAP_OCR_PSM")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "3".into());
    let output = Command::new(&bin)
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
    if let Some(bin) = find_executable("tesseract") {
        let languages = tesseract_langs(&bin);
        return json!({
            "engine": "tesseract",
            "label": format!("tesseract（{}）", bin.display()),
            "available": true,
            "languages": languages
        });
    }
    json!({
        "engine": "none",
        "label": "未检测到 OCR 引擎（Linux/Windows 请安装 tesseract）",
        "available": false
    })
}
