use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};

/// 应用设置（与前端 settings.js 的字段名一一对应，序列化为 camelCase）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    /// 全局截图快捷键（如 CommandOrControl+Shift+X）。
    pub shortcut: String,
    /// 开机自启。
    pub auto_start: bool,
    /// 默认保存目录（空 = 系统图片目录）。
    pub save_dir: String,
    /// OCR 语言（空 = 自动）。
    pub ocr_lang: String,
    /// 启动后自动检查更新。
    pub auto_check_update: bool,
    /// 截图延迟（秒，0 = 立即截图）。
    pub capture_delay: u32,
    /// 首次运行标记。
    pub first_run: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            shortcut: "CommandOrControl+Shift+X".into(),
            auto_start: false,
            save_dir: String::new(),
            ocr_lang: String::new(),
            auto_check_update: true,
            capture_delay: 0,
            first_run: true,
        }
    }
}

/// 配置与键值数据存储（settings.json / storage.json 位于应用配置目录）。
#[derive(Debug, Clone)]
pub struct Store {
    pub dir: PathBuf,
}

fn read_json(path: &Path, fallback: Value) -> Value {
    let raw = match std::fs::read_to_string(path) {
        Ok(raw) => raw,
        Err(_) => return fallback,
    };
    // 兼容带 UTF-8 BOM 的配置文件（Windows 编辑器/脚本常写入 BOM），
    // 避免整份设置被判定解析失败而重置为默认值。
    let raw = raw.strip_prefix('\u{feff}').unwrap_or(&raw);
    serde_json::from_str::<Value>(raw)
        .ok()
        .filter(|value| value.is_object())
        .unwrap_or(fallback)
}

fn write_json(path: &Path, value: &Value) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(text) = serde_json::to_string_pretty(value) {
        let _ = std::fs::write(path, text);
    }
}

impl Store {
    pub fn new(dir: PathBuf) -> Self {
        let _ = std::fs::create_dir_all(&dir);
        Self { dir }
    }

    fn settings_path(&self) -> PathBuf {
        self.dir.join("settings.json")
    }

    fn storage_path(&self) -> PathBuf {
        self.dir.join("storage.json")
    }

    pub fn load_settings(&self) -> Settings {
        let value = read_json(&self.settings_path(), Value::Object(Map::new()));
        serde_json::from_value(value).unwrap_or_default()
    }

    pub fn save_settings(&self, settings: &Settings) {
        if let Ok(value) = serde_json::to_value(settings) {
            write_json(&self.settings_path(), &value);
        }
    }

    pub fn load_storage(&self) -> Map<String, Value> {
        match read_json(&self.storage_path(), Value::Object(Map::new())) {
            Value::Object(map) => map,
            _ => Map::new(),
        }
    }

    pub fn save_storage(&self, map: &Map<String, Value>) {
        write_json(&self.storage_path(), &Value::Object(map.clone()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_camel_case_and_legacy_defaults() {
        let parsed: Settings =
            serde_json::from_str(r#"{"shortcut":"Ctrl+Shift+A","captureDelay":3}"#).unwrap();
        assert_eq!(parsed.shortcut, "Ctrl+Shift+A");
        assert_eq!(parsed.capture_delay, 3);
        // 旧配置里没有 captureDelay 字段时回落到默认 0，而不是整份设置失效
        let legacy: Settings = serde_json::from_str(r#"{"shortcut":"Ctrl+Shift+A"}"#).unwrap();
        assert_eq!(legacy.capture_delay, 0);
        assert_eq!(legacy.auto_check_update, true);
        let value = serde_json::to_value(Settings::default()).unwrap();
        assert_eq!(value["captureDelay"], serde_json::json!(0));
    }
}
