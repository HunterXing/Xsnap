/**
 * 截图智能选区：从冻结画面中检测鼠标所在位置的矩形面板/弹窗/窗口边界。
 * 纯视觉算法（不依赖宿主窗口枚举），对网页弹窗、对话框、卡片与应用窗口都生效；
 * 输出分析分辨率下的矩形候选（由调用方换算为 DIP 坐标），供覆盖层 hover 高亮与点击选中。
 */
(function initPanelDetector(global) {
  'use strict'

  /** 边缘梯度阈值（0-255 亮度差）。 */
  var EDGE_THRESHOLD = 12
  /** 分析分辨率下的最小边线连续长度（像素）。 */
  var DEFAULT_MIN_RUNS = [8, 16, 28]
  /** 分析分辨率下的最小矩形宽高（像素）；分析分辨率约为 DIP 的 1/2。 */
  var MIN_SIZE = 24
  /** 边线端点容差（分析像素），容忍圆角/阴影/描边偏移。 */
  var EDGE_TOLERANCE = 7

  /**
   * 构建面板检测器：一次性计算亮度、横纵边缘与连续边线信息。
   * 逐列/逐行直接写入输出数组（不再为每条边线分配临时数组），单像素数组在尺寸允许时用 Uint16。
   * @param {{width:number,height:number,data:Uint8ClampedArray|number[]}} imageData 分析分辨率 RGBA 像素。
   * @returns {object} 检测器对象，供 detectCandidates 查询。
   */
  function createDetector(imageData) {
    var w = imageData.width | 0
    var h = imageData.height | 0
    var px = imageData.data
    var size = w * h
    var lum = new Float32Array(size)
    var vStrong = new Uint8Array(size)
    var hStrong = new Uint8Array(size)
    // 一次遍历同时算亮度与横纵边缘：水平梯度出现在列边界 x（x-1 与 x 之间）→ 竖直边线；
    // 竖直梯度出现在行边界 y → 水平边线。
    for (var y = 0, p = 0; y < h; y += 1) {
      var row = y * w
      var prev = row - w
      for (var x = 0; x < w; x += 1, p += 4) {
        var idx = row + x
        lum[idx] = 0.299 * px[p] + 0.587 * px[p + 1] + 0.114 * px[p + 2]
        if (x > 0 && Math.abs(lum[idx] - lum[idx - 1]) > EDGE_THRESHOLD) vStrong[idx] = 1
        if (y > 0 && Math.abs(lum[idx] - lum[prev + x]) > EDGE_THRESHOLD) hStrong[idx] = 1
      }
    }
    // 连续段长度/起止都在分析分辨率内，尺寸小于 65536 时 Uint16 足够，内存占用减半。
    var Len = w <= 65535 && h <= 65535 ? Uint16Array : Int32Array
    // 竖直边线：按列做纵向连续段；水平边线：按行做横向连续段。
    // 连续段允许 1 像素断点，且该断点像素计入段内（与旧实现一致）。
    var vLen = new Len(size)
    var vStart = new Len(size)
    var vEnd = new Len(size)
    for (var cx = 1; cx < w - 1; cx += 1) {
      var i = 0
      while (i < h) {
        while (i < h && !vStrong[i * w + cx]) i += 1
        if (i >= h) break
        var start = i
        var last = i
        var j = i
        while (j + 1 < h) {
          if (vStrong[(j + 1) * w + cx]) {
            j += 1
            last = j
          } else if (j + 2 < h && vStrong[(j + 2) * w + cx]) {
            j += 2
            last = j
          } else {
            break
          }
        }
        var runLen = last - start + 1
        for (var k = start; k <= last; k += 1) {
          var at = k * w + cx
          vLen[at] = runLen
          vStart[at] = start
          vEnd[at] = last
        }
        i = last + 1
      }
    }
    var hLen = new Len(size)
    var hStart = new Len(size)
    var hEnd = new Len(size)
    for (var ry = 1; ry < h - 1; ry += 1) {
      var base = ry * w
      var rx = 0
      while (rx < w) {
        while (rx < w && !hStrong[base + rx]) rx += 1
        if (rx >= w) break
        var hStartX = rx
        var hLastX = rx
        var q = rx
        while (q + 1 < w) {
          if (hStrong[base + q + 1]) {
            q += 1
            hLastX = q
          } else if (q + 2 < w && hStrong[base + q + 2]) {
            q += 2
            hLastX = q
          } else {
            break
          }
        }
        var hRunLen = hLastX - hStartX + 1
        for (var k2 = hStartX; k2 <= hLastX; k2 += 1) {
          var at2 = base + k2
          hLen[at2] = hRunLen
          hStart[at2] = hStartX
          hEnd[at2] = hLastX
        }
        rx = hLastX + 1
      }
    }
    return { width: w, height: h, vLen: vLen, vStart: vStart, vEnd: vEnd, hLen: hLen, hStart: hStart, hEnd: hEnd }
  }

  /**
   * 在指定分析坐标处查找候选矩形（内层控件/弹窗优先，外层窗口作为后续候选）。
   * @param {object} det createDetector 返回的检测器。
   * @param {number} cx 分析坐标 X（像素）。
   * @param {number} cy 分析坐标 Y（像素）。
   * @param {{minRuns?:number[],minSize?:number,tolerance?:number}} [options] 可选阈值。
   * @returns {Array<{x:number,y:number,width:number,height:number}>} 按面积升序去重的候选矩形（分析坐标）。
   */
  function detectCandidates(det, cx, cy, options) {
    var w = det.width
    var h = det.height
    var vLen = det.vLen
    var vStart = det.vStart
    var vEnd = det.vEnd
    var hLen = det.hLen
    var hStart = det.hStart
    var hEnd = det.hEnd
    var minRuns = (options && options.minRuns) || DEFAULT_MIN_RUNS
    var minSize = (options && options.minSize) || MIN_SIZE
    var tol = (options && options.tolerance) || EDGE_TOLERANCE
    var found = []
    var rowBase = cy * w
    for (var m = 0; m < minRuns.length; m += 1) {
      var minRun = minRuns[m]
      // 1) 光标所在行向左/向右找最近的竖直长边线。
      var xL = -1
      var xR = -1
      for (var x = cx; x >= 0; x -= 1) {
        if (vLen[rowBase + x] >= minRun) {
          xL = x
          break
        }
      }
      for (var x2 = cx; x2 < w; x2 += 1) {
        if (vLen[rowBase + x2] >= minRun) {
          xR = x2
          break
        }
      }
      if (xL < 0 || xR < 0 || xR - xL < minSize) continue
      var rectWidth = xR - xL
      // 2) 向上/向下找水平长边线，且该边线必须覆盖左右边线（排除正文横线/分隔线）。
      var yT = -1
      var yB = -1
      for (var y = cy; y >= 0; y -= 1) {
        var iT = y * w + cx
        var lenT = hLen[iT]
        if (lenT < minRun || lenT < rectWidth * 0.7) continue
        if (hStart[iT] <= xL + tol && hEnd[iT] >= xR - tol) {
          yT = y
          break
        }
      }
      for (var y2 = cy; y2 < h; y2 += 1) {
        var iB = y2 * w + cx
        var lenB = hLen[iB]
        if (lenB < minRun || lenB < rectWidth * 0.7) continue
        if (hStart[iB] <= xL + tol && hEnd[iB] >= xR - tol) {
          yB = y2
          break
        }
      }
      if (yT < 0 || yB < 0 || yB - yT < minSize) continue
      var rectHeight = yB - yT
      // 3) 校验左右竖直边线贯穿上下边线（矩形闭合）。
      var iL = rowBase + xL
      var iR = rowBase + xR
      var okL =
        vLen[iL] >= minRun &&
        vLen[iL] >= rectHeight * 0.7 &&
        vStart[iL] <= yT + tol &&
        vEnd[iL] >= yB - tol
      var okR =
        vLen[iR] >= minRun &&
        vLen[iR] >= rectHeight * 0.7 &&
        vStart[iR] <= yT + tol &&
        vEnd[iR] >= yB - tol
      if (!okL || !okR) continue
      found.push({ x: xL, y: yT, width: rectWidth, height: rectHeight })
    }
    // 去重并按面积升序（内层弹窗/控件优先；外层窗口作为后续 Tab 候选）。
    var unique = []
    var seen = {}
    for (var i = 0; i < found.length; i += 1) {
      var r = found[i]
      var key = r.x + ',' + r.y + ',' + r.width + ',' + r.height
      if (seen[key]) continue
      seen[key] = 1
      unique.push(r)
    }
    unique.sort(function (a, b) {
      return a.width * a.height - b.width * b.height
    })
    return unique
  }

  global.ZToolsPanelDetector = {
    createDetector: createDetector,
    detectCandidates: detectCandidates,
    EDGE_THRESHOLD: EDGE_THRESHOLD
  }
})(typeof window !== 'undefined' ? window : globalThis)
