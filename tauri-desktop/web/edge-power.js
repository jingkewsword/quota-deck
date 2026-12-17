'use strict'

;(() => {
  // Draw along the time axis. CSS turns the entire instrument, including the
  // original midnight ticks and cursor, to face the selected screen edge.
  let canvas, ctx
  const green = ['#086921','#1fe52d','#a4ff76','#38ff3c','#12bd1e','#075e12']
  const amber = ['#a74904','#ffad09','#fff9a3','#ffe337','#e99408','#893b02']
  const red   = ['#800b09','#ec2113','#ff9180','#ff3820','#c1160b','#6b0906']
  const idle  = ['#1c2226','#323a40','#586169','#414a50','#30373b','#1a1e20']
  const brass = ['#754611','#d99a32','#fff7be','#ffe087','#c58b31','#714413']
  const rect = (x,y,w,h,color) => {
    ctx.fillStyle = color
    ctx.fillRect(x,y,w,h)
  }
  function rib(x, width, colors) {
    // An off-centre reflection and a dark return edge give each lamp a round face.
    const cuts = [2,3,5,7,9,12,14]
    colors.forEach((color,i) => rect(x,cuts[i],width,cuts[i+1]-cuts[i],color))
  }
  function paint(used) {
    const length = canvas.width - 10
    rect(0,0,canvas.width,16,'#0b0c09')
    rect(1,0,canvas.width-2,1,'#937443')
    rect(1,15,canvas.width-2,1,'#5d4a29')
    for (const x of [1,length+6]) {
      rib(x,3,brass)
      rect(x,1,3,1,'#ffdf81')
      rect(x,14,3,1,'#95621d')
      rect(x+2,2,1,12,'#31190080')
    }
    // Whole pixels, four equal banks. Keep both endpoints free of warning lamps.
    const count = Math.max(4, 4 * Math.round(length / 12))
    // Reserve one lamp at each end until the quota is truly full or empty.
    const boundary = used > 0 && used < 100
      ? Math.max(1, Math.min(count - 1, used * count / 100))
      : used * count / 100
    const band = Math.min(count / 28, boundary, count - boundary)
    for (let i=0; i<count; i++) {
      const x = Math.round(i * length / count)
      const width = Math.round((i+1) * length / count) - x - 1
      const distance = i + 0.5 - boundary
      const warning = i > 0 && i < count-1 && Math.abs(distance) < band
      const color = used == null ? idle : warning ? amber : distance < 0 ? red : green
      rib(5+x,width,color)
      if (width > 1) rect(5+x,2,1,12,'#00000036')
    }
    // The middle lug is wider. Each turns gold as consumption passes it.
    for (const q of [25,50,75]) {
      const x = 5 + Math.round(length*q/100)
      const r = q === 50 ? 2 : 1
      rect(x-r-1,0,2*r+3,4,'#17140e')
      rect(x-r,0,2*r+1,3,used >= q ? '#ffcd45' : '#a09c88')
      rect(x-r,0,2*r+1,1,used >= q ? '#fffaba' : '#e6dfc9')
    }
  }

  let shown = null, target = null, frame
  window.quotaPowerMeter = (meter, used) => {
    if (!canvas) {
      canvas = document.createElement('canvas')
      ctx = canvas.getContext('2d')
    }
    const width = meter.clientWidth + 10
    const resized = canvas.width !== width || canvas.height !== 16
    meter.prepend(canvas)
    if (!resized && used === target) return
    cancelAnimationFrame(frame)
    target = used
    if (resized) {
      canvas.width = width
      canvas.height = 16
    }
    if (resized || shown == null || used == null || matchMedia('(prefers-reduced-motion: reduce)').matches) {
      shown = used
      paint(shown)
      return
    }
    // Animate readings only. The clock can update its own cursor without
    // restarting the sweep, and a quiet desktop needs no animation timer.
    const from = shown, start = performance.now()
    function sweep(now) {
      const t = Math.min(1, Math.max(0, (now-start)/420))
      shown = from + (used-from) * t
      paint(shown)
      if (t < 1) frame = requestAnimationFrame(sweep)
    }
    frame = requestAnimationFrame(sweep)
  }

  // Coupons can outlive this week. Use the nearest future expiry, independent
  // of the chart view. Stop ticking once the tab is hidden.
  let timer, readout
  const two = n => String(n).padStart(2,'0')
  window.quotaCreditTimer = function update(tab, data, now, caption) {
    clearTimeout(timer)
    const dates = data?.credits > 0 && Array.isArray(data.creditExpiries) ? data.creditExpiries : []
    const next = Math.min(...dates.filter(t => Number.isFinite(t) && t > now))
    if (tab.hidden || !Number.isFinite(next)) {
      readout?.remove()
      readout = null
      tab.setAttribute('aria-label',caption)
      return
    }
    if (!readout) {
      readout = document.createElement('span')
      readout.className = 'edge-credit'
      readout.setAttribute('aria-hidden','true')
      tab.append(readout)
    }
    const left = next - now
    const days = Math.floor(left / 86400000)
    const seconds = days ? Math.floor(left / 1000) : Math.ceil(left / 1000)
    const h = two(Math.floor(seconds / 3600) - days * 24)
    const m = two(Math.floor(seconds / 60) % 60)
    const s = two(seconds % 60)
    const parts = days ? [days+'天',h+'时',m+'分'] : [h+'时',m+'分',s+'秒']
    const vertical = ['left','right'].includes(document.body.dataset.dock)
    readout.dataset.urgent = String(!days)
    readout.textContent = vertical ? parts.join('\n') : days ? parts[0]+parts[1] : [h,m,s].join(':')
    tab.setAttribute('aria-label','重置券还有'+parts.join('')+'到期，'+caption)
    const delay = days ? left % 60000 + 1 : (left-1) % 1000 + 1
    timer = setTimeout(() => update(tab,data,Date.now(),caption), delay)
  }
})()
