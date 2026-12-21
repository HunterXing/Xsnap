/**
 * 贴图窗口脚本：展示覆盖层注入的图片，支持拖动、关闭与 Esc 关闭。
 */

/**
 * 设置贴图图片与窗口内容尺寸。
 * @param {string} imageDataURL PNG data URL。
 * @param {number} width 期望内容宽度（DIP）。
 * @param {number} height 期望内容高度（DIP）。
 * @returns {void} 无返回值。
 */
window.__setPinImage = function setPinImage(imageDataURL, width, height) {
  const img = document.getElementById('pin-img')
  if (!img) return
  img.src = imageDataURL
  img.style.width = `${Math.max(1, width)}px`
  img.style.height = `${Math.max(1, height)}px`
  document.body.style.width = `${Math.max(1, width)}px`
  document.body.style.height = `${Math.max(1, height)}px`
}

document.getElementById('pin-close').addEventListener('click', () => {
  window.close()
})

window.addEventListener('keydown', (event) => {
  if (event.key === 'Escape') {
    event.preventDefault()
    window.close()
  }
})
