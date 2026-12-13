'use strict'

const { MIN_HEIGHT, MIN_WIDTH } = require('./layout.js')

// Electron window bounds are in DIP. CSS pixels already account for the display scale.
function fitBounds(bounds, area, measured, zoom) {
  const { height, viewportWidth, viewportHeight } = measured ?? {}
  if (![height, viewportWidth, viewportHeight].every(n => Number.isSafeInteger(n) && n > 0) ||
      bounds.width < MIN_WIDTH || bounds.height < MIN_HEIGHT ||
      Math.abs(viewportWidth * zoom - bounds.width) > Math.ceil(zoom) ||
      Math.abs(viewportHeight * zoom - bounds.height) > Math.ceil(zoom)) return null
  const target = Math.max(MIN_HEIGHT, Math.min(Math.ceil(height * zoom), Math.floor(area.height * 0.75)))
  if (target === bounds.height) return null
  const y = Math.max(area.y, Math.min(bounds.y, area.y + area.height - target))
  return { ...bounds, y, height: target }
}

module.exports = { fitBounds }
