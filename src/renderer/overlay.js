/* 由 scripts/build-overlay.mjs 从 src/renderer/overlay.ts 生成，请勿直接编辑。 */
/**
 * 截图覆盖层：由截图插件自行加载的页面脚本。
 * 通过 window.ztools 公共插件 API 完成截屏、保存、OCR、贴图与退出插件。
 */
const ztools = window.ztools;
// 翻译核心由 translate-core.js 提供（设置读写、语言规则与必应/有道调用）。
const translateCore = window.ScreenshotTranslate;
/** 文字标注统一字体族（画布与命中测量共用）。 */
const TEXT_FONT_FAMILY = '-apple-system, BlinkMacSystemFont, "PingFang SC", "Microsoft YaHei", sans-serif';
/** 文字标注允许的最小字号（DIP）。 */
const MIN_FONT_SIZE = 10;
/** 文字标注允许的最大字号（DIP）。 */
const MAX_FONT_SIZE = 72;
/** 每次点击字号按钮的调整步进（DIP）。 */
const FONT_SIZE_STEP = 2;
/** 新建文字标注的默认字号（DIP）。 */
const DEFAULT_FONT_SIZE = 16;
/** 序号圆点半径（DIP）。 */
const NUMBER_BADGE_RADIUS = 11;
/** 序号后随标注文字字号（DIP）。 */
const NUMBER_LABEL_FONT_SIZE = 14;
/** 序号圆点与后随文字的间距（DIP）。 */
const NUMBER_LABEL_GAP = 5;
/**
 * 生成文字标注的画布字体字符串。
 * @param fontSize 字号（DIP）。
 * @param weight 字重；默认 600。
 * @returns CSS font 简写字符串。
 */
function textFont(fontSize, weight = 600) {
    return `${weight} ${fontSize}px ${TEXT_FONT_FAMILY}`;
}
/** 根据 id 获取 DOM 元素并断言类型。 */
function el(id) {
    const node = document.getElementById(id);
    if (!node)
        throw new Error(`缺少截图界面元素: ${id}`);
    return node;
}
/** 加载图片元素。 */
function loadImage(src) {
    return new Promise((resolve, reject) => {
        const image = new Image();
        image.onload = () => resolve(image);
        image.onerror = () => reject(new Error('截图图片解码失败'));
        image.src = src;
    });
}
/**
 * 轮询加载入口脚本预捕获的临时截图，文件尚未写完或解码失败时短暂重试。
 * @param url 临时截图的 file URL。
 * @param timeoutMs 最长等待毫秒数。
 * @returns 解码后的图片；超时仍失败时返回 null。
 */
async function waitForImageFile(url, timeoutMs) {
    const start = performance.now();
    while (performance.now() - start < timeoutMs) {
        try {
            return await loadImage(url);
        }
        catch {
            await delay(12);
        }
    }
    return null;
}
/** 数值限制在 [min, max]。 */
function clamp(value, min, max) {
    return Math.min(Math.max(value, min), max);
}
/** 归一化两点构成的矩形。 */
function normalizeRect(a, b) {
    return {
        x: Math.min(a.x, b.x),
        y: Math.min(a.y, b.y),
        width: Math.abs(a.x - b.x),
        height: Math.abs(a.y - b.y)
    };
}
/** 默认截图文件名。 */
function buildScreenshotFileName() {
    const now = new Date();
    const pad = (n) => String(n).padStart(2, '0');
    return `Xsnap-${now.getFullYear()}${pad(now.getMonth() + 1)}${pad(now.getDate())}-${pad(now.getHours())}${pad(now.getMinutes())}${pad(now.getSeconds())}.png`;
}
/** 延时等待指定毫秒。 */
function delay(ms) {
    return new Promise((resolve) => setTimeout(resolve, ms));
}
/**
 * 从任意异常值提取可读的错误信息。
 * Tauri invoke 失败时 reject 的是字符串（不是 Error 实例），Windows 上尤其常见；
 * 只判断 instanceof Error 会丢掉真实原因（如“未安装 tesseract”），只剩笼统的失败提示。
 * @param error 捕获到的异常值。
 * @param fallback 无法提取时的兜底文案。
 * @returns 可直接展示给用户的错误信息。
 */
function describeError(error, fallback) {
    if (typeof error === 'string' && error.trim())
        return error.trim();
    if (error && typeof error === 'object') {
        const message = error.message;
        if (typeof message === 'string' && message.trim())
            return message.trim();
    }
    return fallback;
}
/**
 * 读取 Rust 侧预捕获的指定显示器冻结画面（覆盖层与显示器一一对应）。
 * @param display 目标显示器。
 * @returns 截图数据与原生像素缩放比。
 * @throws 无法获取预捕获画面时抛出错误。
 */
async function captureDisplay(display) {
    const imageDataURL = await ztools.getCaptureImage(String(display.id));
    if (!imageDataURL) {
        throw new Error('无法获取屏幕画面：请确认桌面会话可捕获屏幕（macOS 需授予屏幕录制权限）');
    }
    return {
        id: String(display.id),
        width: display.bounds.width,
        height: display.bounds.height,
        imageDataURL,
        scale: Math.max(1, Number(display.scaleFactor) || 1)
    };
}
/**
 * 解析当前覆盖层窗口对应的显示器索引（Rust 以 overlay-<index> 作为窗口 label）。
 * @returns 显示器索引；无法解析时返回 -1。
 */
function resolveOverlayIndex() {
    try {
        const label = String(window.__TAURI__?.window?.getCurrentWindow?.()?.label || '');
        const match = /^overlay-(\d+)$/.exec(label);
        if (match)
            return Number(match[1]);
    }
    catch {
        /* 忽略 */
    }
    const query = new URLSearchParams(location.search).get('displayId');
    if (query && /^\d+$/.test(query))
        return Number(query);
    return -1;
}
/**
 * 选区模式：读取预捕获画面并初始化画布与所有交互。
 * 覆盖层窗口与单个显示器等大，坐标均为该显示器本地 DIP 坐标。
 * @returns 无返回值；首帧准备完成后设置 window.__ztScreenshotReady。
 */
async function setupSelectMode() {
    // 本地存储就绪（db_get_all）与显示器查询相互独立，并行等待以少一次串行 IPC 往返。
    const readyPromise = ztools.ready
        ? Promise.resolve(ztools.ready).catch(() => undefined)
        : Promise.resolve(undefined);
    const [, displaysRaw] = await Promise.all([readyPromise, ztools.getAllDisplays()]);
    const allDisplays = displaysRaw || [];
    if (allDisplays.length === 0)
        throw new Error('未检测到可用显示器');
    // Rust 以 overlay-<index> 作为窗口 label 指定目标显示器；缺失时回退主显示器。
    const overlayIndex = resolveOverlayIndex();
    let display = overlayIndex >= 0 && allDisplays[overlayIndex] ? allDisplays[overlayIndex] : null;
    if (!display)
        display = allDisplays.find((d) => d.primary) || allDisplays[0];
    const bounds = {
        x: display.bounds.x,
        y: display.bounds.y,
        width: display.bounds.width,
        height: display.bounds.height
    };
    // Rust 侧已在覆盖层打开前完成全屏预捕获，直接读取内存中的画面。
    const log = (message) => {
        try {
            // 带上页面内相对耗时（导航开始起算），便于定位唤起延迟落在哪一段。
            ;
            window.__xsnapLog?.(`[+${Math.round(performance.now())}ms] ${message}`);
        }
        catch {
            /* 忽略 */
        }
    };
    log(`setup select: display=${display.id} idx=${overlayIndex} displays=${allDisplays.length}`);
    const captured = await captureDisplay(display);
    log(`captured data url length=${captured.imageDataURL.length}`);
    const image = await loadImage(captured.imageDataURL);
    log(`image loaded ${image.naturalWidth}x${image.naturalHeight}`);
    const originX = bounds.x;
    const originY = bounds.y;
    const unionWidth = bounds.width;
    const unionHeight = bounds.height;
    const root = el('root');
    root.style.width = `${unionWidth}px`;
    root.style.height = `${unionHeight}px`;
    // 主画布由 GPU 加速渲染；整屏始终覆盖不透明底图，声明 alpha:false 可省去合成时的透明混合。
    // 仅马赛克采样用的临时画布使用 willReadFrequently。
    const canvas = el('canvas');
    const rawCtx = canvas.getContext('2d', { alpha: false });
    if (!rawCtx)
        throw new Error('无法创建截图画布上下文');
    const ctx = rawCtx;
    const displayLayers = [
        {
            display: {
                id: String(display.id),
                left: 0,
                top: 0,
                width: unionWidth,
                height: unionHeight,
                imageDataURL: ''
            },
            image,
            // 用图片实际像素宽度 / 显示器 DIP 宽度得到原生像素比（Retina 为 2，外接 1x 为 1）。
            scale: Math.max(1, image.naturalWidth / Math.max(1, unionWidth)),
            imageData: null
        }
    ];
    const scale = Math.max(1, displayLayers[0].scale);
    const fullCanvas = document.createElement('canvas');
    fullCanvas.width = Math.max(1, Math.round(unionWidth * scale));
    fullCanvas.height = Math.max(1, Math.round(unionHeight * scale));
    const fullCtx = fullCanvas.getContext('2d', { alpha: false });
    if (!fullCtx)
        throw new Error('无法创建截图底图画布');
    fullCtx.drawImage(displayLayers[0].image, 0, 0, fullCanvas.width, fullCanvas.height);
    // 预渲染暗化底图：每帧只需一次全屏 drawImage，无需重复整屏 drawImage + fillRect。
    const dimCanvas = document.createElement('canvas');
    dimCanvas.width = fullCanvas.width;
    dimCanvas.height = fullCanvas.height;
    const dimCtx = dimCanvas.getContext('2d', { alpha: false });
    if (!dimCtx)
        throw new Error('无法创建截图遮罩画布');
    dimCtx.drawImage(fullCanvas, 0, 0);
    dimCtx.fillStyle = 'rgba(0, 0, 0, 0.52)';
    dimCtx.fillRect(0, 0, dimCanvas.width, dimCanvas.height);
    canvas.width = fullCanvas.width;
    canvas.height = fullCanvas.height;
    canvas.style.width = `${unionWidth}px`;
    canvas.style.height = `${unionHeight}px`;
    // 交互状态
    let selection = null;
    let annotations = [];
    let undoStack = [];
    let redoStack = [];
    let activeTool = null;
    let selectedAnnotation = null;
    let currentColor = '#ff453a';
    let currentWidth = 4;
    let currentFontSize = DEFAULT_FONT_SIZE;
    let editingTextAnnotation = null;
    let editingIsNew = false;
    let editingOriginal = null;
    let editingBaseSnapshot = null;
    let dragAnnotation = null;
    let dragAnnotationOriginal = null;
    let dragAnnotationStartLocal = null;
    let dragAnnotationMoved = false;
    let pendingAnnotationUndo = null;
    /** 最近一次指针悬浮/按下的屏幕坐标，用于随时恢复正确的光标。 */
    let lastHoverPoint = null;
    /** 输入框打开时点击画布仅提交并消费本次点击，同时抑制随之而来的 dblclick 新建文字。 */
    let suppressDblclick = false;
    let measureContext = null;
    let ratioLocked = false;
    let mode = 'idle';
    let dragStart = null;
    let lastPointer = null;
    let dragOriginal = null;
    let moveOffset = null;
    let resizeHandle = null;
    let currentAnnotation = null;
    let drawStartLocal = null;
    let ocrLoading = false;
    let translateLoading = false;
    let toastTimer = null;
    // 智能选区（鼠标 hover 自动识别窗口/弹窗/控件）
    let panelDetector = null;
    let hoverCandidates = [];
    let hoverCandidateIndex = 0;
    let hoverRect = null;
    let hoverDetectorKey = '';
    let pendingHoverRect = null;
    let hintTextKey = '';
    let baseCropCanvas = null;
    let baseCropKey = '';
    let baseCropScale = 1;
    /** 当前选区底图的 PNG data URL 缓存（选区未变化时复用，避免 OCR/翻译重复编码）。 */
    let baseCropDataUrl = '';
    let baseCropDataUrlKey = '';
    /** 最近一次成功 OCR 的结果缓存，同一选区再次识别/翻译时直接复用。 */
    let ocrCacheKey = '';
    let ocrCacheText = '';
    let rafId = null;
    /** 覆盖层心跳定时器（结束截图后停止，隐藏复用页面不再产生后台 IPC）。 */
    let heartbeatTimer = null;
    /** 最近一次写入画布的鼠标光标，避免 pointermove 高频重复写样式。 */
    let lastCanvasCursor = '';
    let toolbarMetricsKey = '';
    let toolbarMetrics = { width: 0, height: 0 };
    let paletteMetricsKey = '';
    let paletteMetrics = { width: 0, height: 0 };
    const hint = el('hint');
    const sizeBadge = el('size-badge');
    const sizeText = el('size-text');
    const lockBtn = el('lock-btn');
    const lockShackle = el('lock-shackle');
    const toolbar = el('toolbar');
    const palette = el('palette');
    const widthRow = el('width-row');
    const fontRow = el('font-row');
    const fontSizeValue = el('font-size-value');
    const fontDec = el('font-dec');
    const fontInc = el('font-inc');
    const ocrPanel = el('ocr-panel');
    const ocrText = el('ocr-text');
    const ocrStatus = el('ocr-status');
    const ocrCopy = el('ocr-copy');
    const translatePanel = el('translate-panel');
    const translateSource = el('translate-source');
    const translateText = el('translate-text');
    const translateStatus = el('translate-status');
    const translateCopy = el('translate-copy');
    const translateRoute = el('translate-route');
    const textInput = el('text-input');
    const toast = el('toast');
    // 每帧渲染会反复访问的按钮/标签引用一次性缓存，避免 updateChrome 每帧查询 DOM。
    const toolbarButtons = Array.from(toolbar.querySelectorAll('[data-tool]'));
    const colorDots = Array.from(palette.querySelectorAll('.color-dot'));
    const widthButtons = Array.from(palette.querySelectorAll('.width-btn[data-width]'));
    const undoBtn = el('btn-undo');
    const redoBtn = el('btn-redo');
    const ocrBtn = el('btn-ocr');
    const ocrLabel = ocrBtn.querySelector('span');
    const translateBtn = el('btn-translate');
    const translateLabel = translateBtn.querySelector('span');
    const SHAPE_TYPES = [
        'rect',
        'ellipse',
        'line',
        'arrow',
        'pen',
        'mosaic',
        'text',
        'number'
    ];
    /** 工具快捷键（与工具栏 tooltip 中的字母一致）。 */
    const TOOL_SHORTCUTS = {
        r: 'rect',
        o: 'ellipse',
        l: 'line',
        a: 'arrow',
        p: 'pen',
        m: 'mosaic',
        t: 'text',
        n: 'number'
    };
    /** 色板中 6 个色点的键盘序号（1–6）。 */
    const COLOR_COUNT = 6;
    const HANDLE_ORDER = ['nw', 'n', 'ne', 'e', 'se', 's', 'sw', 'w'];
    const HANDLE_SIZE = 8;
    /** 显示短时提示。 */
    function showToast(message) {
        toast.textContent = message;
        toast.classList.remove('hidden');
        if (toastTimer)
            clearTimeout(toastTimer);
        toastTimer = setTimeout(() => {
            toast.classList.add('hidden');
            toastTimer = null;
        }, 1800);
    }
    /**
     * 计算选区覆盖显示器中的最大原生像素比（DIP → 输出像素）。
     * @param rect 选区（联合桌面 DIP 坐标）。
     * @returns 输出像素缩放比；选区未覆盖任何显示器时回退全局预览倍率。
     */
    function selectionScaleFor(rect) {
        let result = 0;
        for (const layer of displayLayers) {
            const display = layer.display;
            const intersects = rect.x < display.left + display.width &&
                rect.x + rect.width > display.left &&
                rect.y < display.top + display.height &&
                rect.y + rect.height > display.top;
            if (intersects)
                result = Math.max(result, layer.scale);
        }
        return Math.max(1, result || scale);
    }
    /**
     * 懒构建选区原始底图：按覆盖显示器的原生像素比从各显示器原始图片合成。
     * 这样 Retina 屏保持 2x 清晰度，外接 1x 屏也不会被放大成 2x 后发糊。
     * @returns 当前选区的未标注底图（尺寸 = 选区 DIP × baseCropScale）。
     */
    function ensureBaseCrop() {
        if (!selection)
            throw new Error('当前没有截图选区');
        const sel = selection;
        const key = `${sel.x}|${sel.y}|${sel.width}|${sel.height}`;
        const selScale = selectionScaleFor(sel);
        if (baseCropCanvas && baseCropKey === key && baseCropScale === selScale) {
            return baseCropCanvas;
        }
        const width = Math.max(1, Math.round(sel.width * selScale));
        const height = Math.max(1, Math.round(sel.height * selScale));
        if (!baseCropCanvas)
            baseCropCanvas = document.createElement('canvas');
        if (baseCropCanvas.width !== width)
            baseCropCanvas.width = width;
        if (baseCropCanvas.height !== height)
            baseCropCanvas.height = height;
        const baseCtx = baseCropCanvas.getContext('2d', { willReadFrequently: true });
        if (!baseCtx)
            throw new Error('无法创建选区底图画布');
        baseCtx.clearRect(0, 0, width, height);
        for (const layer of displayLayers) {
            const display = layer.display;
            const left = Math.max(sel.x, display.left);
            const top = Math.max(sel.y, display.top);
            const right = Math.min(sel.x + sel.width, display.left + display.width);
            const bottom = Math.min(sel.y + sel.height, display.top + display.height);
            if (right <= left || bottom <= top)
                continue;
            const sourceX = (left - display.left) * layer.scale;
            const sourceY = (top - display.top) * layer.scale;
            const sourceW = (right - left) * layer.scale;
            const sourceH = (bottom - top) * layer.scale;
            const destX = (left - sel.x) * selScale;
            const destY = (top - sel.y) * selScale;
            const destW = (right - left) * selScale;
            const destH = (bottom - top) * selScale;
            baseCtx.drawImage(layer.image, sourceX, sourceY, sourceW, sourceH, destX, destY, destW, destH);
        }
        baseCropKey = key;
        baseCropScale = selScale;
        return baseCropCanvas;
    }
    /** 当前选区底图的缓存键（选区 DIP 范围 + 输出倍率）。 */
    function currentBaseCropKey() {
        return `${baseCropKey}|${baseCropScale}`;
    }
    /**
     * 取当前选区底图的 PNG data URL：同一选区重复 OCR/翻译时复用编码结果，
     * 避免每次大选区都重新执行一遍 canvas.toDataURL 编码。
     * @returns PNG data URL。
     */
    function getBaseCropDataUrl() {
        const crop = ensureBaseCrop();
        const key = currentBaseCropKey();
        if (baseCropDataUrl && baseCropDataUrlKey === key)
            return baseCropDataUrl;
        baseCropDataUrl = crop.toDataURL('image/png');
        baseCropDataUrlKey = key;
        return baseCropDataUrl;
    }
    /**
     * 懒加载单个显示器的原始像素数据（仅马赛克采样使用）。
     * @param layer 显示器图层。
     * @returns 像素数据；加载失败时返回 null。
     */
    function ensureLayerImageData(layer) {
        if (layer.imageData)
            return layer.imageData;
        const image = layer.image;
        const canvas = document.createElement('canvas');
        canvas.width = Math.max(1, Math.round(image.naturalWidth));
        canvas.height = Math.max(1, Math.round(image.naturalHeight));
        const context = canvas.getContext('2d', { willReadFrequently: true });
        if (!context)
            return null;
        context.drawImage(image, 0, 0);
        layer.imageData = context.getImageData(0, 0, canvas.width, canvas.height);
        return layer.imageData;
    }
    /**
     * 懒构建智能选区检测器：把当前显示器截图绘制到约 1/2 DIP 的分析画布并建立边缘索引。
     * @returns 检测器对象；检测模块缺失或初始化失败时返回 null。
     */
    function ensurePanelDetector() {
        if (panelDetector)
            return panelDetector;
        const api = window.ZToolsPanelDetector;
        const layer = displayLayers[0];
        if (!api || !layer)
            return null;
        const analysisWidth = Math.max(1, Math.ceil(unionWidth / 2));
        const analysisHeight = Math.max(1, Math.ceil(unionHeight / 2));
        try {
            const analysisCanvas = document.createElement('canvas');
            analysisCanvas.width = analysisWidth;
            analysisCanvas.height = analysisHeight;
            const analysisCtx = analysisCanvas.getContext('2d', { willReadFrequently: true });
            if (!analysisCtx)
                return null;
            analysisCtx.drawImage(layer.image, 0, 0, analysisWidth, analysisHeight);
            const imageData = analysisCtx.getImageData(0, 0, analysisWidth, analysisHeight);
            panelDetector = api.createDetector({
                width: analysisWidth,
                height: analysisHeight,
                data: imageData.data
            });
        }
        catch {
            panelDetector = null;
        }
        return panelDetector;
    }
    /**
     * 将分析分辨率矩形换算为覆盖层 DIP 坐标。
     * @param rect 分析像素矩形。
     * @param detector 检测器（提供分析分辨率宽高）。
     * @returns 覆盖层 DIP 矩形（裁剪到画面范围内）。
     */
    function analysisRectToDip(rect, detector) {
        const sx = unionWidth / Math.max(1, detector.width);
        const sy = unionHeight / Math.max(1, detector.height);
        const x = clamp(rect.x * sx, 0, Math.max(0, unionWidth - 1));
        const y = clamp(rect.y * sy, 0, Math.max(0, unionHeight - 1));
        const width = clamp(rect.width * sx, 1, Math.max(1, unionWidth - x));
        const height = clamp(rect.height * sy, 1, Math.max(1, unionHeight - y));
        return { x, y, width, height };
    }
    /** 更新智能选区提示文案（仅在文案变化时写 DOM）。 */
    function updateHintText() {
        const text = selection
            ? ''
            : hoverRect && hoverCandidates.length > 0
                ? hoverCandidates.length > 1
                    ? `单击选中识别到的窗口/弹窗（${hoverCandidateIndex + 1}/${hoverCandidates.length}）· Tab 切换候选 · 拖动自由框选`
                    : '单击选中识别到的窗口/弹窗 · 拖动自由框选'
                : '移动鼠标自动识别窗口/弹窗并框选；或拖动自由框选 · 右键或 Esc 取消';
        if (hintTextKey === text)
            return;
        hintTextKey = text;
        if (text)
            hint.textContent = text;
    }
    /**
     * 清除智能选区 hover 高亮状态。
     * @returns 无返回值。
     */
    function clearHover() {
        const changed = Boolean(hoverRect || hoverCandidates.length > 0);
        hoverCandidates = [];
        hoverCandidateIndex = 0;
        hoverRect = null;
        hoverDetectorKey = '';
        updateHintText();
        if (changed && !selection)
            scheduleRender();
    }
    /**
     * 按当前鼠标位置更新智能选区候选与高亮矩形。
     * @param point 鼠标 DIP 坐标（覆盖层本地坐标）。
     * @returns 无返回值。
     */
    function updateHover(point) {
        // 已有选区或处于绘制工具/文字编辑态时不启用 hover 识别。
        if (selection || activeTool !== null || editingTextAnnotation) {
            if (hoverRect || hoverCandidates.length > 0)
                clearHover();
            return;
        }
        const detector = ensurePanelDetector();
        const api = window.ZToolsPanelDetector;
        if (!detector || !api)
            return;
        const ax = clamp(Math.floor((point.x / Math.max(1, unionWidth)) * detector.width), 0, detector.width - 1);
        const ay = clamp(Math.floor((point.y / Math.max(1, unionHeight)) * detector.height), 0, detector.height - 1);
        let raw = [];
        try {
            raw = api.detectCandidates(detector, ax, ay) || [];
        }
        catch {
            raw = [];
        }
        const mapped = raw
            .map((rect) => analysisRectToDip(rect, detector))
            .filter((rect) => rect.width >= 24 && rect.height >= 24);
        const key = mapped
            .map((rect) => `${Math.round(rect.x)},${Math.round(rect.y)},${Math.round(rect.width)},${Math.round(rect.height)}`)
            .join(';');
        if (key !== hoverDetectorKey) {
            hoverDetectorKey = key;
            hoverCandidates = mapped;
            hoverCandidateIndex = 0;
        }
        const next = hoverCandidates[hoverCandidateIndex] ?? null;
        const oldKey = hoverRect
            ? `${Math.round(hoverRect.x)},${Math.round(hoverRect.y)},${Math.round(hoverRect.width)},${Math.round(hoverRect.height)}`
            : '';
        const nextKey = next
            ? `${Math.round(next.x)},${Math.round(next.y)},${Math.round(next.width)},${Math.round(next.height)}`
            : '';
        if (oldKey !== nextKey) {
            hoverRect = next;
            updateHintText();
            scheduleRender();
        }
    }
    /**
     * 在 hover 候选之间切换（内层弹窗/控件 ↔ 外层窗口）。
     * @param step 切换方向（1 或 -1）。
     * @returns 无返回值。
     */
    function cycleHoverCandidate(step) {
        if (hoverCandidates.length < 2)
            return;
        hoverCandidateIndex = (hoverCandidateIndex + step + hoverCandidates.length) % hoverCandidates.length;
        hoverRect = hoverCandidates[hoverCandidateIndex] ?? null;
        updateHintText();
        scheduleRender();
    }
    /** 计算选区 8 个控制点在联合桌面 DIP 坐标中的位置。 */
    function handlePositions(rect) {
        return {
            nw: { x: rect.x, y: rect.y },
            n: { x: rect.x + rect.width / 2, y: rect.y },
            ne: { x: rect.x + rect.width, y: rect.y },
            e: { x: rect.x + rect.width, y: rect.y + rect.height / 2 },
            se: { x: rect.x + rect.width, y: rect.y + rect.height },
            s: { x: rect.x + rect.width / 2, y: rect.y + rect.height },
            sw: { x: rect.x, y: rect.y + rect.height },
            w: { x: rect.x, y: rect.y + rect.height / 2 }
        };
    }
    /** 命中测试选区控制点。 */
    function hitHandle(point) {
        if (!selection)
            return null;
        const positions = handlePositions(selection);
        for (const handle of HANDLE_ORDER) {
            const p = positions[handle];
            if (Math.abs(point.x - p.x) <= 7 && Math.abs(point.y - p.y) <= 7)
                return handle;
        }
        return null;
    }
    /** 点是否落在选区内。 */
    function pointInsideSelection(point) {
        if (!selection)
            return false;
        return (point.x >= selection.x &&
            point.x <= selection.x + selection.width &&
            point.y >= selection.y &&
            point.y <= selection.y + selection.height);
    }
    /** DIP 坐标转当前选区局部坐标。 */
    function toLocal(point) {
        if (!selection)
            return point;
        return { x: point.x - selection.x, y: point.y - selection.y };
    }
    /**
     * 采样选区局部 DIP 坐标处的原始像素（直接从对应显示器的原生截图取色，避免二次缩放）。
     * @param localX 选区局部 X（DIP）。
     * @param localY 选区局部 Y（DIP）。
     * @returns RGB 三元组；无对应显示器时返回黑色。
     */
    function sampleBasePixel(localX, localY) {
        if (!selection)
            return [0, 0, 0];
        const unionX = selection.x + localX;
        const unionY = selection.y + localY;
        for (const layer of displayLayers) {
            const display = layer.display;
            if (unionX < display.left ||
                unionX >= display.left + display.width ||
                unionY < display.top ||
                unionY >= display.top + display.height) {
                continue;
            }
            const imageData = ensureLayerImageData(layer);
            if (!imageData)
                return [0, 0, 0];
            const px = clamp(Math.floor((unionX - display.left) * layer.scale), 0, imageData.width - 1);
            const py = clamp(Math.floor((unionY - display.top) * layer.scale), 0, imageData.height - 1);
            const index = (py * imageData.width + px) * 4;
            const data = imageData.data;
            return [data[index], data[index + 1], data[index + 2]];
        }
        return [0, 0, 0];
    }
    /** 深拷贝单个标注，供拖动/快照回滚使用。 */
    function cloneAnnotation(annotation) {
        return JSON.parse(JSON.stringify(annotation));
    }
    /** 生成当前全部标注的深拷贝快照。 */
    function snapshotAnnotations() {
        return JSON.parse(JSON.stringify(annotations));
    }
    /**
     * 将一次改动前的快照压入撤销栈，并清空重做栈。
     * @param snapshot 改动前的标注快照；省略时取当前状态。
     * @returns 无返回值。
     */
    function pushUndoSnapshot(snapshot) {
        undoStack.push(snapshot ?? snapshotAnnotations());
        redoStack = [];
    }
    /** 结束文字编辑态并关闭内联输入框（不提交内容）。 */
    function cancelTextEditing() {
        textInput.classList.add('hidden');
        textInput.value = '';
        textInput.style.fontSize = '';
        textInput.style.width = '';
        editingTextAnnotation = null;
        editingIsNew = false;
        editingOriginal = null;
        editingBaseSnapshot = null;
    }
    /** 撤销到上一个标注快照。 */
    function applyUndo() {
        if (undoStack.length === 0)
            return;
        redoStack.push(snapshotAnnotations());
        annotations = undoStack.pop();
        selectedAnnotation = null;
        currentAnnotation = null;
        dragAnnotation = null;
        dragAnnotationOriginal = null;
        dragAnnotationStartLocal = null;
        pendingAnnotationUndo = null;
        cancelTextEditing();
        mode = 'idle';
        render();
    }
    /** 重做下一个标注快照。 */
    function applyRedo() {
        if (redoStack.length === 0)
            return;
        undoStack.push(snapshotAnnotations());
        annotations = redoStack.pop();
        selectedAnnotation = null;
        currentAnnotation = null;
        dragAnnotation = null;
        dragAnnotationOriginal = null;
        dragAnnotationStartLocal = null;
        pendingAnnotationUndo = null;
        cancelTextEditing();
        mode = 'idle';
        render();
    }
    /**
     * 测量文字标注在画布上的宽度（DIP）。
     * @param text 文字内容。
     * @param fontSize 字号（DIP）。
     * @returns 文字宽度（DIP）。
     */
    function measureTextWidth(text, fontSize) {
        if (!measureContext) {
            const canvas = document.createElement('canvas');
            measureContext = canvas.getContext('2d');
        }
        if (!measureContext)
            return text.length * fontSize;
        measureContext.font = textFont(fontSize);
        return measureContext.measureText(text).width;
    }
    /**
     * 计算标注在选区局部坐标系中的包围盒（DIP）。
     * @param annotation 目标标注。
     * @returns 归一化的包围矩形。
     */
    function annotationBounds(annotation) {
        switch (annotation.type) {
            case 'rect':
            case 'ellipse':
            case 'mosaic':
                return normalizeRect({ x: annotation.x, y: annotation.y }, { x: annotation.x + annotation.width, y: annotation.y + annotation.height });
            case 'line':
            case 'arrow':
                return normalizeRect({ x: annotation.x1, y: annotation.y1 }, { x: annotation.x2, y: annotation.y2 });
            case 'pen': {
                if (annotation.points.length === 0)
                    return { x: 0, y: 0, width: 0, height: 0 };
                const xs = annotation.points.map((point) => point.x);
                const ys = annotation.points.map((point) => point.y);
                return normalizeRect({ x: Math.min(...xs), y: Math.min(...ys) }, { x: Math.max(...xs), y: Math.max(...ys) });
            }
            case 'text':
                return {
                    x: annotation.x,
                    y: annotation.y,
                    width: Math.max(1, measureTextWidth(annotation.text, annotation.fontSize)),
                    height: annotation.fontSize * 1.3
                };
            case 'number': {
                const label = (annotation.text || '').trim();
                const labelWidth = label
                    ? NUMBER_LABEL_GAP + measureTextWidth(label, NUMBER_LABEL_FONT_SIZE)
                    : 0;
                return {
                    x: annotation.x - 12,
                    y: annotation.y - 12,
                    width: 24 + labelWidth,
                    height: 24
                };
            }
            default:
                return { x: 0, y: 0, width: 0, height: 0 };
        }
    }
    /**
     * 按偏移量平移标注（基于拖动开始时的原始快照，避免累计误差）。
     * @param annotation 被拖动的标注对象（原地修改）。
     * @param original 拖动开始时的标注快照。
     * @param dx 横向偏移（DIP）。
     * @param dy 纵向偏移（DIP）。
     * @returns 无返回值。
     */
    function translateAnnotation(annotation, original, dx, dy) {
        switch (annotation.type) {
            case 'rect':
            case 'ellipse':
            case 'mosaic':
                if (original.type === annotation.type) {
                    annotation.x = original.x + dx;
                    annotation.y = original.y + dy;
                }
                break;
            case 'line':
            case 'arrow':
                if (original.type === annotation.type) {
                    annotation.x1 = original.x1 + dx;
                    annotation.y1 = original.y1 + dy;
                    annotation.x2 = original.x2 + dx;
                    annotation.y2 = original.y2 + dy;
                }
                break;
            case 'pen':
                if (original.type === 'pen') {
                    annotation.points = original.points.map((point) => ({
                        x: point.x + dx,
                        y: point.y + dy
                    }));
                }
                break;
            case 'text':
            case 'number':
                if (original.type === annotation.type) {
                    annotation.x = original.x + dx;
                    annotation.y = original.y + dy;
                }
                break;
            default:
                break;
        }
    }
    /**
     * 计算点到线段的最短距离。
     * @param point 目标点。
     * @param a 线段起点。
     * @param b 线段终点。
     * @returns 最短距离。
     */
    function distanceToSegment(point, a, b) {
        const dx = b.x - a.x;
        const dy = b.y - a.y;
        const lengthSquared = dx * dx + dy * dy;
        if (lengthSquared === 0)
            return Math.hypot(point.x - a.x, point.y - a.y);
        const t = clamp(((point.x - a.x) * dx + (point.y - a.y) * dy) / lengthSquared, 0, 1);
        return Math.hypot(point.x - (a.x + t * dx), point.y - (a.y + t * dy));
    }
    /**
     * 命中测试选区局部坐标处的标注（后绘制的优先）。
     * @param local 选区局部坐标（DIP）。
     * @param closedShapeMode 闭合图形命中方式：interior=整个包围盒；border=仅边框带；selected=当前选中图形内部，其余仅边框带。
     * @returns 命中的标注；未命中返回 null。
     */
    function hitTestAnnotation(local, closedShapeMode = 'interior') {
        for (let index = annotations.length - 1; index >= 0; index -= 1) {
            const annotation = annotations[index];
            if (annotation.type === 'line' || annotation.type === 'arrow') {
                const threshold = Math.max(8, annotation.strokeWidth / 2 + 4);
                if (distanceToSegment(local, { x: annotation.x1, y: annotation.y1 }, { x: annotation.x2, y: annotation.y2 }) <= threshold) {
                    return annotation;
                }
                continue;
            }
            if (annotation.type === 'pen') {
                if (annotation.points.length === 0)
                    continue;
                const threshold = Math.max(8, annotation.strokeWidth / 2 + 4);
                if (annotation.points.length === 1) {
                    if (Math.hypot(local.x - annotation.points[0].x, local.y - annotation.points[0].y) <=
                        threshold) {
                        return annotation;
                    }
                    continue;
                }
                for (let i = 1; i < annotation.points.length; i += 1) {
                    if (distanceToSegment(local, annotation.points[i - 1], annotation.points[i]) <= threshold) {
                        return annotation;
                    }
                }
                continue;
            }
            const bounds = annotationBounds(annotation);
            const padding = annotation.type === 'text' ? 5 : 3;
            const insideBounds = local.x >= bounds.x - padding &&
                local.x <= bounds.x + bounds.width + padding &&
                local.y >= bounds.y - padding &&
                local.y <= bounds.y + bounds.height + padding;
            if (!insideBounds)
                continue;
            if (annotation.type === 'rect' ||
                annotation.type === 'ellipse' ||
                annotation.type === 'mosaic') {
                const allowInterior = closedShapeMode === 'interior' ||
                    (closedShapeMode === 'selected' && annotation === selectedAnnotation);
                if (allowInterior)
                    return annotation;
                const strokeWidth = 'strokeWidth' in annotation && typeof annotation.strokeWidth === 'number'
                    ? annotation.strokeWidth
                    : 6;
                const border = Math.max(8, strokeWidth / 2 + 5);
                const nearBorder = local.x <= bounds.x + border ||
                    local.x >= bounds.x + bounds.width - border ||
                    local.y <= bounds.y + border ||
                    local.y >= bounds.y + bounds.height - border;
                if (nearBorder)
                    return annotation;
                continue;
            }
            return annotation;
        }
        return null;
    }
    /**
     * 选中标注并同步当前颜色/粗细/字号，供色板显示与修改。
     * @param annotation 要选中的标注；null 表示取消选中。
     * @returns 无返回值。
     */
    function setSelectedAnnotation(annotation) {
        selectedAnnotation = annotation;
        if (!annotation)
            return;
        if ('color' in annotation)
            currentColor = annotation.color;
        if ('strokeWidth' in annotation)
            currentWidth = annotation.strokeWidth;
        if (annotation.type === 'text')
            currentFontSize = annotation.fontSize;
    }
    /**
     * 进入标注拖动状态：记录原始快照与起始局部坐标。
     * @param annotation 被拖动的标注。
     * @param point 指针按下的屏幕坐标（DIP）。
     * @returns 无返回值。
     */
    function startMovingAnnotation(annotation, point) {
        mode = 'moving-annotation';
        dragAnnotation = annotation;
        dragAnnotationOriginal = cloneAnnotation(annotation);
        dragAnnotationStartLocal = toLocal(point);
        dragAnnotationMoved = false;
        pendingAnnotationUndo = snapshotAnnotations();
        dragStart = null;
        setSelectedAnnotation(annotation);
        render();
    }
    /**
     * 调整文字标注字号；选中文字或正在编辑时同步到该标注，否则调整新建文字的默认字号。
     * @param delta 字号增量（DIP，可为负数）。
     * @returns 无返回值。
     */
    function adjustFontSize(delta) {
        const target = selectedAnnotation?.type === 'text' ? selectedAnnotation : editingTextAnnotation;
        const base = target ? target.fontSize : currentFontSize;
        const next = clamp(base + delta, MIN_FONT_SIZE, MAX_FONT_SIZE);
        if (next === base)
            return;
        if (target) {
            if (editingTextAnnotation === target) {
                // 编辑中的文字实时更新输入框字号，提交时再统一入撤销栈。
                target.fontSize = next;
                updateInlineInputMetrics();
            }
            else {
                pushUndoSnapshot();
                target.fontSize = next;
                render();
            }
        }
        currentFontSize = next;
        updateChrome();
    }
    /** 在当前变换（已缩放为 DIP）的上下文上绘制单个标注。 */
    function drawAnnotation(context, annotation) {
        context.save();
        context.lineJoin = 'round';
        context.lineCap = 'round';
        switch (annotation.type) {
            case 'rect': {
                context.strokeStyle = annotation.color;
                context.lineWidth = annotation.strokeWidth;
                context.strokeRect(annotation.x, annotation.y, annotation.width, annotation.height);
                break;
            }
            case 'ellipse': {
                context.strokeStyle = annotation.color;
                context.lineWidth = annotation.strokeWidth;
                context.beginPath();
                context.ellipse(annotation.x + annotation.width / 2, annotation.y + annotation.height / 2, Math.abs(annotation.width) / 2, Math.abs(annotation.height) / 2, 0, 0, Math.PI * 2);
                context.stroke();
                break;
            }
            case 'line': {
                context.strokeStyle = annotation.color;
                context.lineWidth = annotation.strokeWidth;
                context.beginPath();
                context.moveTo(annotation.x1, annotation.y1);
                context.lineTo(annotation.x2, annotation.y2);
                context.stroke();
                break;
            }
            case 'arrow': {
                context.strokeStyle = annotation.color;
                context.lineWidth = annotation.strokeWidth;
                const angle = Math.atan2(annotation.y2 - annotation.y1, annotation.x2 - annotation.x1);
                const headLength = Math.max(9, annotation.strokeWidth * 4);
                context.beginPath();
                context.moveTo(annotation.x1, annotation.y1);
                context.lineTo(annotation.x2, annotation.y2);
                context.moveTo(annotation.x2, annotation.y2);
                context.lineTo(annotation.x2 - headLength * Math.cos(angle - Math.PI / 7), annotation.y2 - headLength * Math.sin(angle - Math.PI / 7));
                context.moveTo(annotation.x2, annotation.y2);
                context.lineTo(annotation.x2 - headLength * Math.cos(angle + Math.PI / 7), annotation.y2 - headLength * Math.sin(angle + Math.PI / 7));
                context.stroke();
                break;
            }
            case 'pen': {
                if (annotation.points.length === 0)
                    break;
                context.strokeStyle = annotation.color;
                context.lineWidth = annotation.strokeWidth;
                context.beginPath();
                annotation.points.forEach((point, index) => {
                    if (index === 0)
                        context.moveTo(point.x, point.y);
                    else
                        context.lineTo(point.x, point.y);
                });
                if (annotation.points.length === 1) {
                    context.lineTo(annotation.points[0].x + 0.01, annotation.points[0].y + 0.01);
                }
                context.stroke();
                break;
            }
            case 'mosaic': {
                context.beginPath();
                context.rect(annotation.x, annotation.y, annotation.width, annotation.height);
                context.clip();
                const block = Math.max(4, annotation.blockSize);
                const startX = Math.floor(annotation.x / block) * block;
                const startY = Math.floor(annotation.y / block) * block;
                for (let bx = startX; bx < annotation.x + annotation.width; bx += block) {
                    for (let by = startY; by < annotation.y + annotation.height; by += block) {
                        const [r, g, b] = sampleBasePixel(bx + block / 2, by + block / 2);
                        context.fillStyle = `rgb(${r}, ${g}, ${b})`;
                        context.fillRect(bx, by, block + 0.5, block + 0.5);
                    }
                }
                break;
            }
            case 'text': {
                context.font = textFont(annotation.fontSize);
                context.textBaseline = 'top';
                context.fillStyle = annotation.color;
                context.shadowColor = 'rgba(0, 0, 0, 0.65)';
                context.shadowBlur = 3;
                context.shadowOffsetY = 1;
                context.fillText(annotation.text, annotation.x, annotation.y);
                break;
            }
            case 'number': {
                const radius = NUMBER_BADGE_RADIUS;
                context.fillStyle = annotation.color;
                context.beginPath();
                context.arc(annotation.x, annotation.y, radius, 0, Math.PI * 2);
                context.fill();
                context.strokeStyle = 'rgba(255,255,255,0.9)';
                context.lineWidth = 1.5;
                context.stroke();
                context.fillStyle = '#fff';
                context.font = '700 13px -apple-system, BlinkMacSystemFont, "PingFang SC", sans-serif';
                context.textAlign = 'center';
                context.textBaseline = 'middle';
                context.fillText(String(annotation.value), annotation.x, annotation.y + 0.5);
                // 序号后随文字：正在内联编辑时由输入框显示，画布跳过避免重影。
                const label = (annotation.text || '').trim();
                if (label && annotation !== editingTextAnnotation) {
                    context.fillStyle = annotation.color;
                    context.font = textFont(NUMBER_LABEL_FONT_SIZE);
                    context.textAlign = 'left';
                    context.textBaseline = 'middle';
                    context.shadowColor = 'rgba(0, 0, 0, 0.65)';
                    context.shadowBlur = 3;
                    context.shadowOffsetY = 1;
                    context.fillText(label, annotation.x + radius + NUMBER_LABEL_GAP, annotation.y + 0.5);
                }
                break;
            }
            default:
                break;
        }
        context.restore();
    }
    /** 请求下一动画帧重绘；同一帧内多次 pointermove 只重绘一次。 */
    function scheduleRender() {
        if (rafId !== null)
            return;
        rafId = requestAnimationFrame(() => {
            rafId = null;
            render();
        });
    }
    /**
     * 把控制点映射为对应的缩放光标。
     * @param handle 选区控制点。
     * @returns CSS cursor 值。
     */
    function handleResizeCursor(handle) {
        if (handle === 'nw' || handle === 'se')
            return 'nwse-resize';
        if (handle === 'ne' || handle === 'sw')
            return 'nesw-resize';
        if (handle === 'n' || handle === 's')
            return 'ns-resize';
        return 'ew-resize';
    }
    /** 仅在光标样式变化时写 canvas 样式，避免高频 pointermove 反复触发样式更新。 */
    function setCanvasCursor(cursor) {
        if (lastCanvasCursor === cursor)
            return;
        lastCanvasCursor = cursor;
        canvas.style.cursor = cursor;
    }
    /**
     * 按当前交互状态与指针位置刷新画布光标：输入态工字、可拖动对象/选区四向移动、拖拽中抓取、控制点缩放、创建态十字。
     * @param point 指针屏幕坐标（DIP）；缺省使用最近一次悬浮/按下位置。
     * @returns 无返回值。
     */
    function updateCanvasCursor(point) {
        const hover = point ?? lastHoverPoint;
        // 正在输入文字/序号标签，或文字工具待输入：显示工字形文本光标。
        if (editingTextAnnotation || activeTool === 'text') {
            setCanvasCursor('text');
            return;
        }
        // 拖拽标注/选区进行中显示抓取态；缩放控制点保持方向光标；框选/绘制保持十字。
        if (mode === 'moving' || mode === 'moving-annotation') {
            setCanvasCursor('grabbing');
            return;
        }
        if (mode === 'resizing') {
            setCanvasCursor(resizeHandle ? handleResizeCursor(resizeHandle) : 'crosshair');
            return;
        }
        if (mode === 'selecting' || mode === 'drawing') {
            setCanvasCursor('crosshair');
            return;
        }
        if (!hover || !selection) {
            setCanvasCursor('crosshair');
            return;
        }
        // 无工具时优先识别选区控制点（含边框外侧半个控制点），悬浮显示对应缩放光标。
        if (activeTool === null) {
            const handle = hitHandle(hover);
            if (handle) {
                setCanvasCursor(handleResizeCursor(handle));
                return;
            }
        }
        // 序号工具待放置、指针在选区外：十字；悬浮在已有标注上由各工具规则决定是否显示移动。
        const insideSelection = pointInsideSelection(hover);
        if (!insideSelection) {
            setCanvasCursor('crosshair');
            return;
        }
        const local = toLocal(hover);
        if (activeTool === null) {
            const hit = hitTestAnnotation(local);
            if (hit || pointInsideSelection(hover)) {
                setCanvasCursor('move');
                return;
            }
            setCanvasCursor('crosshair');
            return;
        }
        if (activeTool === 'number') {
            // 序号工具：悬浮可拖动标注显示移动；其余位置十字待放置。
            const hit = hitTestAnnotation(local, 'border');
            setCanvasCursor(hit ? 'move' : 'crosshair');
            return;
        }
        // 形状工具激活：可拖动的已有标注显示移动光标，其余位置保持十字绘制状态。
        const hit = hitTestAnnotation(local, 'selected');
        setCanvasCursor(hit ? 'move' : 'crosshair');
    }
    /** 绘制主画布：预渲染暗化底图、选区原图、标注、边框与控制点。 */
    function render() {
        if (rafId !== null) {
            cancelAnimationFrame(rafId);
            rafId = null;
        }
        ctx.setTransform(1, 0, 0, 1, 0, 0);
        ctx.globalAlpha = 1;
        // 暗化底图已预渲染为不透明整图，直接一次全屏绘制即可，无需 clearRect/fillRect。
        ctx.drawImage(dimCanvas, 0, 0);
        if (!selection) {
            // 智能选区 hover 高亮：把识别到的窗口/弹窗区域恢复原亮度并画蓝色虚线框。
            if (hoverRect) {
                const hx = hoverRect.x * scale;
                const hy = hoverRect.y * scale;
                const hw = hoverRect.width * scale;
                const hh = hoverRect.height * scale;
                ctx.save();
                ctx.beginPath();
                ctx.rect(hx, hy, hw, hh);
                ctx.clip();
                ctx.drawImage(fullCanvas, hx, hy, hw, hh, hx, hy, hw, hh);
                ctx.restore();
                ctx.save();
                ctx.setLineDash([6, 4]);
                ctx.strokeStyle = 'rgba(255,255,255,0.9)';
                ctx.lineWidth = Math.max(1, 2.6 * scale);
                ctx.strokeRect(hx, hy, hw, hh);
                ctx.strokeStyle = '#2f7bff';
                ctx.lineWidth = Math.max(1, 1.6 * scale);
                ctx.strokeRect(hx, hy, hw, hh);
                ctx.restore();
            }
            updateChrome();
            updateCanvasCursor();
            return;
        }
        const sx = selection.x * scale;
        const sy = selection.y * scale;
        const sw = selection.width * scale;
        const sh = selection.height * scale;
        // 选区内部直接从原始底图取原生像素，不再每帧重建裁剪画布。
        ctx.save();
        ctx.beginPath();
        ctx.rect(sx, sy, sw, sh);
        ctx.clip();
        ctx.drawImage(fullCanvas, sx, sy, sw, sh, sx, sy, sw, sh);
        if (annotations.length > 0 || currentAnnotation) {
            ctx.translate(sx, sy);
            ctx.scale(scale, scale);
            for (const annotation of annotations) {
                // 正在内联编辑的文字由输入框实时显示，画布跳过绘制避免重影；序号只跳过标签文字，圆点仍绘制。
                if (annotation === editingTextAnnotation && annotation.type === 'text')
                    continue;
                drawAnnotation(ctx, annotation);
            }
            if (currentAnnotation)
                drawAnnotation(ctx, currentAnnotation);
            if (selectedAnnotation && selectedAnnotation !== editingTextAnnotation) {
                const bounds = annotationBounds(selectedAnnotation);
                ctx.save();
                ctx.setLineDash([4, 3]);
                ctx.strokeStyle = 'rgba(47, 123, 255, 0.95)';
                ctx.lineWidth = 1.5;
                ctx.strokeRect(bounds.x - 3, bounds.y - 3, bounds.width + 6, bounds.height + 6);
                ctx.restore();
            }
        }
        ctx.restore();
        // 选区边框：白底 + 蓝色描边，保证在深浅背景上都清晰。
        ctx.save();
        ctx.strokeStyle = 'rgba(255,255,255,0.9)';
        ctx.lineWidth = Math.max(1, 3 * scale);
        ctx.strokeRect(sx, sy, sw, sh);
        ctx.strokeStyle = '#2f7bff';
        ctx.lineWidth = Math.max(1, 1.6 * scale);
        ctx.strokeRect(sx, sy, sw, sh);
        const positions = handlePositions(selection);
        const handlePx = HANDLE_SIZE * scale;
        for (const handle of HANDLE_ORDER) {
            const point = positions[handle];
            const hx = point.x * scale - handlePx / 2;
            const hy = point.y * scale - handlePx / 2;
            ctx.fillStyle = '#ffffff';
            ctx.fillRect(hx, hy, handlePx, handlePx);
            ctx.strokeStyle = '#2f7bff';
            ctx.lineWidth = Math.max(1, 1.4 * scale);
            ctx.strokeRect(hx, hy, handlePx, handlePx);
        }
        ctx.restore();
        updateChrome();
        updateCanvasCursor();
    }
    /** 更新工具栏、色板、尺寸标签与按钮状态。 */
    function updateChrome() {
        const hasSelection = Boolean(selection);
        if (!hasSelection && mode !== 'selecting')
            updateHintText();
        hint.classList.toggle('hidden', hasSelection || mode === 'selecting');
        if (!hasSelection || !selection) {
            sizeBadge.classList.add('hidden');
            toolbar.classList.add('hidden');
            palette.classList.add('hidden');
        }
        else {
            sizeText.textContent = `${Math.round(selection.width)} × ${Math.round(selection.height)}`;
            const badgeTop = selection.y - 36;
            sizeBadge.style.left = `${clamp(selection.x, 4, Math.max(4, unionWidth - 170))}px`;
            sizeBadge.style.top = `${badgeTop < 6 ? selection.y + 6 : badgeTop}px`;
            sizeBadge.classList.remove('hidden');
            const showToolbar = mode !== 'selecting';
            toolbar.classList.toggle('hidden', !showToolbar);
            if (showToolbar) {
                // 工具栏尺寸固定：只在首次/工具栏内容变化时测量，避免每帧读取 offsetWidth 触发布局。
                if (!toolbarMetricsKey) {
                    toolbarMetrics = {
                        width: toolbar.offsetWidth || 480,
                        height: toolbar.offsetHeight || 48
                    };
                    toolbarMetricsKey = 'measured';
                }
                const tbWidth = toolbarMetrics.width;
                const tbHeight = toolbarMetrics.height;
                const left = clamp(selection.x + selection.width / 2 - tbWidth / 2, 8, Math.max(8, unionWidth - tbWidth - 8));
                let top = selection.y + selection.height + 12;
                if (top + tbHeight > unionHeight - 8)
                    top = selection.y - tbHeight - 12;
                if (top < 8)
                    top = Math.max(8, Math.min(unionHeight - tbHeight - 8, selection.y + selection.height - tbHeight - 10));
                const toolbarTop = Math.max(8, top);
                toolbar.style.left = `${left}px`;
                toolbar.style.top = `${toolbarTop}px`;
                const showTextControls = activeTool === 'text' || selectedAnnotation?.type === 'text';
                const showNumberControls = activeTool === 'number' || selectedAnnotation?.type === 'number';
                const showPalette = activeTool !== null || selectedAnnotation !== null;
                palette.classList.toggle('hidden', !showPalette);
                if (showPalette) {
                    // 文字/序号不显示粗细；文字显示字号步进，形状与画笔保留粗细。
                    fontRow.classList.toggle('hidden', !showTextControls);
                    widthRow.classList.toggle('hidden', showTextControls || showNumberControls);
                    // 色板行显隐变化时才重新测量尺寸，拖动选区时直接复用缓存。
                    const rowKey = `${showTextControls ? 't' : ''}${showNumberControls ? 'n' : ''}`;
                    if (paletteMetricsKey !== rowKey) {
                        paletteMetrics = {
                            width: palette.offsetWidth || 250,
                            height: palette.offsetHeight || 70
                        };
                        paletteMetricsKey = rowKey;
                    }
                    const palWidth = paletteMetrics.width;
                    const palHeight = paletteMetrics.height;
                    const palLeft = clamp(left + (tbWidth - palWidth) / 2, 8, Math.max(8, unionWidth - palWidth - 8));
                    let palTop = toolbarTop - palHeight - 8;
                    if (palTop < 8)
                        palTop = toolbarTop + tbHeight + 8;
                    palette.style.left = `${palLeft}px`;
                    palette.style.top = `${Math.max(8, palTop)}px`;
                }
            }
            else {
                palette.classList.add('hidden');
            }
        }
        for (const button of toolbarButtons) {
            button.classList.toggle('active', button.dataset.tool === activeTool);
        }
        const activeColor = selectedAnnotation && 'color' in selectedAnnotation ? selectedAnnotation.color : currentColor;
        for (const dot of colorDots) {
            dot.classList.toggle('active', dot.dataset.color === activeColor);
        }
        const activeWidth = selectedAnnotation && 'strokeWidth' in selectedAnnotation
            ? selectedAnnotation.strokeWidth
            : currentWidth;
        for (const widthBtn of widthButtons) {
            widthBtn.classList.toggle('active', Number(widthBtn.dataset.width) === activeWidth);
        }
        const activeFontSize = selectedAnnotation?.type === 'text' ? selectedAnnotation.fontSize : currentFontSize;
        fontSizeValue.textContent = String(activeFontSize);
        fontDec.disabled = activeFontSize <= MIN_FONT_SIZE;
        fontInc.disabled = activeFontSize >= MAX_FONT_SIZE;
        undoBtn.disabled = undoStack.length === 0;
        redoBtn.disabled = redoStack.length === 0;
        ocrBtn.classList.toggle('loading', ocrLoading);
        ocrBtn.disabled = ocrLoading || translateLoading;
        if (ocrLabel)
            ocrLabel.textContent = ocrLoading ? '识别中…' : '文字提取';
        translateBtn.classList.toggle('loading', translateLoading);
        translateBtn.disabled = translateLoading || ocrLoading;
        if (translateLabel)
            translateLabel.textContent = translateLoading ? '翻译中…' : '翻译';
        lockBtn.classList.toggle('active', ratioLocked);
        lockShackle.setAttribute('d', ratioLocked ? 'M8 10V7a4 4 0 0 1 8 0v3' : 'M8 10V7a4 4 0 0 1 7.5-1.7');
    }
    /** 将屏幕点转换为联合区域内的 clamp 点。 */
    function clampPoint(point) {
        return { x: clamp(point.x, 0, unionWidth), y: clamp(point.y, 0, unionHeight) };
    }
    /** 用屏幕坐标生成合法选区（限制在联合区域内）；square=true 时约束为正方形（Shift）。 */
    function selectionFromPoints(a, b, square = false) {
        const pa = clampPoint(a);
        let pb = clampPoint(b);
        if (square) {
            const dx = pb.x - pa.x;
            const dy = pb.y - pa.y;
            const signX = dx >= 0 ? 1 : -1;
            const signY = dy >= 0 ? 1 : -1;
            const maxSize = Math.min(signX > 0 ? unionWidth - pa.x : pa.x, signY > 0 ? unionHeight - pa.y : pa.y);
            const size = Math.min(Math.max(Math.abs(dx), Math.abs(dy)), maxSize);
            pb = { x: pa.x + signX * size, y: pa.y + signY * size };
        }
        const rect = normalizeRect(pa, pb);
        return rect;
    }
    /** 创建拖拽中的当前标注对象。 */
    function createCurrentAnnotation(tool, local) {
        switch (tool) {
            case 'rect':
            case 'ellipse':
                return {
                    type: tool,
                    x: local.x,
                    y: local.y,
                    width: 0,
                    height: 0,
                    color: currentColor,
                    strokeWidth: currentWidth
                };
            case 'line':
            case 'arrow':
                return {
                    type: tool,
                    x1: local.x,
                    y1: local.y,
                    x2: local.x,
                    y2: local.y,
                    color: currentColor,
                    strokeWidth: currentWidth
                };
            case 'pen':
                return {
                    type: 'pen',
                    points: [{ ...local }],
                    color: currentColor,
                    strokeWidth: currentWidth
                };
            case 'mosaic':
                return {
                    type: 'mosaic',
                    x: local.x,
                    y: local.y,
                    width: 0,
                    height: 0,
                    blockSize: 12
                };
            default:
                return {
                    type: 'text',
                    x: local.x,
                    y: local.y,
                    text: '',
                    color: currentColor,
                    fontSize: currentFontSize
                };
        }
    }
    /** 鼠标/触摸按下。 */
    function onPointerDown(event) {
        if (event.button !== 0)
            return;
        if (mode !== 'idle')
            return;
        if (ocrLoading)
            return;
        const point = { x: event.clientX, y: event.clientY };
        lastHoverPoint = point;
        // 内联输入/序号标签编辑中：点击画布只提交并退出输入态，消费本次点击，不再新建输入框或拖动/框选。
        if (editingTextAnnotation) {
            event.preventDefault();
            suppressDblclick = true;
            commitInlineText(true);
            dragStart = null;
            lastPointer = null;
            pendingHoverRect = null;
            updateCanvasCursor(point);
            return;
        }
        suppressDblclick = false;
        // 记录 hover 候选：若本次是单击（几乎不移动），抬起时直接选中该窗口/弹窗。
        pendingHoverRect = !selection && hoverRect ? { ...hoverRect } : null;
        if (pendingHoverRect) {
            hoverRect = null;
            hoverCandidates = [];
            hoverCandidateIndex = 0;
            hoverDetectorKey = '';
        }
        dragStart = point;
        lastPointer = point;
        if (selection) {
            if (activeTool === null) {
                const handle = hitHandle(point);
                if (handle) {
                    mode = 'resizing';
                    resizeHandle = handle;
                    dragOriginal = { ...selection };
                    return;
                }
                const local = toLocal(point);
                const hit = hitTestAnnotation(local);
                if (hit) {
                    event.preventDefault();
                    startMovingAnnotation(hit, point);
                    return;
                }
                if (pointInsideSelection(point)) {
                    selectedAnnotation = null;
                    mode = 'moving';
                    dragOriginal = { ...selection };
                    moveOffset = { x: point.x - selection.x, y: point.y - selection.y };
                    render();
                    return;
                }
            }
            else if (pointInsideSelection(point)) {
                const local = toLocal(point);
                // 标注工具激活时仍允许拖拽已有标注：文字/序号整体命中；矩形/椭圆/马赛克在选中态可内部拖动，
                // 否则点击边框拖动，方便在已有框内继续画箭头/文字而不误拖大框。
                const hitMode = activeTool === 'text' || activeTool === 'number' ? 'border' : 'selected';
                const hit = hitTestAnnotation(local, hitMode);
                if (hit) {
                    event.preventDefault();
                    // 文字/序号工具为一次性状态：用它拖动已有标注后也退出工具，避免下一次点击又误入输入态。
                    if (activeTool === 'text' || activeTool === 'number')
                        activeTool = null;
                    startMovingAnnotation(hit, point);
                    return;
                }
                if (activeTool === 'text') {
                    // 防止 pointerdown 的默认聚焦行为在下一帧把内联输入框焦点抢走。
                    event.preventDefault();
                    beginInlineText(null, local, point);
                    dragStart = null;
                    return;
                }
                if (activeTool === 'number') {
                    // 防止 pointerdown 默认聚焦把刚打开的内联输入框抢走焦点导致立即 blur 提交。
                    event.preventDefault();
                    const maxValue = annotations
                        .filter((item) => item.type === 'number')
                        .reduce((max, item) => Math.max(max, item.value), 0);
                    pushUndoSnapshot();
                    const numberAnnotation = {
                        type: 'number',
                        x: local.x,
                        y: local.y,
                        value: maxValue + 1,
                        color: currentColor,
                        fontSize: 13,
                        text: ''
                    };
                    annotations.push(numberAnnotation);
                    setSelectedAnnotation(numberAnnotation);
                    dragStart = null;
                    render();
                    // 序号创建后立即在序号右侧弹出输入框，供直接填写标注文字。
                    beginNumberLabelEdit(numberAnnotation);
                    return;
                }
                selectedAnnotation = null;
                mode = 'drawing';
                drawStartLocal = local;
                currentAnnotation = createCurrentAnnotation(activeTool, local);
                render();
                return;
            }
        }
        // 开始新选区：清空旧选区与旧标注（含撤销/选中/文字编辑态）。
        selection = null;
        annotations = [];
        undoStack = [];
        redoStack = [];
        selectedAnnotation = null;
        currentAnnotation = null;
        dragAnnotation = null;
        dragAnnotationOriginal = null;
        dragAnnotationStartLocal = null;
        pendingAnnotationUndo = null;
        cancelTextEditing();
        activeTool = null;
        baseCropCanvas = null;
        baseCropKey = '';
        mode = 'selecting';
        setCanvasCursor('crosshair');
        render();
    }
    /** 鼠标/触摸移动。 */
    function onPointerMove(event) {
        const point = { x: event.clientX, y: event.clientY };
        lastHoverPoint = point;
        if (mode === 'idle') {
            // 无选区且空闲时，鼠标移动触发智能选区 hover 识别。
            if (!selection && activeTool === null && !editingTextAnnotation) {
                updateHover(point);
            }
            updateCanvasCursor(point);
            return;
        }
        lastPointer = point;
        updateCanvasCursor(point);
        if (mode === 'selecting') {
            if (!dragStart)
                return;
            selection = selectionFromPoints(dragStart, point, event.shiftKey);
            scheduleRender();
            return;
        }
        if (!selection)
            return;
        if (mode === 'moving-annotation') {
            if (!dragAnnotation || !dragAnnotationOriginal || !dragAnnotationStartLocal || !selection) {
                return;
            }
            const local = toLocal(point);
            let minDx;
            let maxDx;
            let minDy;
            let maxDy;
            if (dragAnnotation.type === 'text' && dragAnnotationOriginal.type === 'text') {
                // 文字允许沿选区边缘部分裁切，只约束左上角锚点，避免长文本几乎无法拖动。
                minDx = -dragAnnotationOriginal.x;
                maxDx = Math.max(minDx, selection.width - dragAnnotationOriginal.x - 8);
                minDy = -dragAnnotationOriginal.y;
                maxDy = Math.max(minDy, selection.height - dragAnnotationOriginal.y - dragAnnotationOriginal.fontSize * 0.6);
            }
            else if (dragAnnotation.type === 'number' && dragAnnotationOriginal.type === 'number') {
                // 序号圆点本身允许贴边移动。
                minDx = -dragAnnotationOriginal.x;
                maxDx = Math.max(minDx, selection.width - dragAnnotationOriginal.x);
                minDy = -dragAnnotationOriginal.y;
                maxDy = Math.max(minDy, selection.height - dragAnnotationOriginal.y);
            }
            else {
                const originalBounds = annotationBounds(dragAnnotationOriginal);
                minDx = -originalBounds.x;
                maxDx = Math.max(minDx, selection.width - originalBounds.x - originalBounds.width);
                minDy = -originalBounds.y;
                maxDy = Math.max(minDy, selection.height - originalBounds.y - originalBounds.height);
            }
            const dx = clamp(local.x - dragAnnotationStartLocal.x, minDx, maxDx);
            const dy = clamp(local.y - dragAnnotationStartLocal.y, minDy, maxDy);
            if (dx !== 0 || dy !== 0)
                dragAnnotationMoved = true;
            translateAnnotation(dragAnnotation, dragAnnotationOriginal, dx, dy);
            scheduleRender();
            return;
        }
        if (mode === 'moving') {
            if (!dragOriginal || !moveOffset)
                return;
            selection = {
                ...dragOriginal,
                x: clamp(point.x - moveOffset.x, 0, Math.max(0, unionWidth - dragOriginal.width)),
                y: clamp(point.y - moveOffset.y, 0, Math.max(0, unionHeight - dragOriginal.height))
            };
            scheduleRender();
            return;
        }
        if (mode === 'resizing') {
            if (!dragOriginal || !dragStart || !resizeHandle)
                return;
            const dx = point.x - dragStart.x;
            const dy = point.y - dragStart.y;
            let x = dragOriginal.x;
            let y = dragOriginal.y;
            let width = dragOriginal.width;
            let height = dragOriginal.height;
            const minSize = 8;
            if (resizeHandle.includes('w')) {
                const newX = clamp(dragOriginal.x + dx, 0, dragOriginal.x + dragOriginal.width - minSize);
                width = dragOriginal.x + dragOriginal.width - newX;
                x = newX;
            }
            if (resizeHandle.includes('e')) {
                width = clamp(dragOriginal.width + dx, minSize, unionWidth - dragOriginal.x);
            }
            if (resizeHandle.includes('n')) {
                const newY = clamp(dragOriginal.y + dy, 0, dragOriginal.y + dragOriginal.height - minSize);
                height = dragOriginal.y + dragOriginal.height - newY;
                y = newY;
            }
            if (resizeHandle.includes('s')) {
                height = clamp(dragOriginal.height + dy, minSize, unionHeight - dragOriginal.y);
            }
            // 锁定宽高比时，仅对四角拖拽按原始比例约束。
            if (ratioLocked && resizeHandle.length === 2 && dragOriginal.height > 0) {
                const ratio = dragOriginal.width / dragOriginal.height;
                const anchorX = resizeHandle.includes('w')
                    ? dragOriginal.x + dragOriginal.width
                    : dragOriginal.x;
                const anchorY = resizeHandle.includes('n')
                    ? dragOriginal.y + dragOriginal.height
                    : dragOriginal.y;
                if (width / height > ratio) {
                    width = Math.max(minSize, height * ratio);
                }
                else {
                    height = Math.max(minSize, width / ratio);
                }
                if (resizeHandle.includes('w'))
                    x = anchorX - width;
                if (resizeHandle.includes('n'))
                    y = anchorY - height;
                // 再次限制到联合区域内。
                x = clamp(x, 0, unionWidth - width);
                y = clamp(y, 0, unionHeight - height);
                width = Math.min(width, unionWidth - x);
                height = Math.min(height, unionHeight - y);
            }
            selection = { x, y, width, height };
            scheduleRender();
            return;
        }
        if (mode === 'drawing' && currentAnnotation && drawStartLocal) {
            const local = toLocal(point);
            const clampedLocal = {
                x: clamp(local.x, 0, selection.width),
                y: clamp(local.y, 0, selection.height)
            };
            switch (currentAnnotation.type) {
                case 'rect':
                case 'ellipse':
                case 'mosaic': {
                    let end = clampedLocal;
                    if (event.shiftKey) {
                        // Shift 约束为正方形 / 正圆。
                        const dx = end.x - drawStartLocal.x;
                        const dy = end.y - drawStartLocal.y;
                        const size = Math.max(Math.abs(dx), Math.abs(dy));
                        end = {
                            x: clamp(drawStartLocal.x + (dx >= 0 ? size : -size), 0, selection.width),
                            y: clamp(drawStartLocal.y + (dy >= 0 ? size : -size), 0, selection.height)
                        };
                    }
                    const rect = normalizeRect(drawStartLocal, end);
                    currentAnnotation.x = rect.x;
                    currentAnnotation.y = rect.y;
                    currentAnnotation.width = rect.width;
                    currentAnnotation.height = rect.height;
                    break;
                }
                case 'line':
                case 'arrow': {
                    let endX = clampedLocal.x;
                    let endY = clampedLocal.y;
                    if (event.shiftKey) {
                        // Shift 吸附到 45° 的整数倍。
                        const dx = endX - drawStartLocal.x;
                        const dy = endY - drawStartLocal.y;
                        const length = Math.hypot(dx, dy);
                        const step = Math.PI / 4;
                        const angle = Math.round(Math.atan2(dy, dx) / step) * step;
                        endX = clamp(drawStartLocal.x + Math.cos(angle) * length, 0, selection.width);
                        endY = clamp(drawStartLocal.y + Math.sin(angle) * length, 0, selection.height);
                    }
                    currentAnnotation.x2 = endX;
                    currentAnnotation.y2 = endY;
                    break;
                }
                case 'pen': {
                    currentAnnotation.points.push({ ...clampedLocal });
                    break;
                }
                default:
                    break;
            }
            scheduleRender();
        }
    }
    /** 鼠标/触摸抬起，完成当前交互。 */
    function onPointerUp(event) {
        if (mode === 'selecting') {
            // 单击（位移很小）且存在 hover 候选：直接选中智能识别到的窗口/弹窗。
            const movedPx = dragStart && lastPointer
                ? Math.hypot(lastPointer.x - dragStart.x, lastPointer.y - dragStart.y)
                : 0;
            if (pendingHoverRect && movedPx < 7) {
                selection = { ...pendingHoverRect };
                pendingHoverRect = null;
                annotations = [];
                undoStack = [];
                redoStack = [];
                selectedAnnotation = null;
                dragAnnotation = null;
                dragAnnotationOriginal = null;
                dragAnnotationStartLocal = null;
                pendingAnnotationUndo = null;
                baseCropCanvas = null;
                baseCropKey = '';
                mode = 'idle';
                dragStart = null;
                lastPointer = null;
                hoverCandidates = [];
                hoverCandidateIndex = 0;
                hoverRect = null;
                hoverDetectorKey = '';
                render();
                return;
            }
            pendingHoverRect = null;
            if (dragStart) {
                // 使用抬起前的实际指针位置重新归一化，兼容向左/向上拖拽。
                selection = selectionFromPoints(dragStart, lastPointer ?? dragStart, Boolean(event?.shiftKey));
            }
            if (!selection || selection.width < 4 || selection.height < 4) {
                selection = null;
                annotations = [];
                undoStack = [];
                redoStack = [];
                selectedAnnotation = null;
                dragAnnotation = null;
                dragAnnotationOriginal = null;
                dragAnnotationStartLocal = null;
                pendingAnnotationUndo = null;
                baseCropCanvas = null;
                baseCropKey = '';
                mode = 'idle';
                render();
                return;
            }
            annotations = [];
            undoStack = [];
            redoStack = [];
            selectedAnnotation = null;
            dragAnnotation = null;
            dragAnnotationOriginal = null;
            dragAnnotationStartLocal = null;
            pendingAnnotationUndo = null;
            mode = 'idle';
            render();
            return;
        }
        if (mode === 'moving-annotation') {
            if (dragAnnotation && dragAnnotationMoved && pendingAnnotationUndo) {
                pushUndoSnapshot(pendingAnnotationUndo);
            }
            if (dragAnnotation)
                setSelectedAnnotation(dragAnnotation);
            mode = 'idle';
            dragAnnotation = null;
            dragAnnotationOriginal = null;
            dragAnnotationStartLocal = null;
            dragAnnotationMoved = false;
            pendingAnnotationUndo = null;
            dragStart = null;
            render();
            return;
        }
        if (mode === 'moving' || mode === 'resizing') {
            mode = 'idle';
            dragOriginal = null;
            moveOffset = null;
            resizeHandle = null;
            dragStart = null;
            render();
            return;
        }
        if (mode === 'drawing') {
            const annotation = currentAnnotation;
            currentAnnotation = null;
            drawStartLocal = null;
            mode = 'idle';
            const valid = (() => {
                if (!annotation)
                    return false;
                switch (annotation.type) {
                    case 'rect':
                    case 'ellipse':
                    case 'mosaic':
                        return annotation.width >= 4 && annotation.height >= 4;
                    case 'line':
                    case 'arrow':
                        return Math.hypot(annotation.x2 - annotation.x1, annotation.y2 - annotation.y1) >= 4;
                    case 'pen':
                        return annotation.points.length >= 2;
                    default:
                        return false;
                }
            })();
            if (valid && annotation) {
                pushUndoSnapshot();
                annotations.push(annotation);
                setSelectedAnnotation(annotation);
            }
            dragStart = null;
            render();
            return;
        }
    }
    /** 内联输入框实时输入：同步文字/序号标签内容与输入框宽度/位置。 */
    function handleInlineInput() {
        if (!editingTextAnnotation)
            return;
        editingTextAnnotation.text = textInput.value;
        updateInlineInputMetrics();
    }
    /**
     * 根据当前编辑文字的字号/颜色/内容更新内联输入框的样式、宽度与位置。
     * @returns 无返回值。
     */
    function updateInlineInputMetrics() {
        const target = editingTextAnnotation;
        if (!target || !selection)
            return;
        if (target.type === 'number') {
            // 序号后随输入框：紧贴圆点右侧、与圆点垂直居中，字体固定 14px，随输入变宽。
            const fontSize = NUMBER_LABEL_FONT_SIZE;
            const textWidth = measureTextWidth(textInput.value || ' ', fontSize);
            const width = Math.max(120, Math.ceil(textWidth) + 16);
            const lineHeight = Math.ceil(fontSize * 1.25);
            const height = Math.max(28, lineHeight + 10);
            const left = clamp(selection.x + target.x + NUMBER_BADGE_RADIUS + NUMBER_LABEL_GAP - 8, 0, Math.max(0, unionWidth - width));
            const top = clamp(selection.y + target.y - height / 2, 0, Math.max(0, unionHeight - height));
            textInput.style.left = `${left}px`;
            textInput.style.top = `${top}px`;
            textInput.style.width = `${width}px`;
            textInput.style.height = `${height}px`;
            textInput.style.fontSize = `${fontSize}px`;
            textInput.style.lineHeight = `${lineHeight}px`;
            textInput.style.color = target.color;
            textInput.style.caretColor = target.color;
            return;
        }
        const fontSize = target.fontSize;
        // 输入框统一为带边框/底色的正常输入框样式：最小宽度保证占位提示完整可见，随输入自动变宽。
        const textWidth = measureTextWidth(textInput.value || ' ', fontSize);
        const width = Math.max(110, Math.ceil(textWidth) + 16);
        const lineHeight = Math.ceil(fontSize * 1.25);
        const height = Math.max(28, lineHeight + 10);
        // 输入框文字起点对齐画布文字的 (target.x, target.y)：减去边框 1px + 内边距 7px/4px。
        const left = clamp(selection.x + target.x - 8, 0, Math.max(0, unionWidth - width));
        const top = clamp(selection.y + target.y - 5, 0, Math.max(0, unionHeight - height));
        textInput.style.left = `${left}px`;
        textInput.style.top = `${top}px`;
        textInput.style.width = `${width}px`;
        textInput.style.height = `${height}px`;
        textInput.style.fontSize = `${fontSize}px`;
        textInput.style.lineHeight = `${lineHeight}px`;
        textInput.style.color = target.color;
        textInput.style.caretColor = target.color;
    }
    /**
     * 开始内联文字编辑：新建文字或编辑已有文字，输入框直接贴合文字位置并实时显示输入内容。
     * @param annotation 要编辑的已有文字；新建时传 null。
     * @param local 选区局部坐标（新建文字使用）。
     * @param screenPoint 点击位置屏幕坐标（DIP）。
     * @returns 无返回值。
     */
    function beginInlineText(annotation, local, screenPoint) {
        if (!selection)
            return;
        if (editingTextAnnotation)
            commitInlineText(true);
        const isNew = !annotation;
        const target = annotation ?? {
            type: 'text',
            x: (local ?? { x: screenPoint.x - selection.x, y: screenPoint.y - selection.y }).x,
            y: (local ?? { x: screenPoint.x - selection.x, y: screenPoint.y - selection.y }).y,
            text: '',
            color: currentColor,
            fontSize: currentFontSize
        };
        editingTextAnnotation = target;
        editingIsNew = isNew;
        editingOriginal = annotation ? cloneAnnotation(annotation) : null;
        editingBaseSnapshot = snapshotAnnotations();
        selectedAnnotation = target;
        currentFontSize = target.fontSize;
        currentColor = target.color;
        textInput.placeholder = '输入文字…';
        textInput.value = target.text;
        textInput.classList.remove('hidden');
        updateInlineInputMetrics();
        render();
        textInput.focus();
        // 同步全选已有内容，避免 rAF 晚于用户按键把追加输入误替换成首个字符。
        if (!isNew)
            textInput.select();
    }
    /**
     * 进入已有文字标注的编辑态（双击文字触发）。
     * @param annotation 要编辑的文字标注。
     * @returns 无返回值。
     */
    function beginEditText(annotation) {
        if (!selection)
            return;
        beginInlineText(annotation, { x: annotation.x, y: annotation.y }, { x: selection.x + annotation.x, y: selection.y + annotation.y });
    }
    /**
     * 开始编辑序号后随文字：输入框紧贴序号圆点右侧，已存在的标签文字会带出并全选。
     * 序号本身已在 annotations 中，空内容/取消只保留圆点，不删除序号。
     * @param annotation 要编辑标签的序号标注。
     * @returns 无返回值。
     */
    function beginNumberLabelEdit(annotation) {
        if (!selection)
            return;
        if (editingTextAnnotation)
            commitInlineText(true);
        editingTextAnnotation = annotation;
        editingIsNew = false;
        editingOriginal = cloneAnnotation(annotation);
        editingBaseSnapshot = snapshotAnnotations();
        selectedAnnotation = annotation;
        currentColor = annotation.color;
        textInput.placeholder = '输入标注文字（可留空）…';
        textInput.value = annotation.text || '';
        textInput.classList.remove('hidden');
        updateInlineInputMetrics();
        render();
        textInput.focus();
        // 同步全选已有标签，保证双击后立即输入/按 End 的编辑行为稳定。
        textInput.select();
    }
    /**
     * 提交或取消内联文字编辑；编辑已有文字时同步修改原标注，空内容则删除。
     * @param save 是否保存输入内容；false 表示取消本次编辑。
     * @returns 无返回值。
     */
    function commitInlineText(save) {
        const target = editingTextAnnotation;
        if (!target || textInput.classList.contains('hidden'))
            return;
        const isNew = editingIsNew;
        const original = editingOriginal;
        const baseSnapshot = editingBaseSnapshot;
        const text = textInput.value.trim();
        textInput.classList.add('hidden');
        textInput.value = '';
        textInput.style.width = '';
        textInput.style.fontSize = '';
        editingTextAnnotation = null;
        editingIsNew = false;
        editingOriginal = null;
        editingBaseSnapshot = null;
        // 文字/序号标签均为一次性输入：提交/取消后退出对应工具，下一次点击回到拖动/选择状态。
        activeTool = null;
        if (!selection) {
            updateCanvasCursor();
            return;
        }
        // 序号后随文字：序号本身保留，空内容/取消不删除序号；文字变化可撤销。
        if (target.type === 'number') {
            const originalText = original && original.type === 'number' ? original.text || '' : '';
            if (!save) {
                target.text = originalText;
            }
            else if (text !== originalText) {
                if (baseSnapshot)
                    pushUndoSnapshot(baseSnapshot);
                target.text = text;
            }
            selectedAnnotation = target;
            currentColor = target.color;
            textInput.placeholder = '输入文字…';
            render();
            updateChrome();
            return;
        }
        // 取消：已有文字恢复原内容与样式，新建文字直接丢弃。
        if (!save) {
            if (!isNew && original)
                Object.assign(target, cloneAnnotation(original));
            selectedAnnotation = isNew ? null : target;
            render();
            updateChrome();
            return;
        }
        // 空内容：新建丢弃；已有文字删除。
        if (text.length === 0) {
            if (!isNew) {
                pushUndoSnapshot(baseSnapshot ?? undefined);
                annotations = annotations.filter((item) => item !== target);
            }
            selectedAnnotation = null;
            render();
            updateChrome();
            return;
        }
        target.text = text;
        if (isNew) {
            pushUndoSnapshot(baseSnapshot ?? undefined);
            annotations.push(target);
        }
        else {
            const changed = !original || JSON.stringify(target) !== JSON.stringify(original);
            if (changed)
                pushUndoSnapshot(baseSnapshot ?? undefined);
        }
        selectedAnnotation = target;
        currentFontSize = target.fontSize;
        currentColor = target.color;
        render();
        updateChrome();
    }
    /** 导出当前选区：可选择是否包含标注、是否仅原始底图。 */
    function exportPngDataURL(includeAnnotations) {
        if (!selection)
            throw new Error('当前没有截图选区');
        const base = ensureBaseCrop();
        const output = document.createElement('canvas');
        output.width = base.width;
        output.height = base.height;
        const outputCtx = output.getContext('2d');
        if (!outputCtx)
            throw new Error('无法创建导出画布');
        outputCtx.drawImage(base, 0, 0);
        if (includeAnnotations && annotations.length > 0) {
            outputCtx.save();
            // 标注按选区原生像素比绘制（Retina 2x / 外接 1x 各自保持清晰）。
            outputCtx.scale(baseCropScale, baseCropScale);
            for (const annotation of annotations)
                drawAnnotation(outputCtx, annotation);
            outputCtx.restore();
        }
        return output.toDataURL('image/png');
    }
    /** 计算当前选区屏幕绝对 DIP 边界。 */
    function currentBounds() {
        if (!selection)
            return { x: originX, y: originY, width: 0, height: 0 };
        return {
            x: Math.round(originX + selection.x),
            y: Math.round(originY + selection.y),
            width: Math.round(selection.width),
            height: Math.round(selection.height)
        };
    }
    /** 结束本次截图：通知 Rust 关闭全部覆盖层窗口。 */
    async function finishSession() {
        try {
            await ztools.finishSession();
        }
        catch {
            /* 忽略关闭异常 */
        }
        // 窗口已被隐藏保留（供下一次截图复用）：停止心跳，并延迟释放大画布/解码缓存，
        // 避免隐藏页面持续占用几十 MB 的 canvas 后备存储；若很快复用会直接 reload 卸载页面。
        if (heartbeatTimer) {
            clearInterval(heartbeatTimer);
            heartbeatTimer = null;
        }
        setTimeout(() => {
            try {
                if (rafId !== null) {
                    cancelAnimationFrame(rafId);
                    rafId = null;
                }
                canvas.width = 0;
                canvas.height = 0;
                fullCanvas.width = 0;
                fullCanvas.height = 0;
                dimCanvas.width = 0;
                dimCanvas.height = 0;
                if (baseCropCanvas) {
                    baseCropCanvas.width = 0;
                    baseCropCanvas.height = 0;
                    baseCropCanvas = null;
                }
                baseCropDataUrl = '';
                baseCropDataUrlKey = '';
                ocrCacheKey = '';
                ocrCacheText = '';
            }
            catch {
                /* 忽略释放异常 */
            }
        }, 400);
    }
    /** 执行复制并关闭覆盖层。 */
    async function handleCopy() {
        if (!selection)
            return;
        try {
            const dataURL = exportPngDataURL(true);
            const ok = await ztools.copyImage(dataURL);
            if (!ok) {
                showToast('复制失败');
                return;
            }
            await finishSession();
        }
        catch (error) {
            showToast(describeError(error, '复制失败'));
        }
    }
    /** 执行保存：弹出保存对话框并写入 PNG 文件。 */
    async function handleSave() {
        if (!selection)
            return;
        try {
            const dataURL = exportPngDataURL(true);
            const fileName = buildScreenshotFileName();
            const pictures = (await ztools.getPath('pictures')) || (await ztools.getPath('home')) || '';
            const separator = ztools.isWindows?.() ? '\\' : '/';
            const defaultPath = pictures ? `${pictures}${separator}${fileName}` : fileName;
            const filePath = await ztools.showSaveDialog({
                title: '保存截图',
                defaultPath,
                filters: [{ name: 'PNG 图片', extensions: ['png'] }]
            });
            if (!filePath)
                return;
            const base64 = dataURL.slice(dataURL.indexOf(',') + 1);
            const result = await ztools.writeFile(filePath, base64, 'base64');
            if (!result?.success) {
                showToast(result?.error || '保存失败');
                return;
            }
            await finishSession();
        }
        catch (error) {
            showToast(describeError(error, '保存失败'));
        }
    }
    /** 执行贴图：请求主进程创建置顶贴图窗口展示当前选区并关闭覆盖层。 */
    async function handlePin() {
        if (!selection)
            return;
        try {
            const dataURL = exportPngDataURL(true);
            const bounds = currentBounds();
            await ztools.createPin(dataURL, {
                x: bounds.x,
                y: bounds.y,
                width: Math.max(1, bounds.width),
                height: Math.max(1, bounds.height)
            });
            await finishSession();
        }
        catch (error) {
            showToast(describeError(error, '贴图失败'));
        }
    }
    /** 执行滚动长截图：把选区交给 Rust 侧模拟滚动并拼接长图。 */
    async function handleLongCapture() {
        if (!selection)
            return;
        try {
            const bounds = currentBounds();
            await ztools.startLongCapture(bounds);
            await finishSession();
        }
        catch (error) {
            showToast(describeError(error, '长截图失败'));
        }
    }
    /** 执行区域录屏：把选区交给 Rust 侧录制。 */
    async function handleRecord() {
        if (!selection)
            return;
        try {
            const bounds = currentBounds();
            await ztools.startRecording(bounds);
            await finishSession();
        }
        catch (error) {
            showToast(describeError(error, '录屏失败'));
        }
    }
    /** 执行文字提取并展示结果面板。 */
    async function handleOcr() {
        if (!selection || ocrLoading || translateLoading)
            return;
        ocrLoading = true;
        translatePanel.classList.add('hidden');
        ocrText.value = '';
        ocrStatus.classList.remove('error');
        ocrStatus.textContent = '正在识别文字…';
        ocrCopy.disabled = true;
        ocrPanel.classList.remove('hidden');
        updateChrome();
        let result;
        try {
            ensureBaseCrop();
            const cacheKey = currentBaseCropKey();
            if (ocrCacheKey === cacheKey) {
                // 同一选区已识别过：冻结画面不变，直接复用结果，避免重复启动 tesseract。
                result = { success: true, text: ocrCacheText, blocks: [] };
            }
            else {
                const recognized = await ztools.ocr(getBaseCropDataUrl(), {});
                const text = recognized?.text || '';
                ocrCacheKey = cacheKey;
                ocrCacheText = text;
                result = { success: true, text, blocks: recognized?.blocks || [] };
            }
        }
        catch (error) {
            result = { success: false, error: describeError(error, '文字提取失败') };
        }
        ocrLoading = false;
        updateChrome();
        if (result.success) {
            ocrText.value = result.text || '';
            ocrText.scrollTop = 0;
            const length = (result.text || '').trim().length;
            ocrStatus.textContent = length > 0 ? `识别完成 · ${length} 个字符` : '未识别到文字';
            ocrCopy.disabled = length === 0;
        }
        else {
            ocrText.value = '';
            ocrStatus.textContent = result.error || '文字提取失败';
            ocrStatus.classList.add('error');
            ocrCopy.disabled = true;
        }
    }
    /** 隐藏 OCR 结果面板。 */
    function closeOcrPanel() {
        ocrPanel.classList.add('hidden');
        ocrLoading = false;
        updateChrome();
    }
    /**
     * 执行快捷翻译：先 OCR 提取选区文字，再按翻译设置（源/密钥/规则）翻译并展示译文。
     * @returns 翻译流程完成后结束的 Promise。
     */
    async function handleTranslate() {
        if (!selection || translateLoading || ocrLoading)
            return;
        translateLoading = true;
        ocrPanel.classList.add('hidden');
        translatePanel.classList.remove('hidden');
        translateSource.textContent = '';
        translateText.value = '';
        translateRoute.textContent = '';
        translateStatus.classList.remove('error');
        translateStatus.textContent = '正在识别文字…';
        translateCopy.disabled = true;
        updateChrome();
        try {
            // 翻译设置与 OCR 无关，提前读取并预热必应会话，与 OCR 并行以缩短首字等待。
            const settings = translateCore.loadSettings();
            if (typeof translateCore.warmup === 'function') {
                void translateCore.warmup(settings);
            }
            ensureBaseCrop();
            const cacheKey = currentBaseCropKey();
            let sourceText;
            if (ocrCacheKey === cacheKey) {
                // 同一选区刚做过文字提取：复用 OCR 结果，省去一次 tesseract 调用。
                sourceText = ocrCacheText.trim();
            }
            else {
                const recognized = await ztools.ocr(getBaseCropDataUrl(), {});
                const text = String(recognized?.text || '');
                ocrCacheKey = cacheKey;
                ocrCacheText = text;
                sourceText = text.trim();
            }
            if (!sourceText) {
                translateStatus.textContent = '未识别到文字';
                return;
            }
            // 原文展示在译文上方，便于核对；翻译使用当前保存的翻译设置。
            translateSource.textContent = sourceText;
            translateStatus.textContent = '正在翻译…';
            const result = await translateCore.translateText(sourceText, settings);
            translateText.value = result.text || '';
            translateText.scrollTop = 0;
            translateRoute.textContent = result.routeLabel || '';
            translateStatus.textContent = result.skip
                ? '原文已是目标语言，无需翻译'
                : `翻译完成 · ${(result.text || '').length} 个字符`;
            translateCopy.disabled = !(result.text || '').trim();
        }
        catch (error) {
            translateText.value = '';
            translateStatus.textContent = describeError(error, '翻译失败');
            translateStatus.classList.add('error');
            translateCopy.disabled = true;
        }
        finally {
            translateLoading = false;
            updateChrome();
        }
    }
    /** 隐藏翻译结果面板。 */
    function closeTranslatePanel() {
        translatePanel.classList.add('hidden');
        translateLoading = false;
        updateChrome();
    }
    // ── 事件绑定 ─────────────────────────────────────────────
    canvas.addEventListener('pointerdown', onPointerDown);
    window.addEventListener('pointermove', onPointerMove);
    window.addEventListener('pointerup', onPointerUp);
    window.addEventListener('pointercancel', onPointerUp);
    // 右键取消入口：与 Esc 同层级（先关结果面板/取消当前工具或选中标注，再结束会话），
    // 避免鼠标操作必须依赖键盘退出；始终阻止系统右键菜单弹出。
    canvas.addEventListener('contextmenu', (event) => {
        event.preventDefault();
        if (!translatePanel.classList.contains('hidden')) {
            closeTranslatePanel();
            document.activeElement?.blur?.();
            return;
        }
        if (!ocrPanel.classList.contains('hidden')) {
            closeOcrPanel();
            document.activeElement?.blur?.();
            return;
        }
        if (activeTool !== null) {
            activeTool = null;
            render();
            return;
        }
        if (selectedAnnotation) {
            selectedAnnotation = null;
            render();
            return;
        }
        void finishSession();
    });
    /**
     * 切换标注工具（工具栏按钮与键盘快捷键共用）：再次点按同一工具则取消。
     * @param tool 工具类型。
     * @returns 无返回值。
     */
    function selectTool(tool) {
        if (editingTextAnnotation)
            commitInlineText(true);
        activeTool = activeTool === tool ? null : tool;
        selectedAnnotation = null;
        render();
    }
    for (const button of toolbarButtons) {
        button.addEventListener('mousedown', (event) => event.preventDefault());
        button.addEventListener('click', () => {
            const tool = button.dataset.tool;
            if (!tool || !SHAPE_TYPES.includes(tool))
                return;
            selectTool(tool);
        });
    }
    for (const dot of colorDots) {
        dot.addEventListener('mousedown', (event) => event.preventDefault());
        dot.addEventListener('click', () => {
            const color = dot.dataset.color;
            if (!color)
                return;
            currentColor = color;
            if (selectedAnnotation &&
                'color' in selectedAnnotation &&
                selectedAnnotation.color !== color) {
                if (selectedAnnotation === editingTextAnnotation) {
                    // 编辑中的文字实时换色，撤销由提交时统一记录。
                    selectedAnnotation.color = color;
                    updateInlineInputMetrics();
                }
                else {
                    pushUndoSnapshot();
                    selectedAnnotation.color = color;
                    render();
                }
            }
            updateChrome();
        });
    }
    for (const widthBtn of widthButtons) {
        widthBtn.addEventListener('mousedown', (event) => event.preventDefault());
        widthBtn.addEventListener('click', () => {
            const width = Number(widthBtn.dataset.width);
            if (!Number.isFinite(width))
                return;
            currentWidth = width;
            if (selectedAnnotation &&
                'strokeWidth' in selectedAnnotation &&
                selectedAnnotation.strokeWidth !== width) {
                pushUndoSnapshot();
                selectedAnnotation.strokeWidth = width;
                render();
            }
            updateChrome();
        });
    }
    fontDec.addEventListener('mousedown', (event) => event.preventDefault());
    fontDec.addEventListener('click', () => adjustFontSize(-FONT_SIZE_STEP));
    fontInc.addEventListener('mousedown', (event) => event.preventDefault());
    fontInc.addEventListener('click', () => adjustFontSize(FONT_SIZE_STEP));
    // 双击已有文字进入编辑；双击序号编辑标签；无工具时双击选区空白处新建文字（其余状态不响应）。
    canvas.addEventListener('dblclick', (event) => {
        if (!selection)
            return;
        if (suppressDblclick) {
            suppressDblclick = false;
            event.preventDefault();
            return;
        }
        if (editingTextAnnotation)
            return;
        if (activeTool !== null && activeTool !== 'text' && activeTool !== 'number')
            return;
        const point = { x: event.clientX, y: event.clientY };
        const local = toLocal(point);
        const hit = hitTestAnnotation(local);
        if (!hit) {
            if (activeTool === null) {
                event.preventDefault();
                beginInlineText(null, local, point);
                updateCanvasCursor(point);
            }
            return;
        }
        if (hit.type === 'text') {
            event.preventDefault();
            beginEditText(hit);
            updateCanvasCursor(point);
            return;
        }
        if (hit.type === 'number') {
            event.preventDefault();
            beginNumberLabelEdit(hit);
            updateCanvasCursor(point);
        }
    });
    lockBtn.addEventListener('click', (event) => {
        event.preventDefault();
        ratioLocked = !ratioLocked;
        updateChrome();
    });
    el('btn-undo').addEventListener('click', () => applyUndo());
    el('btn-redo').addEventListener('click', () => applyRedo());
    el('btn-close').addEventListener('click', () => {
        void finishSession();
    });
    el('btn-save').addEventListener('click', () => {
        void handleSave();
    });
    el('btn-copy').addEventListener('click', () => {
        void handleCopy();
    });
    el('btn-pin').addEventListener('click', () => {
        void handlePin();
    });
    el('btn-ocr').addEventListener('click', () => {
        void handleOcr();
    });
    el('btn-translate').addEventListener('click', () => {
        void handleTranslate();
    });
    el('btn-longcap').addEventListener('click', () => {
        void handleLongCapture();
    });
    el('btn-record').addEventListener('click', () => {
        void handleRecord();
    });
    el('ocr-close').addEventListener('click', () => closeOcrPanel());
    el('translate-close').addEventListener('click', () => closeTranslatePanel());
    ocrCopy.addEventListener('click', async () => {
        const text = ocrText.value;
        if (!text)
            return;
        const ok = await ztools.copyText(text);
        showToast(ok ? '文字已复制' : '复制文字失败');
    });
    translateCopy.addEventListener('click', async () => {
        const text = translateText.value;
        if (!text)
            return;
        const ok = await ztools.copyText(text);
        showToast(ok ? '译文已复制' : '复制译文失败');
    });
    textInput.addEventListener('input', () => handleInlineInput());
    textInput.addEventListener('keydown', (event) => {
        // 中文输入法组合期间的回车用于确认候选词，不提交文字标注。
        if (event.isComposing)
            return;
        if (event.key === 'Enter') {
            event.preventDefault();
            event.stopPropagation();
            commitInlineText(true);
        }
        else if (event.key === 'Escape') {
            event.preventDefault();
            event.stopPropagation();
            commitInlineText(false);
        }
    });
    textInput.addEventListener('blur', () => {
        commitInlineText(true);
    });
    window.addEventListener('keydown', (event) => {
        // 中文输入法组合期间按 Esc 仅取消候选词，不应关闭面板或退出覆盖层。
        if (event.key === 'Escape' && event.isComposing)
            return;
        const target = event.target;
        const isEditable = Boolean(target && (target.tagName === 'INPUT' || target.tagName === 'TEXTAREA'));
        if (event.key === 'Escape') {
            // 行内文字标注的编辑框由它自己的 keydown 处理（取消编辑并 stopPropagation）。
            if (target === textInput)
                return;
            // Esc 必须无条件生效：即使焦点在 OCR / 翻译结果文本框里也要能关闭面板并退出，
            // 否则全屏置顶覆盖层会困住用户（Windows 真实反馈：Esc 退不出，只能重启电脑）。
            event.preventDefault();
            event.stopPropagation();
            if (!translatePanel.classList.contains('hidden')) {
                closeTranslatePanel();
                document.activeElement?.blur?.();
                return;
            }
            if (!ocrPanel.classList.contains('hidden')) {
                closeOcrPanel();
                document.activeElement?.blur?.();
                return;
            }
            if (isEditable) {
                ;
                target.blur();
                return;
            }
            if (activeTool !== null) {
                activeTool = null;
                render();
                return;
            }
            if (selectedAnnotation) {
                selectedAnnotation = null;
                render();
                return;
            }
            void finishSession();
            return;
        }
        if (isEditable)
            return;
        if (event.key === 'Tab' &&
            !selection &&
            hoverCandidates.length > 1 &&
            activeTool === null &&
            !editingTextAnnotation) {
            event.preventDefault();
            cycleHoverCandidate(event.shiftKey ? -1 : 1);
            return;
        }
        if ((event.key === '-' || event.key === '_' || event.key === '=' || event.key === '+') &&
            (activeTool === 'text' || selectedAnnotation?.type === 'text')) {
            event.preventDefault();
            adjustFontSize(event.key === '-' || event.key === '_' ? -FONT_SIZE_STEP : FONT_SIZE_STEP);
            return;
        }
        if (event.key === 'Enter') {
            if (selection &&
                ocrPanel.classList.contains('hidden') &&
                translatePanel.classList.contains('hidden')) {
                event.preventDefault();
                void handleCopy();
            }
            return;
        }
        if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === 'z') {
            event.preventDefault();
            if (event.shiftKey)
                redoBtn.click();
            else
                undoBtn.click();
            return;
        }
        const mod = event.ctrlKey || event.metaKey;
        if (mod && !event.altKey) {
            const key = event.key.toLowerCase();
            if (key === 'c' &&
                selection &&
                ocrPanel.classList.contains('hidden') &&
                translatePanel.classList.contains('hidden')) {
                event.preventDefault();
                void handleCopy();
                return;
            }
            if (key === 's' && selection) {
                event.preventDefault();
                void handleSave();
                return;
            }
            return;
        }
        if (event.altKey)
            return;
        if ((event.key === 'Delete' || event.key === 'Backspace') &&
            selectedAnnotation &&
            !editingTextAnnotation) {
            event.preventDefault();
            pushUndoSnapshot();
            annotations = annotations.filter((item) => item !== selectedAnnotation);
            selectedAnnotation = null;
            render();
            return;
        }
        if (!selection)
            return;
        // 工具快捷键与工具栏 tooltip 一致：R/O/L/A/P/M/T/N 切换工具，1–6 切换颜色。
        const tool = TOOL_SHORTCUTS[event.key.toLowerCase()];
        if (tool) {
            event.preventDefault();
            selectTool(tool);
            return;
        }
        if (event.key.toLowerCase() === 'c') {
            event.preventDefault();
            void handleLongCapture();
            return;
        }
        if (event.key.toLowerCase() === 'v') {
            event.preventDefault();
            void handleRecord();
            return;
        }
        const colorIndex = Number(event.key);
        if (Number.isInteger(colorIndex) && colorIndex >= 1 && colorIndex <= COLOR_COUNT) {
            const dot = colorDots[colorIndex - 1];
            if (dot) {
                event.preventDefault();
                dot.click();
            }
        }
    });
    // 首帧画布内容已由 render() 同步写入；隐藏窗口下 WebView2/WebKitGTK 的
    // requestAnimationFrame 可能不触发，直接通知 Rust 显示窗口，避免白等 150ms 兜底。
    render();
    let readySent = false;
    const signalReady = () => {
        if (readySent)
            return;
        readySent = true;
        window.__ztScreenshotReady = true;
        if (ztools.signalReady)
            void ztools.signalReady();
        log('signal ready sent');
        // 首帧后空闲时预构建智能选区检测器，避免第一次鼠标 hover 时临时计算。
        setTimeout(() => {
            if (!selection && activeTool === null)
                ensurePanelDetector();
        }, 40);
    };
    signalReady();
    // 轻量心跳：页面存活时每 500ms 通知 Rust，卡死时按 Esc 可由 Rust 兜底关闭覆盖层；
    // 结束截图（finishSession）时停止；页面卸载/窗口销毁时也自动回收。
    heartbeatTimer = setInterval(() => {
        ;
        ztools.heartbeat?.();
    }, 500);
}
/**
 * 捕获或初始化失败时展示可读错误，并允许用户点击/Esc 关闭。
 * @param error 失败原因。
 * @returns 无返回值。
 */
function showFatalError(error) {
    console.error('[Screenshot] 初始化失败:', error);
    const message = describeError(error, String(error));
    try {
        ;
        window.__xsnapLog?.('fatal error: ' + message + '\n' + (error instanceof Error ? error.stack : ''));
    }
    catch {
        /* 忽略 */
    }
    const hint = el('hint');
    hint.classList.remove('hidden');
    hint.textContent = `${message} · 点击或按 Esc 关闭`;
    for (const id of ['size-badge', 'toolbar', 'palette', 'ocr-panel', 'translate-panel', 'text-input']) {
        const node = document.getElementById(id);
        if (node)
            node.classList.add('hidden');
    }
    el('canvas').classList.add('hidden');
    const close = () => {
        try {
            void ztools.finishSession();
        }
        catch {
            /* 忽略关闭异常 */
        }
    };
    window.addEventListener('keydown', (event) => {
        if (event.key === 'Escape' || event.key === 'Enter') {
            event.preventDefault();
            close();
        }
    });
    window.addEventListener('pointerdown', close, { once: true });
    window.__ztScreenshotReady = true;
    if (ztools.signalReady)
        void ztools.signalReady();
}
// 启动覆盖层；入口脚本会等待该标记后显示窗口。
void setupSelectMode().catch((error) => showFatalError(error));
