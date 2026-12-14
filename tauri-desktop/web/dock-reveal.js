'use strict'

;(() => {
  const host = window.__TAURI__.window.getCurrentWindow()
  const tab = document.getElementById('edge-tab')
  const surface = document.getElementById('surface')
  const exits = { left:'-110% 0', right:'110% 0', top:'0 -110%', bottom:'0 110%' }
  const nextFrame = () => new Promise(resolve => requestAnimationFrame(resolve))
  const motion = () => !matchMedia('(prefers-reduced-motion: reduce)').matches && tab.animate
  const acknowledge = (action,reveal) => window.__TAURI__.core.invoke('dock_widget',{action,enabled:true,reveal})
    .catch(() => {}) // The native watchdog also releases stalled transitions.
  let active

  function cancel() {
    active?.animation?.cancel()
    active = null
  }

  // Called synchronously by the renderer, after it applies the folded class.
  // Use the native resize acknowledgement, not an estimate of the CSS duration.
  window.quotaDockTab = async (edge,folded,collapse) => {
    const returning = active?.collapsing && folded && collapse == null
    cancel()
    tab.hidden = !folded || collapse != null
    if (!folded) return
    const step = active = {collapsing:collapse != null}
    if (step.collapsing) {
      const slide = surface.getAnimations().find(a => a.transitionProperty === 'transform')
      if (slide) await slide.finished.catch(() => {})
      await nextFrame()
      await nextFrame()
      if (active === step) await acknowledge('collapsed',collapse)
    } else if (returning && exits[edge] && motion()) {
      step.animation = tab.animate({translate:[exits[edge],'0 0']}, {
        duration:120, easing:'cubic-bezier(.2,.75,.35,1)', fill:'backwards'
      })
    }
  }
  host.listen('quota-dock-reveal', async ({payload:reveal}) => {
    // A click can interrupt the entrance. Start from its current offset rather
    // than jumping back to the fully visible position for a frame.
    const start = active?.animation && !tab.hidden ? getComputedStyle(tab).translate : '0 0'
    cancel()
    const step = active = {}
    const exit = exits[document.body.dataset.dock]
    if (exit && !tab.hidden) {
      if (motion()) {
        // Individual translate preserves the perpendicular centering transform.
        step.animation = tab.animate({translate:[start,exit]}, {
          duration:110, easing:'cubic-bezier(.45,0,.8,.55)', fill:'forwards'
        })
        try { await step.animation.finished } catch { /* dock changed */ }
      }
      if (active !== step) return
      tab.hidden = true
      // Present one completely transparent frame *before* native bounds grow.
      await nextFrame()
      await nextFrame()
    }
    if (active !== step) return
    await acknowledge('revealed',reveal)
  })
})()
