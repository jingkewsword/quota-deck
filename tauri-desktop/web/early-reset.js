'use strict'

;(() => {
  const minute = 60000
  const day = 1440 * minute
  const pad = n => String(n).padStart(2, '0')
  const regions = ['local', 'America/Los_Angeles', 'America/New_York', 'America/Chicago',
    'America/Denver', 'Europe/London', 'Europe/Berlin', 'Asia/Shanghai', 'Asia/Tokyo', 'Asia/Kolkata', 'Australia/Sydney']
  const offsets = new Map()
  for (let n = -720; n <= 840; n += 15) {
    const label = n === 0 ? 'UTC' : 'UTC' + (n < 0 ? '-' : '+') + pad(Math.floor(Math.abs(n) / 60)) + ':' + pad(Math.abs(n) % 60)
    offsets.set(label, n)
  }
  const strings = {
    zh: {
      add:'添加提前重置', edit:'修改提前重置', remove:'移除提前重置', save:'保存', cancel:'取消',
      early:'提前重置', natural:'自然重置', local:'本地', time:'公告日期和时间', zone:'时区',
      zones:['本机时区','美西 · 洛杉矶','美东 · 纽约','美国中部 · 芝加哥','美国山区 · 丹佛','伦敦','柏林','上海','东京','新德里','悉尼'],
      gap:'此时间不存在，请检查夏令时或日期', fold:'此时间出现两次，请选择本地时间',
      invalid:'请选择自然重置前的未来时间', changed:'账号或周期已变，请重新打开菜单',
      countdown:ms => window.QuotaFormat.formatCountdown(ms) + '后提前重置'
    },
    en: {
      add:'Add early reset', edit:'Edit early reset', remove:'Remove early reset', save:'Save', cancel:'Cancel',
      early:'Early reset', natural:'Scheduled reset', local:'Local', time:'Announcement date and time', zone:'Time zone',
      zones:['Local time zone','US Pacific · Los Angeles','US Eastern · New York','US Central · Chicago','US Mountain · Denver','London','Berlin','Shanghai','Tokyo','New Delhi','Sydney'],
      gap:'Invalid or skipped time', fold:'Repeated time. Choose local time',
      invalid:'Choose a future time before the scheduled reset', changed:'Account or cycle changed. Reopen the menu',
      countdown:ms => 'Early reset in ' + (ms >= day ? Math.floor(ms/day)+'d ' : '') +
        Math.floor(ms/3600000)%24 + 'h ' + pad(Math.floor(ms/minute)%60) + 'm'
    }
  }
  const text = strings[globalThis.document?.documentElement?.lang?.split('-')[0]] || strings.zh
  const formatters = new Map()
  function wall(at, zone) {
    if (offsets.has(zone)) return new Date(at + offsets.get(zone)*minute).toISOString().slice(0,16)
    const id = zone === 'local' ? Intl.DateTimeFormat().resolvedOptions().timeZone : zone
    if (!formatters.has(id)) formatters.set(id, new Intl.DateTimeFormat('en-GB', {
      timeZone:id, year:'numeric', month:'2-digit', day:'2-digit', hour:'2-digit', minute:'2-digit', hourCycle:'h23'
    }))
    const p = Object.fromEntries(formatters.get(id).formatToParts(at).map(x => [x.type,x.value]))
    return p.year+'-'+p.month+'-'+p.day+'T'+p.hour+':'+p.minute
  }
  // Round-trip both offsets around the target date. Gaps yield zero matches, folds yield two.
  function candidates(value, zone) {
    if (!/^\d{4}-\d\d-\d\dT\d\d:\d\d$/.test(value) || !(regions.includes(zone) || offsets.has(zone))) return []
    const utc = Date.parse(value+'Z')
    if (!Number.isFinite(utc) || new Date(utc).toISOString().slice(0,16)!==value) return []
    const matches = new Set()
    for (const sample of [utc-day, utc, utc+day]) {
      const at = utc - (Date.parse(wall(sample,zone)+'Z') - sample)
      if (wall(at,zone) === value) matches.add(at)
    }
    return [...matches].sort((a,b)=>a-b)
  }
  function valid(entry, end, now) {
    return Number.isSafeInteger(end) && end-day*7 <= now && entry?.end === end &&
      Number.isSafeInteger(entry.at) && entry.at > now && entry.at < end &&
      (regions.includes(entry.zone) || offsets.has(entry.zone))
  }
  function editor(entry, end, commit) {
    const dialog = document.createElement('dialog')
    dialog.id = 'early-editor'
    dialog.innerHTML = '<form><strong></strong><select name="zone"></select><input required type="datetime-local" name="time"><select name="fold" hidden></select><output aria-live="polite"></output><div><button type="button"></button><button type="submit"></button></div></form>'
    const form = dialog.querySelector('form')
    const {zone,time,fold} = form.elements
    const output = form.querySelector('output')
    form.querySelector('strong').textContent = entry ? text.edit : text.add
    form.querySelector('button').textContent = text.cancel
    form.querySelector('button').onclick = () => dialog.close()
    const save = form.querySelector('[type=submit]')
    save.textContent = text.save
    zone.setAttribute('aria-label',text.zone)
    time.setAttribute('aria-label',text.time)
    fold.setAttribute('aria-label',text.fold)
    regions.forEach((id,i)=>zone.add(new Option(text.zones[i],id)))
    for (const id of offsets.keys()) zone.add(new Option(id,id))
    zone.value = entry?.zone || 'local'
    const tomorrow = new Date()
    tomorrow.setDate(tomorrow.getDate()+1)
    tomorrow.setHours(8,0,0,0)
    time.value = wall(entry?.at ?? +tomorrow,zone.value)
    const local = at => wall(at,'local').replace('T',' ')
    function update(selected) {
      const times = candidates(time.value, zone.value)
      fold.hidden = times.length < 2
      fold.replaceChildren()
      if (!fold.hidden) {
        fold.add(new Option(text.fold,''))
        for (const at of times) fold.add(new Option(local(at)+' · '+wall(at,'UTC').slice(-5)+' UTC',String(at)))
        fold.value = selected ? String(selected) : ''
      }
      const at = fold.hidden ? times[0] : Number(fold.value)
      const next = {at, zone:zone.value, end}
      save.disabled = !valid(next,end,Date.now())
      output.textContent = !times.length ? text.gap : !at ? text.fold :
        text.local+' '+local(at)+(save.disabled ? ' · '+text.invalid : '')
      return next
    }
    zone.onchange = time.oninput = () => update()
    fold.onchange = () => update(fold.value)
    form.onsubmit = event => {
      event.preventDefault()
      const next = update(fold.value)
      if (save.disabled) return
      if (commit(next)) dialog.close()
      else output.textContent = text.changed
    }
    dialog.addEventListener('keydown', event=>event.stopPropagation())
    dialog.addEventListener('contextmenu', event=>event.stopPropagation())
    dialog.onclose = () => dialog.remove()
    document.body.append(dialog)
    update(entry?.at)
    dialog.showModal()
  }

  function create(saved, changed) {
    const records = new Map(Object.entries(saved || {}).filter(([id,v]) =>
      /^[a-f0-9]{64}$/.test(id) && valid(v,v?.end,Date.now()))
      .map(([id,{at,zone,end}]) => [id,{at,zone,end}]))
    let key, end, timer
    const current = () => valid(records.get(key),end,Date.now()) ? records.get(key) : null
    function arm() {
      clearTimeout(timer)
      const entry = current()
      if (!entry) return
      timer = setTimeout(() => {
        if (current()) return arm()
        records.delete(key)
        changed()
      },entry.at-Date.now())
    }
    function bind(id, data) {
      key = typeof id === 'string' && /^[a-f0-9]{64}$/.test(id) ? id : null
      end = data?.windows?.find(w=>w.periodMs === 7*day)?.resetAt
      if (Number.isSafeInteger(end) && !current()) records.delete(key)
      arm()
    }
    function actions(item, show) {
      const owner = key, cycle = end, entry = current()
      const enabled = !!key && Number.isSafeInteger(end) && end > Date.now() && end-7*day <= Date.now()
      const commit = next => {
        if (owner !== key || cycle !== end || current() !== entry) return false
        if (next) records.set(key,next)
        else records.delete(key)
        arm()
        changed()
        return true
      }
      const menu = [item('earlyEdit',(entry ? text.edit : text.add)+'…',()=>{
        show()
        if (!document.getElementById('early-editor')) editor(entry,cycle,commit)
      },enabled)]
      if (entry) menu.push(item('earlyRemove',text.remove,()=>commit(null)))
      return menu
    }
    const advice = () => {
      const entry = current()
      return entry ? {owner:key, at:entry.at, end:entry.end} : null
    }
    return {bind, current, advice, actions, serialize:()=>Object.fromEntries(
      [...records].filter(([,entry])=>entry.at > Date.now()))}
  }

  function draw(node, state, now) {
    const at = state.earlyResetAt
    const end = Number(node.dataset.resetAt)
    if (!(at > now && at < end) || !node.dataset.earlyWeek) return
    const meta = node.querySelector('.window-meta')
    const local = window.QuotaFormat.formatDateTime
    meta.classList.add('early')
    meta.dataset.tooltip = text.early+' '+local(at)+' · '+text.natural+' '+local(end)
    meta.firstChild.textContent = text.countdown(at-now)
    meta.lastChild.textContent = local(at)
    const row = node.querySelector('.bar-resets')
    const start = end-7*day
    const limit = Number(node.dataset.creditEnd) || end
    if (!row || at > limit) return
    const marker = document.createElementNS('http://www.w3.org/2000/svg','svg')
    marker.setAttribute('class','bar-reset early-marker')
    marker.setAttribute('viewBox','0 0 12 12')
    marker.innerHTML = '<path d="M6 1.4 10.6 6 6 10.6 1.4 6Z"/>'
    marker.dataset.tooltip = text.early+' '+local(at)
    marker.style.left = (at-start)/(limit-start)*100+'%'
    row.append(marker)
  }
  function fit() {
    for (const meta of document.querySelectorAll('#cards .window-meta.early')) {
      const marker = meta.parentNode.querySelector('.early-marker')
      if (marker) {
        const row = marker.parentNode
        let near = false
        for (const other of row.children) {
          if (other === marker) continue
          const distance = Math.abs(parseFloat(marker.style.left)-parseFloat(other.style.left))*row.clientWidth/100
          other.classList.toggle('near', distance < 11)
          near ||= distance < 11
        }
        marker.classList.toggle('near',near)
      }
      meta.style.removeProperty('--fit-size')
      if (meta.scrollWidth > meta.clientWidth && meta.clientWidth > 8) {
        const factor = (meta.clientWidth-8)/(meta.scrollWidth-8)
        meta.style.setProperty('--fit-size',Math.floor(parseFloat(getComputedStyle(meta).fontSize)*factor*10)/10+'px')
      }
    }
  }
  const api = {create, wall, candidates, valid, draw, fit, strings, text}
  if (typeof module !== 'undefined') module.exports = api
  else {
    window.earlyReset = api
    window.addEventListener('resize',fit)
  }
})()
