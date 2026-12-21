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
   * 计算连续边缘线段信息（允许 1 像素断点）。
   * @param {Uint8Array} strong 强边缘标记（按行的顺序，长度 length）。
   * @param {number} length 线段总长。
   * @returns {{len: Int32Array, start: Int32Array, end: Int32Array}} 每个位置所在线段的长度与起止。
   */
  function buildRuns(strong, length) {
    var lens = new Int32Array(length)
    var starts = new Int32Array(length)
    var ends = new Int32Array(length)
    var i = 0
    while (i < length) {
      while (i < length && !strong[i]) i += 1
      if (i >= length) break
      var start = i
      var last = i
      var j = i
      while (j + 1 < length) {
        if (strong[j + 1]) {
          j += 1
          last = j
        } else if (j + 2 < length && strong[j + 2]) {
          j += 2
          last = j
        } else {
          break
        }
      }
      var runLen = last - start + 1
      for (var k = start; k <= last; k += 1) {
        lens[k] = runLen
        starts[k] = start
        ends[k] = last
      }
      i = last + 1
    }
    return { len: lens, start: starts, end: ends }
  }

  /**
   * 构建面板检测器：一次性计算亮度、横纵边缘与连续边线信息。
   * @param {{width:number,height:number,data:Uint8ClampedArray|number[]}} imageData 分析分辨率 RGBA 像素。
   * @returns {object} 检测器对象，供 detectCandidates 查询。
   */
  function createDetector(imageData) {
    var w = imageData.width | 0
    var h = imageData.height | 0
    var px = imageData.data
    var lum = new Float32Array(w * h)
    for (var i = 0, p = 0; i < w * h; i += 1, p += 4) {
      lum[i] = 0.299 * px[p] + 0.587 * px[p + 1] + 0.114 * px[p + 2]
    }
    // 水平梯度出现在列边界 x（x-1 与 x 之间）→ 竖直边线；竖直梯度出现在行边界 y → 水平边线。
    var vStrong = new Uint8Array(w * h)
    var hStrong = new Uint8Array(w * h)
    for (var y = 0; y < h; y += 1) {
      var row = y * w
      for (var x = 1; x < w; x += 1) {
        if (Math.abs(lum[row + x] - lum[row + x - 1]) > EDGE_THRESHOLD) vStrong[row + x] = 1
      }
    }
    for (var yy = 1; yy < h; yy += 1) {
      var row2 = yy * w
      var prev = row2 - w
      for (var xx = 0; xx < w; xx += 1) {
        if (Math.abs(lum[row2 + xx] - lum[prev + xx]) > EDGE_THRESHOLD) hStrong[row2 + xx] = 1
      }
    }
    // 竖直边线：按列做纵向连续段；水平边线：按行做横向连续段。
    var vLen = new Int32Array(w * h)
    var vStart = new Int32Array(w * h)
    var vEnd = new Int32Array(w * h)
    var colStrong = new Uint8Array(h)
    for (var cx = 1; cx < w - 1; cx += 1) {
      for (var cy = 0; cy < h; cy += 1) colStrong[cy] = vStrong[cy * w + cx]
      var runsV = buildRuns(colStrong, h)
      for (var cy2 = 0; cy2 < h; cy2 += 1) {
        var idx = cy2 * w + cx
        vLen[idx] = runsV.len[cy2]
        vStart[idx] = runsV.start[cy2]
        vEnd[idx] = runsV.end[cy2]
      }
    }
    var hLen = new Int32Array(w * h)
    var hStart = new Int32Array(w * h)
    var hEnd = new Int32Array(w * h)
    var rowStrong = new Uint8Array(w)
    for (var ry = 1; ry < h - 1; ry += 1) {
      for (var rx = 0; rx < w; rx += 1) rowStrong[rx] = hStrong[ry * w + rx]
      var runsH = buildRuns(rowStrong, w)
      for (var rx2 = 0; rx2 < w; rx2 += 1) {
        var idx2 = ry * w + rx2
        hLen[idx2] = runsH.len[rx2]
        hStart[idx2] = runsH.start[rx2]
        hEnd[idx2] = runsH.end[rx2]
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
    var minRuns = (options && options.minRuns) || DEFAULT_MIN_RUNS
    var minSize = (options && options.minSize) || MIN_SIZE
    var tol = (options && options.tolerance) || EDGE_TOLERANCE
    var found = []
    for (var m = 0; m < minRuns.length; m += 1) {
      var minRun = minRuns[m]
      // 1) 光标所在行向左/向右找最近的竖直长边线。
      var xL = -1
      var xR = -1
      for (var x = cx; x >= 0; x -= 1) {
        if (det.vLen[cy * w + x] >= minRun) {
          xL = x
          break
        }
      }
      for (var x2 = cx; x2 < w; x2 += 1) {
        if (det.vLen[cy * w + x2] >= minRun) {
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
        var lenT = det.hLen[iT]
        if (lenT < minRun || lenT < rectWidth * 0.7) continue
        if (det.hStart[iT] <= xL + tol && det.hEnd[iT] >= xR - tol) {
          yT = y
          break
        }
      }
      for (var y2 = cy; y2 < h; y2 += 1) {
        var iB = y2 * w + cx
        var lenB = det.hLen[iB]
        if (lenB < minRun || lenB < rectWidth * 0.7) continue
        if (det.hStart[iB] <= xL + tol && det.hEnd[iB] >= xR - tol) {
          yB = y2
          break
        }
      }
      if (yT < 0 || yB < 0 || yB - yT < minSize) continue
      var rectHeight = yB - yT
      // 3) 校验左右竖直边线贯穿上下边线（矩形闭合）。
      var iL = cy * w + xL
      var iR = cy * w + xR
      var okL =
        det.vLen[iL] >= minRun &&
        det.vLen[iL] >= rectHeight * 0.7 &&
        det.vStart[iL] <= yT + tol &&
        det.vEnd[iL] >= yB - tol
      var okR =
        det.vLen[iR] >= minRun &&
        det.vLen[iR] >= rectHeight * 0.7 &&
        det.vStart[iR] <= yT + tol &&
        det.vEnd[iR] >= yB - tol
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
