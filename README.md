# Xsnap

跨平台截图工具：**框选标注 · 滚动长截图 · 区域录屏 · 智能选区 · OCR 文字提取 · 快捷翻译 · 贴图置顶**，基于 **Rust + Tauri 2** 构建，开源免费（MIT）。

官网：<https://xsnap.fibona.cn> · 下载：<https://github.com/HunterXing/Xsnap/releases/latest>

![Xsnap 截图](docs/screenshots/overlay.png)

## 功能特性

- **区域截图**：默认快捷键 `Ctrl/Cmd + Shift + X`（设置页可自定义：点击快捷键框后直接按下新组合键，注册失败会自动回滚旧键），支持多显示器、HiDPI（截图时只覆盖鼠标所在的那块屏幕）、后台预热并复用覆盖层窗口，连续唤起通常约 0.2–0.35 秒。
- **延迟截图**：设置页可选 0 / 3 / 5 秒延迟 —— 按下快捷键后先展开菜单或摆好窗口，到点自动隐藏主窗口并抓屏。
- **智能选区**：鼠标悬停自动识别窗口 / 弹窗 / 控件边界，`Tab` 切换候选，拖动自由框选。
- **标注工具**：矩形、椭圆、直线、箭头、画笔、马赛克、文字、序号；支持撤销 / 重做、颜色与粗细、文字字号。快捷键 `R/O/L/A/P/M/T/N` 切换工具、`1–6` 选色、`Delete` 删除选中标注；按住 `Shift` 约束正方形 / 正圆，直线与箭头吸附 45°。
- **操作快捷键**：`Enter` 或 `Ctrl/Cmd+C` 复制，`Ctrl/Cmd+S` 保存；`Esc` 或右键取消本次截图（即使焦点在 OCR / 翻译结果文本框中也生效，中文输入法组合期间除外）。
- **滚动长截图**：选区工具栏「长截图」(C) —— 自动向下滚动并逐帧拼接成长图，到底自动停止；每帧只捕获选区像素、原地追加拼接缓冲区；可手动停止，完成后可复制或保存 PNG。
- **区域录屏**：选区工具栏「录屏」(V) —— 框选区域开始录制（每帧只捕获选区），悬浮控制条计时并可随时停止；有 ffmpeg 时输出 MP4（H.264），没有则退化为 GIF；关闭控制栏会安全停止并保存已录内容。
- **OCR 文字提取**：macOS 使用系统 Vision 框架，Windows 优先使用系统内置 OCR（Windows.Media.Ocr，离线、通常无需安装），Linux 使用 tesseract；Windows 缺少对应 OCR 语言包时会回退 tesseract 并给出明确提示；自动模式会兼顾中英文引擎，避免英文系统下漏识中文。
- **快捷翻译**：选区 OCR 后按规则翻译（必应免费源开箱即用；支持有道智云 AppKey/AppSecret）；翻译会话在 OCR 期间并行预热并在不同截图间复用，同一选区重复翻译会复用已识别的文字。
- **贴图置顶**：把选区钉在桌面最上层，可拖动、滚轮缩放（25%–400%）、`Ctrl/Cmd+C` 复制，按 `Esc` 关闭。
- **复制 / 保存**：复制到剪贴板或保存为 PNG（可配置默认保存目录）。
- **设置页**：快捷键（可自定义）、截图延迟（0 / 3 / 5 秒）、开机自启、保存目录、OCR 语言、翻译源与规则、自动更新。
- **赞赏页**：支付宝 / 微信收款码（用户自愿打赏）。
- **系统托盘**：左键打开设置，右键菜单提供截图 / 设置 / 赞赏 / 检查更新 / 退出。
- **自动更新**：签名校验 + GitHub Releases 更新源。

## 下载

| 平台 | 架构 | 文件 |
| --- | --- | --- |
| Windows | x64 | [Xsnap-Windows-x64.exe](https://github.com/HunterXing/Xsnap/releases/latest/download/Xsnap-Windows-x64.exe) |
| Windows | arm64 | 暂未提供（后续版本补齐） |
| macOS | arm64 | [Xsnap-macOS-arm64.dmg](https://github.com/HunterXing/Xsnap/releases/latest/download/Xsnap-macOS-arm64.dmg) |
| macOS | x64 | [Xsnap-macOS-x64.dmg](https://github.com/HunterXing/Xsnap/releases/latest/download/Xsnap-macOS-x64.dmg) |
| Linux | x64 | [Xsnap-Linux-x64.AppImage](https://github.com/HunterXing/Xsnap/releases/latest/download/Xsnap-Linux-x64.AppImage) / [.deb](https://github.com/HunterXing/Xsnap/releases/latest/download/Xsnap-Linux-x64.deb) |
| Linux | arm64 | 暂未提供（后续版本补齐） |

> **macOS 首次打开提示「无法打开 / 无法验证开发者」**：Xsnap 未做 Apple 开发者公证，下载的 App 会带上系统隔离属性（quarantine），Gatekeeper 会直接拦截。右键点 App → 打开；若仍被拦，在终端执行 `xattr -dr com.apple.quarantine /Applications/Xsnap.app` 后再打开（仅首次需要）。
> macOS 首次截图需在「系统设置 → 隐私与安全性 → 屏幕录制」中授权 Xsnap；使用滚动长截图需另外在「辅助功能」中授权（用于模拟滚轮）。录屏优先调用系统 `ffmpeg`（含 libx264）输出 MP4，没有则自动输出 GIF。
> Linux 下 OCR 需要安装 `tesseract-ocr`（中文语言包 `tesseract-ocr-chi-sim`）。Wayland 会话下抓屏与长截图的滚轮模拟可能受限：设置页会显示提示，抓屏失败时也会弹出说明并建议改用 X11 会话。
> 抓屏失败时（如 macOS 未授权屏幕录制）会弹窗给出对应平台的排查步骤；全局快捷键被其他程序占用、注册失败时同样会弹窗提示。
> Windows 下 OCR / 翻译开箱即用（使用系统内置 OCR；若系统未安装中文 OCR 语言包，请在「设置 → 时间和语言 → 语言和区域」中添加中文并安装“光学字符识别”可选功能，或安装 tesseract 作为回退）。录屏优先调用本机 `ffmpeg` 输出 MP4，没有则自动退化为 GIF。
> Windows 高 DPI（125% / 150% / 200%）、多显示器及混合 DPI 下，覆盖层、贴图、控制栏、长截图与录屏均已按物理像素/显示 ID 对齐；覆盖层未取得焦点或页面无响应时，按 `Esc` 也会由后台兜底退出，`Alt+F4` 会结束本次截图并恢复设置窗口。

## 从源码构建

依赖：Rust（stable）、Node.js ≥ 18。

```bash
# 1. 生成覆盖层脚本（TypeScript → JS）
npm install
npm run build:overlay

# 2. 构建当前平台安装包
npm run tauri build
# 或直接用 cargo
cargo install tauri-cli --version "^2"
cd src-tauri && cargo tauri build
```

Linux 构建依赖（Debian/Ubuntu）：

```bash
sudo apt install libwebkit2gtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev \
  librsvg2-dev patchelf libxdo-dev libpipewire-0.3-dev libgbm-dev libclang-dev
```

产物位于 `src-tauri/target/release/bundle/`。

### 自动更新签名

发布新版本时需要签名密钥（不入库）：

```bash
npm run tauri signer generate -- -w ~/.tauri/xsnap.key
export TAURI_SIGNING_PRIVATE_KEY="$(cat ~/.tauri/xsnap.key)"
export TAURI_SIGNING_PRIVATE_KEY_PASSWORD="<password>"
npm run tauri build
```

构建完成后更新 `latest.json` 并上传到 GitHub Release。

## 项目结构

```
xsnap/
├── src/renderer/          # 前端页面（overlay 覆盖层 / settings 设置 / donate 赞赏 / pin 贴图 / longcap 长截图结果 / bar 悬浮控制条）
│   ├── overlay.ts         # 覆盖层主逻辑（框选、标注、OCR、翻译、贴图）
│   ├── longcap.html       # 滚动长截图结果页（复制 / 保存 PNG）
│   ├── ztools-bridge.js   # window.ztools 兼容层（Tauri invoke）
│   ├── xsnap-bridge.js    # 设置页 API 桥接
│   └── translate-core.js  # 翻译核心（必应 / 有道）
├── src-tauri/             # Rust 后端（Tauri 2）
│   ├── src/overlay.rs     # 屏幕捕获、覆盖层窗口生命周期
│   ├── src/longcap.rs     # 滚动长截图（自动滚动 + 重叠帧拼接）
│   ├── src/record.rs      # 区域录屏（ffmpeg → MP4 / 无 ffmpeg 退化 GIF）
│   ├── src/ocr.rs         # OCR（macOS Vision / Windows 内置 OCR / tesseract）
│   ├── src/windows.rs     # 设置 / 赞赏 / 贴图窗口、系统托盘
│   ├── src/settings.rs    # 设置与键值存储
│   └── src/lib.rs         # 命令注册、剪贴板、对话框、更新、单实例
├── resources/             # 图标、托盘图标、macOS OCR 助手、赞赏收款码
├── build/                 # 应用图标源文件
└── scripts/build-overlay.mjs
```

## 说明

- 设置文件位于系统应用配置目录（Linux: `~/.config/cn.fibona.xsnap/`，macOS: `~/Library/Application Support/cn.fibona.xsnap/`，Windows: `%APPDATA%\cn.fibona.xsnap\`）。
- 赞赏页收款码图片在 `resources/donate/alipay.png`、`resources/donate/wechat.png`（当前为作者真实支付宝 / 微信收款码；自行构建时替换为自己的图片重新构建即可）。
- 翻译功能中「必应免费」来源为非官方公开接口，可能受网络或服务改版影响；可切换为有道智云官方 API。

## 许可

[MIT](LICENSE) © 2026 HunterXing
