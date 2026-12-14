;(function (root, factory) {
  if (typeof module === 'object' && module.exports) module.exports = factory()
  else root.QuotaLayout = factory()
})(typeof globalThis !== 'undefined' ? globalThis : this, function () {
  const MIN_WIDTH = 260
  const MIN_HEIGHT = 180
  const DEFAULT_WIDTH = 400
  const DEFAULT_HEIGHT = 360
  const EDGE_LENGTH = { min: 80, sliderMax: 400, max: Number.MAX_SAFE_INTEGER, initial: 96, unit: 'px', hint: '左右贴边时调节高度，上下贴边时调节宽度。可输入超过 400 px 的整数，实际长度不超过屏幕可用范围。' }

  function normalizeEdgeLength(value, fallback = EDGE_LENGTH.initial) {
    return Number.isInteger(value) && value >= EDGE_LENGTH.min && value <= EDGE_LENGTH.max ? value : fallback
  }

  function resizeBounds(start, edge, dx, dy, workArea) {
    let left = start.x
    let top = start.y
    let right = start.x + start.width
    let bottom = start.y + start.height
    if (edge.includes('w')) left = Math.min(right - MIN_WIDTH, Math.max(workArea.x, left + dx))
    if (edge.includes('n')) top = Math.min(bottom - MIN_HEIGHT, Math.max(workArea.y, top + dy))
    if (edge.includes('e')) {
      right = Math.max(left + MIN_WIDTH, Math.min(workArea.x + workArea.width, right + dx))
    }
    if (edge.includes('s')) {
      bottom = Math.max(top + MIN_HEIGHT, Math.min(workArea.y + workArea.height, bottom + dy))
    }
    return { x: left, y: top, width: right - left, height: bottom - top }
  }

  function restoreBounds(value, workAreas) {
    const fallback = workAreas[0]
    const width = Math.min(
      fallback.width,
      Math.max(MIN_WIDTH, Math.round(Number.isFinite(value?.width) ? value.width : DEFAULT_WIDTH))
    )
    const height = Math.min(
      fallback.height,
      Math.max(MIN_HEIGHT, Math.round(Number.isFinite(value?.height) ? value.height : DEFAULT_HEIGHT))
    )
    // 默认落在主工作区右下角，避开常见的顶部常驻栏。
    const x = Number.isFinite(value?.x)
      ? Math.round(value.x)
      : fallback.x + fallback.width - width - 24
    const y = Number.isFinite(value?.y)
      ? Math.round(value.y)
      : fallback.y + fallback.height - height - 24
    const area = workAreas.find(
      (item) =>
        x >= item.x &&
        y >= item.y &&
        x + width <= item.x + item.width &&
        y + height <= item.y + item.height
    )
    return area
      ? { x, y, width, height }
      : {
          x: Math.max(fallback.x, Math.min(x, fallback.x + fallback.width - width)),
          y: Math.max(fallback.y, Math.min(y, fallback.y + fallback.height - height)),
          width,
          height
        }
  }

  function moveBounds(start, dx, dy, areas) {
    const proposed = { x: start.x + dx, y: start.y + dy, width: start.width, height: start.height }
    const centerX = proposed.x + start.width / 2
    const centerY = proposed.y + start.height / 2
    const closest = [...areas].sort((a, b) => {
      const distance = (area) =>
        Math.hypot(
          centerX - Math.max(area.x, Math.min(centerX, area.x + area.width)),
          centerY - Math.max(area.y, Math.min(centerY, area.y + area.height))
        )
      return distance(a) - distance(b)
    })[0]
    // 拖出屏幕时仍保留一条可抓回的边缘。
    proposed.x = Math.max(
      closest.x - start.width + 32,
      Math.min(proposed.x, closest.x + closest.width - 32)
    )
    proposed.y = Math.max(closest.y, Math.min(proposed.y, closest.y + closest.height - 32))
    return proposed
  }

  // 所有坐标均为工作区内的 DIP，副屏坐标可以为负。角落优先吸附到指针更近的一边。
  function dockEdge(bounds, area, point) {
    const right = area.x + area.width
    const bottom = area.y + area.height
    const edges = [
      ['left', bounds.x - area.x, Math.abs(point.x - area.x)],
      ['right', right - bounds.x - bounds.width, Math.abs(point.x - right)],
      ['top', bounds.y - area.y, Math.abs(point.y - area.y)],
      ['bottom', bottom - bounds.y - bounds.height, Math.abs(point.y - bottom)]
    ]
    return edges.filter(([, gap]) => gap <= 12).sort((a, b) => a[2] - b[2])[0]?.[0] ?? null
  }

  function dockBounds(bounds, area, edge, length) {
    if (!['left', 'right', 'top', 'bottom'].includes(edge)) return null
    const vertical = edge === 'left' || edge === 'right'
    const full = restoreBounds(bounds, [area])
    const size = normalizeEdgeLength(length)
    const width = vertical ? 44 : Math.min(size, area.width)
    // Windows 可能强制最小窗口高度为 39 DIP，横条保留 32 DIP 可见高度。
    const height = vertical ? Math.min(size, area.height) : 40
    if (vertical) full.x = edge === 'left' ? area.x : area.x + area.width - full.width
    else full.y = edge === 'top' ? area.y : area.y + area.height - full.height
    // 短窗口配长贴边条时，沿工作区边缘平移，避免两端越界。
    const center = (start, span, size, min, available) =>
      Math.max(min, Math.min(start + Math.round((span - size) / 2), min + available - size))
    const x = vertical ? (edge === 'left' ? area.x : area.x + area.width - width)
      : center(full.x, full.width, width, area.x, area.width)
    const y = vertical ? center(full.y, full.height, height, area.y, area.height)
      : (edge === 'top' ? area.y : area.y + area.height - height)
    return { edge, full, tab: { x, y, width, height } }
  }

  function containsPoint(bounds, point) {
    return point.x >= bounds.x && point.x < bounds.x + bounds.width &&
      point.y >= bounds.y && point.y < bounds.y + bounds.height
  }

  return { MIN_WIDTH, MIN_HEIGHT, DEFAULT_WIDTH, DEFAULT_HEIGHT, moveBounds, resizeBounds, restoreBounds, dockEdge, dockBounds, containsPoint, EDGE_LENGTH, normalizeEdgeLength }
})
