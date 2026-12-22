//! 区域录屏：定时截取选区画面，优先用 ffmpeg 编码为 MP4（H.264），
//! 没有可用 ffmpeg 时退化为 GIF。

use crate::overlay::{collect_displays, finish_session_inner};
use crate::windows::{
    monitor_for_display, resolve_display_index, show_capture_bar, BarState, DisplayHint,
};
use image::{imageops, RgbaImage};
use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager};
use xcap::Monitor;

/// 录制帧间隔（约 12 fps）。
const FRAME_INTERVAL: Duration = Duration::from_millis(83);

/// 启动外部工具；Windows 上禁止分配控制台窗口，避免 GUI 程序闪黑窗并抢夺焦点。
fn tool_command(program: &str) -> Command {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let mut command = Command::new(program);
        command.creation_flags(CREATE_NO_WINDOW);
        command
    }
    #[cfg(not(target_os = "windows"))]
    {
        Command::new(program)
    }
}

/// 截取 ffmpeg stderr 的前 400 字符用于错误提示。
fn ffmpeg_detail(stderr_text: &str) -> String {
    let trimmed = stderr_text.trim();
    if trimmed.is_empty() {
        String::new()
    } else {
        format!("：{}", trimmed.chars().take(400).collect::<String>())
    }
}

/// 正在进行的录制句柄。
pub struct RecordingHandle {
    pub stop: Arc<AtomicBool>,
}

/// 截取选区（逻辑 DIP）在监视器物理画面中的对应区域。
fn capture_crop(
    monitor: &Monitor,
    display: &crate::overlay::SessionDisplay,
    bounds: &crate::Bounds,
) -> Result<RgbaImage, String> {
    let img = monitor
        .capture_image()
        .map_err(|err| format!("截屏失败: {err}"))?;
    let rx = img.width() as f64 / display.width.max(1) as f64;
    let ry = img.height() as f64 / display.height.max(1) as f64;
    let x = (((bounds.x - display.x) as f64) * rx).round().max(0.0) as u32;
    let y = (((bounds.y - display.y) as f64) * ry).round().max(0.0) as u32;
    let w = ((bounds.width as f64) * rx).round().max(1.0) as u32;
    let h = ((bounds.height as f64) * ry).round().max(1.0) as u32;
    let x = x.min(img.width().saturating_sub(1));
    let y = y.min(img.height().saturating_sub(1));
    let w = w.min(img.width() - x).max(1);
    let h = h.min(img.height() - y).max(1);
    Ok(imageops::crop_imm(&img, x, y, w, h).to_image())
}

/// 把一帧裁剪到指定的偶数宽高（H.264 yuv420p 要求宽高为偶数）。
fn fit_dims(frame: &RgbaImage, w: u32, h: u32) -> RgbaImage {
    if frame.width() == w && frame.height() == h {
        return frame.clone();
    }
    imageops::crop_imm(frame, 0, 0, w.min(frame.width()), h.min(frame.height())).to_image()
}

/// 检查本机 ffmpeg 是否可用且带 libx264 编码器（结果缓存）。
fn ffmpeg_h264_available() -> bool {
    static CACHE: OnceLock<bool> = OnceLock::new();
    *CACHE.get_or_init(|| {
        let program = std::env::var("XSNAP_FFMPEG").unwrap_or_else(|_| "ffmpeg".to_string());
        match tool_command(&program)
            .args(["-hide_banner", "-encoders"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .output()
        {
            Ok(out) => String::from_utf8_lossy(&out.stdout).contains("libx264"),
            Err(_) => false,
        }
    })
}

/// 执行录制（阻塞），返回输出文件路径。
fn run_recording(
    app: &AppHandle,
    bounds: crate::Bounds,
    stop: Arc<AtomicBool>,
    hint: DisplayHint,
) -> Result<String, String> {
    let displays = collect_displays();
    if displays.is_empty() {
        return Err("未检测到可用显示器".into());
    }
    let idx = resolve_display_index(&displays, &bounds, &hint);
    let display = displays[idx].clone();
    let monitors = Monitor::all().map_err(|err| format!("枚举显示器失败: {err}"))?;
    let monitor = monitor_for_display(&monitors, &display, idx).ok_or("显示器索引越界")?;

    let first = capture_crop(monitor, &display, &bounds)?;
    // H.264 yuv420p 需要偶数宽高。
    let w = (first.width() & !1).max(2);
    let h = (first.height() & !1).max(2);

    let dir = crate::default_save_dir(app);
    let _ = std::fs::create_dir_all(&dir);
    let ts = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();

    if ffmpeg_h264_available() {
        let path = dir.join(format!("Xsnap-Record-{ts}.mp4"));
        let program = std::env::var("XSNAP_FFMPEG").unwrap_or_else(|_| "ffmpeg".to_string());
        let mut child = tool_command(&program)
            .args([
                "-y",
                "-loglevel",
                "error",
                "-f",
                "rawvideo",
                "-pix_fmt",
                "rgba",
                "-s",
                &format!("{w}x{h}"),
                "-r",
                "12",
                "-i",
                "-",
                "-an",
                "-c:v",
                "libx264",
                "-preset",
                "veryfast",
                "-crf",
                "22",
                "-pix_fmt",
                "yuv420p",
                "-movflags",
                "+faststart",
            ])
            .arg(path.to_string_lossy().to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|err| format!("启动 ffmpeg 失败: {err}"))?;
        let mut stdin = child.stdin.take().ok_or("无法写入 ffmpeg 标准输入")?;
        // 后台线程持续读取 stderr：既避免管道写满阻塞 ffmpeg，也用于失败时报错。
        let stderr_pipe = child.stderr.take();
        let stderr_reader = std::thread::spawn(move || -> String {
            let mut buf = Vec::new();
            if let Some(mut pipe) = stderr_pipe {
                let mut chunk = [0u8; 4096];
                loop {
                    match pipe.read(&mut chunk) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            if buf.len() < 16 * 1024 {
                                let take = n.min(16 * 1024 - buf.len());
                                buf.extend_from_slice(&chunk[..take]);
                            }
                        }
                    }
                }
            }
            String::from_utf8_lossy(&buf).trim().to_string()
        });

        // 先写首帧（已捕获）。
        {
            let frame = fit_dims(&first, w, h);
            stdin
                .write_all(frame.as_raw())
                .map_err(|err| format!("写入视频帧失败: {err}"))?;
        }
        let mut write_err: Option<String> = None;
        loop {
            if stop.load(Ordering::SeqCst) {
                break;
            }
            let t0 = Instant::now();
            let frame = match capture_crop(monitor, &display, &bounds) {
                Ok(frame) => fit_dims(&frame, w, h),
                Err(err) => {
                    eprintln!("[xsnap] 录制抓帧失败: {err}");
                    // 抓屏持续失败时避免空转占满 CPU。
                    std::thread::sleep(FRAME_INTERVAL);
                    continue;
                }
            };
            if let Err(err) = stdin.write_all(frame.as_raw()) {
                write_err = Some(format!("写入视频帧失败: {err}"));
                break;
            }
            let elapsed = t0.elapsed();
            if elapsed < FRAME_INTERVAL {
                std::thread::sleep(FRAME_INTERVAL - elapsed);
            }
        }
        drop(stdin);
        let status = child.wait().map_err(|err| err.to_string())?;
        let stderr_text = stderr_reader.join().unwrap_or_default();
        let detail = ffmpeg_detail(&stderr_text);
        if let Some(err) = write_err {
            return Err(format!("{err}{detail}"));
        }
        if !status.success() {
            return Err(format!("ffmpeg 退出异常（{:?}）{detail}", status.code()));
        }
        Ok(path.to_string_lossy().to_string())
    } else {
        // 退化路径：GIF（纯 Rust 编码，无需外部依赖）。
        let path = dir.join(format!("Xsnap-Record-{ts}.gif"));
        let file = std::fs::File::create(&path).map_err(|err| format!("创建文件失败: {err}"))?;
        let mut writer = std::io::BufWriter::new(file);
        let mut encoder = gif::Encoder::new(&mut writer, w as u16, h as u16, &[])
            .map_err(|err| format!("初始化 GIF 编码器失败: {err}"))?;

        let write_gif_frame = |encoder: &mut gif::Encoder<&mut std::io::BufWriter<std::fs::File>>,
                               frame: &RgbaImage|
         -> Result<(), String> {
            let mut rgba = frame.clone().into_raw();
            let mut gframe =
                gif::Frame::from_rgba_speed(w as u16, h as u16, &mut rgba, 10);
            gframe.delay = 8;
            encoder
                .write_frame(&gframe)
                .map_err(|err| format!("GIF 帧写入失败: {err}"))
        };

        write_gif_frame(&mut encoder, &fit_dims(&first, w, h))?;
        loop {
            if stop.load(Ordering::SeqCst) {
                break;
            }
            let t0 = Instant::now();
            let frame = match capture_crop(monitor, &display, &bounds) {
                Ok(frame) => fit_dims(&frame, w, h),
                Err(err) => {
                    eprintln!("[xsnap] 录制抓帧失败: {err}");
                    std::thread::sleep(FRAME_INTERVAL);
                    continue;
                }
            };
            write_gif_frame(&mut encoder, &frame)?;
            let elapsed = t0.elapsed();
            if elapsed < FRAME_INTERVAL {
                std::thread::sleep(FRAME_INTERVAL - elapsed);
            }
        }
        drop(encoder);
        let _ = writer.flush();
        Ok(path.to_string_lossy().to_string())
    }
}

/// 启动区域录屏（由覆盖层在选区确定后调用）。
#[tauri::command]
pub fn record_start(
    app: AppHandle,
    window: tauri::WebviewWindow,
    bounds: crate::Bounds,
) -> Result<(), String> {
    let hint = DisplayHint::from_window(&app, &window);
    let state = app.state::<crate::AppState>();
    {
        let mut guard = state.recording.lock().unwrap();
        if guard.is_some() {
            return Err("已在录屏中".into());
        }
        *guard = Some(RecordingHandle {
            stop: Arc::new(AtomicBool::new(false)),
        });
    }
    let stop = state
        .recording
        .lock()
        .unwrap()
        .as_ref()
        .unwrap()
        .stop
        .clone();
    {
        let mut bar = state.bar.lock().unwrap();
        *bar = BarState {
            mode: "record".into(),
            started_at_ms: crate::now_ms(),
            ..Default::default()
        };
    }

    let app2 = app.clone();
    tauri::async_runtime::spawn(async move {
        finish_session_inner(&app2);
        let _ = tauri::async_runtime::spawn_blocking(|| {
            std::thread::sleep(Duration::from_millis(320));
        })
        .await;
        let _ = show_capture_bar(&app2, &bounds, 300.0, &hint);

        let app3 = app2.clone();
        let result = match tauri::async_runtime::spawn_blocking(move || {
            run_recording(&app3, bounds, stop, hint)
        })
        .await
        {
            Ok(value) => value,
            Err(err) => Err(format!("录屏任务异常: {err}")),
        };

        let state = app2.state::<crate::AppState>();
        *state.recording.lock().unwrap() = None;
        let payload = match result {
            Ok(path) => serde_json::json!({ "kind": "record", "path": path, "error": null }),
            Err(err) => serde_json::json!({ "kind": "record", "path": null, "error": err }),
        };
        state.bar.lock().unwrap().done = Some(payload.clone());
        let _ = app2.emit("xsnap:capture-bar-done", payload);
        crate::overlay::restore_main_windows(&app2);
    });
    Ok(())
}

/// 请求停止录屏（编码收尾后会在控制栏显示结果）。
#[tauri::command]
pub fn record_stop(state: tauri::State<crate::AppState>) {
    if let Some(handle) = state.recording.lock().unwrap().as_ref() {
        handle.stop.store(true, Ordering::SeqCst);
    }
}
