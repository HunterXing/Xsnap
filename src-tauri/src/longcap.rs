//! 滚动长截图：在选区上模拟滚轮向下滚动，逐帧截取并按重叠区域拼接成长图。

use crate::overlay::{collect_displays, hide_session_windows};
use crate::windows::{
    monitor_for_display, resolve_display_index, show_capture_bar, show_longcap_result, BarState,
    DisplayHint,
};
use base64::Engine;
#[cfg(not(target_os = "windows"))]
use enigo::Mouse;
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::RgbaImage;
use image::ImageEncoder;
use serde::Serialize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager};
use xcap::Monitor;

/// 长截图结果。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LongcapResult {
    pub data_url: String,
    pub width: u32,
    pub height: u32,
    pub note: String,
}

/// 长图最大物理高度。
const MAX_PHYSICAL_HEIGHT: u32 = 24000;
/// 最多滚动拼接次数。
const MAX_ITERATIONS: u32 = 160;
/// 单次长截图最长耗时。
const MAX_DURATION: Duration = Duration::from_secs(180);
/// 需要的最小重叠比例（重叠高度 / 选区高度）。
const MIN_OVERLAP_RATIO: f64 = 0.25;

/// 可被取消标志打断的等待；返回 false 表示已取消。
fn sleep_cancelable(duration: Duration, cancel: &AtomicBool) -> bool {
    let deadline = Instant::now() + duration;
    loop {
        if cancel.load(Ordering::SeqCst) {
            return false;
        }
        let now = Instant::now();
        if now >= deadline {
            return true;
        }
        std::thread::sleep((deadline - now).min(Duration::from_millis(20)));
    }
}

/// Windows 原生滚动模拟：物理虚拟桌面坐标 + SendInput 滚轮。
/// enigo 0.6.1 在 Windows 上按主屏（SM_CXSCREEN）归一化绝对坐标且不使用
/// MOUSEEVENTF_VIRTUALDESK，副屏/负坐标屏会移动到错误位置。
#[cfg(target_os = "windows")]
#[allow(dead_code)]
mod win_input {
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct MouseInput {
        dx: i32,
        dy: i32,
        mouse_data: u32,
        flags: u32,
        time: u32,
        extra_info: usize,
    }

    #[repr(C)]
    union InputUnion {
        mi: MouseInput,
    }

    #[repr(C)]
    struct Input {
        input_type: u32,
        data: InputUnion,
    }

    const INPUT_MOUSE: u32 = 0;
    const MOUSEEVENTF_WHEEL: u32 = 0x0800;
    const WHEEL_DELTA: i32 = 120;

    #[link(name = "user32")]
    extern "system" {
        fn SetCursorPos(x: i32, y: i32) -> i32;
        fn SendInput(count: u32, inputs: *const Input, size: i32) -> u32;
    }

    /// 把光标移动到物理桌面坐标（支持负坐标副屏）。
    pub fn move_cursor(x: i32, y: i32) -> bool {
        unsafe { SetCursorPos(x, y) != 0 }
    }

    /// 发送滚轮事件：notches > 0 向下滚动。
    pub fn scroll_wheel(notches: i32) -> bool {
        let input = Input {
            input_type: INPUT_MOUSE,
            data: InputUnion {
                mi: MouseInput {
                    dx: 0,
                    dy: 0,
                    mouse_data: (-notches * WHEEL_DELTA) as u32,
                    flags: MOUSEEVENTF_WHEEL,
                    time: 0,
                    extra_info: 0,
                },
            },
        };
        let sent = unsafe { SendInput(1, &input, std::mem::size_of::<Input>() as i32) };
        sent == 1
    }
}

/// 截取选区（逻辑 DIP）在监视器物理画面中的对应区域。
fn capture_crop(
    monitor: &Monitor,
    display: &crate::overlay::SessionDisplay,
    bounds: &crate::Bounds,
) -> Result<RgbaImage, String> {
    crate::overlay::capture_selection_image(monitor, display, bounds)
}

/// 两行像素的平均绝对差（0–255），按固定步长抽样以控制开销。
fn row_mad(a: &RgbaImage, ay: u32, b: &RgbaImage, by: u32) -> f64 {
    let w = a.width() as usize;
    let pa = a.as_raw();
    let pb = b.as_raw();
    let base_a = ay as usize * w * 4;
    let base_b = by as usize * w * 4;
    let step = (w / 200).max(1);
    let mut sum: u64 = 0;
    let mut n: u64 = 0;
    let mut i = 0usize;
    while i < w {
        let oa = base_a + i * 4;
        let ob = base_b + i * 4;
        sum += (pa[oa] as i32 - pb[ob] as i32).unsigned_abs() as u64;
        sum += (pa[oa + 1] as i32 - pb[ob + 1] as i32).unsigned_abs() as u64;
        sum += (pa[oa + 2] as i32 - pb[ob + 2] as i32).unsigned_abs() as u64;
        n += 3;
        i += step;
    }
    if n == 0 {
        0.0
    } else {
        sum as f64 / n as f64
    }
}

/// 判断两帧是否几乎一致（抽样行比较）。
pub fn frames_close(a: &RgbaImage, b: &RgbaImage) -> bool {
    if a.dimensions() != b.dimensions() {
        return false;
    }
    let h = a.height();
    let rows = 24.min(h).max(1);
    let mut total = 0.0;
    for k in 0..rows {
        let row = if rows <= 1 {
            0
        } else {
            (k as u64 * (h as u64 - 1) / (rows as u64 - 1)) as u32
        };
        total += row_mad(a, row, b, row);
    }
    (total / rows as f64) < 0.2
}

/// 在前后两帧之间寻找滚动位移：返回 (shift, score)。
/// shift 满足 new[i] ≈ prev[i + shift]，重叠高度为 h - shift。
pub fn find_scroll_shift(
    prev: &RgbaImage,
    new: &RgbaImage,
    min_overlap_ratio: f64,
) -> Option<(u32, f64)> {
    let w = prev.width();
    let h = prev.height();
    if w != new.width() || h != new.height() || h < 40 {
        return None;
    }
    let min_overlap = ((h as f64 * min_overlap_ratio).ceil() as u32).max(32);
    if h <= min_overlap + 2 {
        return None;
    }
    let max_shift = h - min_overlap;
    let probe: u32 = 20;
    let mut best: Option<(u32, f64)> = None;
    for s in 1..=max_shift {
        let overlap = h - s;
        let rows = probe.min(overlap).max(1);
        let rows_f = rows as f64;
        let mut total = 0.0;
        let mut abandoned = false;
        for k in 0..rows {
            let row = if rows <= 1 {
                0
            } else {
                (k as u64 * (overlap as u64 - 1) / (rows as u64 - 1)) as u32
            };
            total += row_mad(prev, row + s, new, row);
            // 剩余行最理想也只是 0 分，因此当前平均分是最终得分下界；一旦下界已无法
            // 优于当前最优解（且 s 递增使并列判据永不成立），立即放弃该位移。
            if let Some((_, best_score)) = best {
                if total / rows_f > best_score - 0.05 + 1e-9 {
                    abandoned = true;
                    break;
                }
            }
        }
        if abandoned {
            continue;
        }
        let score = total / rows_f;
        let better = match best {
            None => true,
            Some((bs, bscore)) => score + 0.05 < bscore || (score <= bscore + 0.05 && s < bs),
        };
        if better {
            best = Some((s, score));
        }
    }
    match best {
        Some((s, score)) if score <= 2.5 => Some((s, score)),
        _ => None,
    }
}

/// 把新帧底部 shift 行追加到累计长图上。
#[cfg(test)]
fn append_rows(acc: &RgbaImage, frame: &RgbaImage, shift: u32) -> RgbaImage {
    let w = acc.width() as usize;
    let h = frame.height();
    let new_h = acc.height() + shift;
    let mut buf = Vec::with_capacity(w * 4 * new_h as usize);
    buf.extend_from_slice(acc.as_raw());
    let start = (h - shift) as usize * w * 4;
    buf.extend_from_slice(&frame.as_raw()[start..]);
    RgbaImage::from_raw(acc.width(), new_h, buf).expect("append_rows 尺寸一致")
}

/// 执行长截图流程（阻塞）。
fn run_longcap(
    app: &AppHandle,
    bounds: crate::Bounds,
    cancel: Arc<AtomicBool>,
    hint: DisplayHint,
) -> Result<LongcapResult, String> {
    let displays = collect_displays();
    if displays.is_empty() {
        return Err("未检测到可用显示器".into());
    }
    let idx = resolve_display_index(&displays, &bounds, &hint);
    let display = displays[idx].clone();
    let monitors = Monitor::all().map_err(|err| format!("枚举显示器失败: {err}"))?;
    let monitor = monitor_for_display(&monitors, &display, idx).ok_or("显示器索引越界")?;

    let mut prev = capture_crop(monitor, &display, &bounds)?;
    // 用可增长的原始像素缓冲原地追加，避免每拼接一段都整图重新分配/拷贝（O(n²)）。
    let acc_width = prev.width();
    let mut acc_height = prev.height();
    let mut acc_buf: Vec<u8> = Vec::with_capacity(prev.as_raw().len());
    acc_buf.extend_from_slice(prev.as_raw());
    let mut segments = 1u32;
    let mut note = String::new();
    let started = Instant::now();

    let cx = bounds.x + bounds.width as i32 / 2;
    let cy = bounds.y + bounds.height as i32 / 2;
    let original_cursor = match mouse_position::mouse_position::Mouse::get_mouse_position() {
        mouse_position::mouse_position::Mouse::Position { x, y } => Some((x, y)),
        _ => None,
    };
    // 非 Windows 仍用 enigo 模拟滚轮；坐标按平台像素单位换算。
    #[cfg(not(target_os = "windows"))]
    let scale = if cfg!(target_os = "macos") {
        1.0
    } else {
        display.scale_factor.max(1.0)
    };
    // Windows：逻辑选区中心 → 物理桌面坐标（支持副屏/负坐标/混合 DPI）。
    #[cfg(target_os = "windows")]
    let (scroll_x, scroll_y) = {
        let scale = if display.scale_factor.is_finite() && display.scale_factor > 0.0 {
            display.scale_factor
        } else {
            1.0
        };
        let x = display.physical_x + ((cx as f64 - display.x as f64) * scale).round() as i32;
        let y = display.physical_y + ((cy as f64 - display.y as f64) * scale).round() as i32;
        (
            x.clamp(
                display.physical_x,
                display.physical_x
                    + (display.physical_width.saturating_sub(1) as i32),
            ),
            y.clamp(
                display.physical_y,
                display.physical_y
                    + (display.physical_height.saturating_sub(1) as i32),
            ),
        )
    };
    #[cfg(not(target_os = "windows"))]
    let scroll_x = (cx as f64 * scale).round() as i32;
    #[cfg(not(target_os = "windows"))]
    let scroll_y = (cy as f64 * scale).round() as i32;

    #[cfg(not(target_os = "windows"))]
    let mut enigo = enigo::Enigo::new(&enigo::Settings::default()).ok();
    #[cfg(target_os = "windows")]
    let can_scroll = true;
    #[cfg(not(target_os = "windows"))]
    let can_scroll = enigo.is_some();
    if !can_scroll {
        note = "无法初始化滚动模拟".into();
    }

    let mut notches: i32 = 1;
    let mut iterations = 0u32;
    while can_scroll
        && iterations < MAX_ITERATIONS
        && acc_height < MAX_PHYSICAL_HEIGHT
        && !cancel.load(Ordering::SeqCst)
        && started.elapsed() < MAX_DURATION
    {
        iterations += 1;
        #[cfg(target_os = "windows")]
        {
            if !win_input::move_cursor(scroll_x, scroll_y) {
                note = "移动鼠标失败".into();
                break;
            }
            if !sleep_cancelable(Duration::from_millis(40), &cancel) {
                break;
            }
            if !win_input::scroll_wheel(notches) {
                note = "滚动模拟失败".into();
                break;
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            let engine = enigo.as_mut().unwrap();
            let _ = engine.move_mouse(scroll_x, scroll_y, enigo::Coordinate::Abs);
            if !sleep_cancelable(Duration::from_millis(40), &cancel) {
                break;
            }
            if let Err(err) = engine.scroll(notches, enigo::Axis::Vertical) {
                eprintln!("[xsnap] 滚轮模拟失败: {err}");
                note = "滚动模拟失败".into();
                break;
            }
        }

        // 等滚动动画停稳：连续两次抓屏一致即视为稳定。
        if !sleep_cancelable(Duration::from_millis(120), &cancel) {
            break;
        }
        let mut frame = capture_crop(monitor, &display, &bounds)?;
        let mut cancelled = false;
        for _ in 0..12 {
            if !sleep_cancelable(Duration::from_millis(70), &cancel) {
                cancelled = true;
                break;
            }
            let next = capture_crop(monitor, &display, &bounds)?;
            let same = frames_close(&frame, &next);
            frame = next;
            if same {
                break;
            }
        }
        if cancelled || cancel.load(Ordering::SeqCst) {
            break;
        }
        // 画面没有变化：已到底部。
        if frames_close(&prev, &frame) {
            break;
        }
        match find_scroll_shift(&prev, &frame, MIN_OVERLAP_RATIO) {
            Some((shift, _score)) => {
                let h = frame.height();
                if shift == 0 || shift >= h {
                    break;
                }
                let start = (h - shift) as usize * acc_width as usize * 4;
                acc_buf.extend_from_slice(&frame.as_raw()[start..]);
                acc_height += shift;
                prev = frame;
                segments += 1;
                eprintln!(
                    "[xsnap] longcap iter={} notches={} shift={} h={} acc_h={}",
                    iterations,
                    notches,
                    shift,
                    h,
                    acc_height
                );
                let _ = app.emit(
                    "xsnap:longcap-progress",
                    serde_json::json!({ "segments": segments, "height": acc_height }),
                );
                // 自适应步长：滚得太少就加一格，滚得太多就减一格。
                if shift * 100 < h * 30 {
                    notches = (notches + 1).min(8);
                } else if shift * 100 > h * 70 {
                    notches = (notches - 1).max(1);
                }
                if acc_height >= MAX_PHYSICAL_HEIGHT {
                    note = "已达到最大长度上限".into();
                    break;
                }
            }
            None => {
                if note.is_empty() {
                    note = "未能匹配滚动重叠区域，已提前结束".into();
                }
                break;
            }
        }
    }

    if iterations >= MAX_ITERATIONS && note.is_empty() {
        note = "已达到最大拼接次数上限".into();
    }
    eprintln!(
        "[xsnap] longcap done: iterations={} segments={} acc_h={} note={}",
        iterations, segments, acc_height, note
    );
    // 恢复鼠标位置。
    if let Some((ox, oy)) = original_cursor {
        #[cfg(target_os = "windows")]
        {
            let _ = win_input::move_cursor(ox, oy);
        }
        #[cfg(not(target_os = "windows"))]
        if let Some(engine) = enigo.as_mut() {
            let _ = engine.move_mouse(
                (ox as f64 / scale).round() as i32,
                (oy as f64 / scale).round() as i32,
                enigo::Coordinate::Abs,
            );
        }
    }

    let acc = RgbaImage::from_raw(acc_width, acc_height, acc_buf)
        .ok_or_else(|| "长截图拼接缓冲区异常".to_string())?;
    // 长图结果只需无损 PNG；Fast+Sub 对超大长图可省下大量编码时间。
    let mut buffer: Vec<u8> = Vec::new();
    PngEncoder::new_with_quality(&mut buffer, CompressionType::Fast, FilterType::Sub)
        .write_image(
            acc.as_raw(),
            acc.width(),
            acc.height(),
            image::ExtendedColorType::Rgba8,
        )
        .map_err(|err| format!("PNG 编码失败: {err}"))?;
    let data_url = format!(
        "data:image/png;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(&buffer)
    );

    Ok(LongcapResult {
        data_url,
        width: acc.width(),
        height: acc.height(),
        note,
    })
}

/// 启动滚动长截图（由覆盖层在选区确定后调用）。
#[tauri::command]
pub fn longcap_start(
    app: AppHandle,
    window: tauri::WebviewWindow,
    bounds: crate::Bounds,
) -> Result<(), String> {
    let hint = DisplayHint::from_window(&app, &window);
    let state = app.state::<crate::AppState>();
    {
        let mut running = state.longcap_running.lock().unwrap();
        if running.is_some() {
            return Err("已有长截图正在进行中".into());
        }
        *running = Some(Arc::new(AtomicBool::new(false)));
    }
    let cancel = state
        .longcap_running
        .lock()
        .unwrap()
        .as_ref()
        .unwrap()
        .clone();
    *state.longcap_result.lock().unwrap() = None;
    {
        let mut bar = state.bar.lock().unwrap();
        *bar = BarState {
            mode: "longcap".into(),
            started_at_ms: crate::now_ms(),
            ..Default::default()
        };
    }

    let app2 = app.clone();
    tauri::async_runtime::spawn(async move {
        hide_session_windows(&app2);
        let _ = tauri::async_runtime::spawn_blocking(|| {
            std::thread::sleep(Duration::from_millis(320));
        })
        .await;
        let _ = show_capture_bar(&app2, &bounds, 340.0, &hint);

        let app3 = app2.clone();
        let result = match tauri::async_runtime::spawn_blocking(move || {
            run_longcap(&app3, bounds, cancel, hint)
        })
        .await
        {
            Ok(value) => value,
            Err(err) => Err(format!("长截图任务异常: {err}")),
        };

        let app4 = app2.clone();
        let state = app4.state::<crate::AppState>();
        *state.longcap_running.lock().unwrap() = None;
        if let Some(window) = app4.get_webview_window("capture-bar") {
            let _ = window.destroy();
        }
        match result {
            Ok(res) => {
                *app4.state::<crate::AppState>().longcap_result.lock().unwrap() = Some(res);
                show_longcap_result(&app4);
                crate::overlay::restore_main_windows(&app4);
            }
            Err(err) => {
                let message = err.clone();
                crate::overlay::restore_main_windows(&app4);
                tauri::async_runtime::spawn(async move {
                    use tauri_plugin_dialog::DialogExt;
                    let app5 = app4.clone();
                    let _ = tauri::async_runtime::spawn_blocking(move || {
                        app5.dialog()
                            .message(message)
                            .title("长截图失败")
                            .blocking_show();
                    })
                    .await;
                });
            }
        }
    });
    Ok(())
}

/// 请求停止正在进行的长截图（保留已拼接部分）。
#[tauri::command]
pub fn longcap_stop(state: tauri::State<crate::AppState>) {
    if let Some(flag) = state.longcap_running.lock().unwrap().as_ref() {
        flag.store(true, Ordering::SeqCst);
    }
}

/// 读取长截图结果。
#[tauri::command]
pub fn longcap_get_result(state: tauri::State<crate::AppState>) -> Option<LongcapResult> {
    state.longcap_result.lock().unwrap().clone()
}

/// 复制长截图到剪贴板。
#[tauri::command]
pub fn longcap_copy(state: tauri::State<crate::AppState>) -> Result<bool, String> {
    let result = state
        .longcap_result
        .lock()
        .unwrap()
        .clone()
        .ok_or("没有长截图结果")?;
    crate::set_clipboard_image(&state, &result.data_url)
}

/// 保存长截图为 PNG（弹出保存对话框）。
#[tauri::command]
pub async fn longcap_save(
    app: AppHandle,
    state: tauri::State<'_, crate::AppState>,
) -> Result<Option<String>, String> {
    use tauri_plugin_dialog::DialogExt;
    let result = state
        .longcap_result
        .lock()
        .unwrap()
        .clone()
        .ok_or("没有长截图结果")?;
    let ts = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
    let dir = crate::default_save_dir(&app);
    let file_name = format!("Xsnap-Long-{ts}.png");
    let mut builder = app
        .dialog()
        .file()
        .set_title("保存长截图")
        .set_file_name(&file_name)
        .add_filter("PNG 图片", &["png"]);
    if !dir.as_os_str().is_empty() {
        builder = builder.set_directory(dir);
    }
    let selected = tauri::async_runtime::spawn_blocking(move || builder.blocking_save_file())
        .await
        .ok()
        .flatten();
    let Some(file_path) = selected else {
        return Ok(None);
    };
    let path = file_path
        .into_path()
        .map_err(|err| format!("无效的保存路径: {err}"))?;
    let encoded = result
        .data_url
        .split_once(',')
        .map(|(_, payload)| payload)
        .unwrap_or(&result.data_url);
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(encoded.trim())
        .map_err(|err| format!("长截图数据解码失败: {err}"))?;
    std::fs::write(&path, bytes).map_err(|err| format!("写入文件失败: {err}"))?;
    Ok(Some(path.to_string_lossy().to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::imageops;

    /// 生成带横纹的测试图（每行颜色由 y 决定，便于精确匹配）。
    fn make_doc(width: u32, height: u32) -> RgbaImage {
        let mut img = RgbaImage::new(width, height);
        for y in 0..height {
            for x in 0..width {
                let r = ((y * 7 + x * 3) % 251) as u8;
                let g = ((y * 13) % 253) as u8;
                let b = ((y * 29 + 17) % 249) as u8;
                img.put_pixel(x, y, image::Rgba([r, g, b, 255]));
            }
        }
        img
    }

    fn crop_rows(doc: &RgbaImage, top: u32, h: u32) -> RgbaImage {
        imageops::crop_imm(doc, 0, top, doc.width(), h).to_image()
    }

    #[test]
    fn shift_detection_exact() {
        let doc = make_doc(120, 900);
        let prev = crop_rows(&doc, 0, 300);
        let new = crop_rows(&doc, 90, 300);
        let (shift, score) = find_scroll_shift(&prev, &new, 0.25).expect("应当找到位移");
        assert_eq!(shift, 90);
        assert!(score < 0.01);
    }

    #[test]
    fn shift_detection_small_and_large() {
        let doc = make_doc(80, 1200);
        for s in [17u32, 55, 140] {
            let prev = crop_rows(&doc, 0, 400);
            let new = crop_rows(&doc, s, 400);
            let (shift, _) = find_scroll_shift(&prev, &new, 0.25).expect("应当找到位移");
            assert_eq!(shift, s);
        }
    }

    #[test]
    fn shift_none_when_no_overlap_content() {
        let mut a = RgbaImage::new(60, 200);
        let mut b = RgbaImage::new(60, 200);
        for y in 0..200 {
            for x in 0..60 {
                a.put_pixel(x, y, image::Rgba([(y % 255) as u8, 0, 0, 255]));
                b.put_pixel(x, y, image::Rgba([0, (y % 255) as u8, 0, 255]));
            }
        }
        assert!(find_scroll_shift(&a, &b, 0.25).is_none());
    }

    #[test]
    fn append_rows_grows_image() {
        let doc = make_doc(50, 500);
        let acc = crop_rows(&doc, 0, 200);
        // 向下滚动 80 行：新帧从第 80 行开始，与 acc 的后 120 行重叠
        let frame = crop_rows(&doc, 80, 200);
        let merged = append_rows(&acc, &frame, 80);
        assert_eq!(merged.height(), 280);
        assert_eq!(merged.width(), 50);
        // 拼接后与原始长图 0..280 逐像素一致
        let expected = crop_rows(&doc, 0, 280);
        assert_eq!(merged.as_raw(), expected.as_raw());
    }

    #[test]
    fn frames_close_detects_change() {
        let doc = make_doc(60, 400);
        let a = crop_rows(&doc, 0, 100);
        let same = crop_rows(&doc, 0, 100);
        let moved = crop_rows(&doc, 7, 100);
        assert!(frames_close(&a, &same));
        assert!(!frames_close(&a, &moved));
    }

    /// 优化前的逐位移全量扫描实现，仅作为等价性参照。
    fn find_scroll_shift_reference(
        prev: &RgbaImage,
        new: &RgbaImage,
        min_overlap_ratio: f64,
    ) -> Option<(u32, f64)> {
        let w = prev.width();
        let h = prev.height();
        if w != new.width() || h != new.height() || h < 40 {
            return None;
        }
        let min_overlap = ((h as f64 * min_overlap_ratio).ceil() as u32).max(32);
        if h <= min_overlap + 2 {
            return None;
        }
        let max_shift = h - min_overlap;
        let probe: u32 = 20;
        let mut best: Option<(u32, f64)> = None;
        for s in 1..=max_shift {
            let overlap = h - s;
            let rows = probe.min(overlap).max(1);
            let mut total = 0.0;
            for k in 0..rows {
                let row = if rows <= 1 {
                    0
                } else {
                    (k as u64 * (overlap as u64 - 1) / (rows as u64 - 1)) as u32
                };
                total += row_mad(prev, row + s, new, row);
            }
            let score = total / rows as f64;
            let better = match best {
                None => true,
                Some((bs, bscore)) => score + 0.05 < bscore || (score <= bscore + 0.05 && s < bs),
            };
            if better {
                best = Some((s, score));
            }
        }
        match best {
            Some((s, score)) if score <= 2.5 => Some((s, score)),
            _ => None,
        }
    }

    // 简易伪随机（LCG），保证测试可复现、不引入 dev 依赖。 */
    struct Lcg(u64);
    impl Lcg {
        fn next(&mut self) -> u64 {
            self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            self.0 >> 16
        }
    }

    // 生成"文档"图：块状色块 + 噪点，模拟真实页面（行相关性弱、非周期）。 */
    fn make_noisy_doc(width: u32, height: u32, seed: u64) -> RgbaImage {
        let mut rng = Lcg(seed);
        let mut img = RgbaImage::new(width, height);
        let mut y = 0;
        while y < height {
            let block = 6 + (rng.next() % 20) as u32;
            let color = [rng.next() as u8, rng.next() as u8, rng.next() as u8, 255];
            for yy in y..(y + block).min(height) {
                for x in 0..width {
                    let noise = (rng.next() % 24) as u8;
                    img.put_pixel(
                        x,
                        yy,
                        image::Rgba([
                            color[0].saturating_add(noise),
                            color[1],
                            color[2],
                            255,
                        ]),
                    );
                }
            }
            y += block;
        }
        img
    }

    #[test]
    fn early_exit_matches_full_scan() {
        let doc = make_noisy_doc(140, 1400, 20261225);
        for shift in [1u32, 7, 33, 90, 180] {
            let prev = crop_rows(&doc, 0, 300);
            let new = crop_rows(&doc, shift, 300);
            assert_eq!(
                find_scroll_shift(&prev, &new, 0.25),
                find_scroll_shift_reference(&prev, &new, 0.25),
                "shift={shift} 结果应与全量扫描一致"
            );
        }
        // 无重叠内容的负例同样应一致（都返回 None）
        let a = make_noisy_doc(120, 260, 7);
        let b = make_noisy_doc(120, 260, 99);
        assert_eq!(
            find_scroll_shift(&a, &b, 0.25),
            find_scroll_shift_reference(&a, &b, 0.25)
        );
        // 相同帧（shift=0 场景）应一致
        assert_eq!(
            find_scroll_shift(&a, &a, 0.25),
            find_scroll_shift_reference(&a, &a, 0.25)
        );
    }
}
