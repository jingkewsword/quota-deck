'use strict'

const percent = n => Number.isFinite(n) ? n.toFixed(2) + '%' : '—'
const pad = n => String(n).padStart(2,'0')
function timestamp(ms) {
  const d = new Date(ms)
  return pad(d.getMonth()+1)+'-'+pad(d.getDate())+' '+pad(d.getHours())+':'+pad(d.getMinutes())
}
const palette = {
  light:{panel:'#ffffff', ink:'#151d2c', muted:'#526174', grid:'#e1e7ed', balance:'#087853', rate:'#1763ba'},
  dark:{panel:'#20242b', ink:'#f4f4f5', muted:'#a9b5c5', grid:'#373e48', balance:'#56dda1', rate:'#7dbbff'}
}
const chartHeight = 105
const seriesNames = {balance:'余额',rate:'消耗速率'}

function cycleInfo(c) {
  const from = timestamp(c.windowStart)
  const to = c.windowEnd == null ? null : timestamp(c.windowEnd)
  const closed = c.endKind==='early' || c.endKind==='scheduled'
  const minutes = closed ? Math.max(0, Math.floor((c.windowEnd-c.windowStart)/60000)) : 0
  const duration = [Math.floor(minutes/1440)+'天',Math.floor(minutes%1440/60)+'小时',minutes%60+'分']
    .filter(part=>!part.startsWith('0')).join('') || '不足 1 分钟'
  let range = from+' — '+to
  let status = (c.endKind==='early'?'提前结束':'按期结束')+' · '+duration
  if (c.endKind==='expected') {
    range = from+' — 预计 '+to
    status = '进行中'
  } else if (c.endKind==='uncertain') {
    range = from+' 起'
    status = '结束于 '+timestamp(c.end)+' 至 '+to+' 之间'
  } else if (c.endKind==='outside') {
    range = from+' 起'
    status = '跨出所选范围'
  }
  const note = c.complete ? status : status+' · 未计入均值'
  return {range,note}
}

function formatSection(section, byCycle) {
  const events = byCycle ? [] : section.cycles.map(c => {
    const info = cycleInfo(c)
    return {date:info.range, note:info.note,
      label:'截至 '+timestamp(c.end)+' 已用 '+percent(c.used)}
  })
  const data = byCycle ? section.cycles : section.days
  const measured = data.filter(row => Number.isFinite(row.used))
  // The first cycle may include usage before the report range.
  const total = byCycle ? null : measured.length ? percent(measured.reduce((sum,row) => sum+row.used,0)) : '暂无记录'
  const peak = byCycle ? 100 : measured.reduce((max,row) => Math.max(max,row.used),0)
  const rows = data.map(row => ({
    ...(byCycle ? cycleInfo(row) : {}),
    name: byCycle ? timestamp(row.start) : row.date,
    fraction: !Number.isFinite(row.used) ? null : peak ? row.used / peak : 0,
    used: Number.isFinite(row.used) ? percent(row.used) : '无记录',
    detail: byCycle ? timestamp(row.end) : percent(row.rate)
  }))
  const columns = byCycle ? ['额度周期','','周期已用','首末采样'] : ['日期','','实耗','每小时均耗']
  return {...section, byCycle, events, rows, columns, total, average:percent(section.averageCycleUsage)}
}

// Both outputs use the same data-space transforms. Separate runs never get a
// connecting stroke, and a single observation remains a point, not an area.
function drawSeries(ctx, section, key, width, colors) {
  const {start,end} = section
  const runs = section[key]
  let count = 0, max = 0
  for (const run of runs) for (const [,value] of run) {
    count++
    max = Math.max(max,value)
  }
  const top = 27, bottom = chartHeight-21, right = width-3
  const ceiling = key === 'balance' ? 100 : Math.max(1, Math.ceil(max))
  const x = t => 3 + (right-3)*(t-start)/(end-start)
  const y = v => bottom - (bottom-top)*v/ceiling
  const label = (s,u,v,align='left',color=colors.muted) => {
    ctx.textAlign = align
    ctx.fillStyle = color
    ctx.fillText(s,u,v)
  }
  ctx.save()
  ctx.font = '12px system-ui, "Microsoft YaHei", sans-serif'
  ctx.fillStyle = colors[key]
  ctx.fillRect(0,9,13,3)
  label(seriesNames[key],20,15,'left',colors.ink)
  label('0–'+ceiling+(key==='balance'?'%':'% / h'),width,15,'right')
  ctx.fillStyle = colors.grid
  for (const v of [top,(top+bottom)/2,bottom]) ctx.fillRect(0,v,width,1)
  if (end>start) {
    const steps = width>=570 ? 5 : 2
    for (let i=1; i<steps; i++) {
      const t = start+(end-start)*i/steps
      ctx.fillStyle = colors.grid
      ctx.fillRect(x(t),top,1,bottom-top)
      label(timestamp(t).slice(0,5),x(t),chartHeight-2,'center')
    }
  }
  if (count && end>start) {
    ctx.save()
    ctx.beginPath()
    ctx.rect(0,top-3,width,bottom-top+6)
    ctx.clip()
    ctx.strokeStyle = colors[key]
    ctx.lineJoin = 'round'
    ctx.lineCap = 'round'
    ctx.lineWidth = 1.5
    for (const run of runs) {
      if (!run.length) continue
      ctx.fillStyle = colors[key]
      const first = x(run[0][0])
      if (run.length === 1) {
        ctx.beginPath()
        ctx.arc(first,y(run[0][1]),2,0,2*Math.PI)
        ctx.fill()
        continue
      }
      ctx.beginPath()
      ctx.moveTo(first,y(run[0][1]))
      for (let i=1; i<run.length; i++) ctx.lineTo(x(run[i][0]),y(run[i][1]))
      ctx.stroke()
      ctx.lineTo(x(run[run.length-1][0]),bottom)
      ctx.lineTo(first,bottom)
      ctx.globalAlpha = .10
      ctx.fill()
      ctx.globalAlpha = 1
    }
    ctx.restore()
  } else label(key==='balance'?'暂无余额记录':'暂无连续采样',width/2,bottom-10,'center')
  label(timestamp(start),0,chartHeight-2)
  label(timestamp(end),width,chartHeight-2,'right')
  ctx.restore()
}

function append(parent, tag, text = '') {
  const el = document.createElement(tag)
  el.textContent = text
  parent.append(el)
  return el
}

function render(section, main, observer) {
  const { title, range, total, events, columns, rows, byCycle } = section
  const card = append(main,'section')
  const heading = append(card,'h2',title)
  const stats = append(heading,'span')
  stats.className = 'stats'
  function metric(label,value) {
    const stat = append(stats,'strong')
    append(stat,'small',label)
    stat.append(value)
    return stat
  }
  if (total !== null) metric('连续采样实耗',total)
  metric('每周期平均',section.average).title = '仅统计当前范围内有可靠末次读数的完整周期'
  append(card,'p',range)
  if (events.length) {
    const panel = append(card,'details')
    panel.className = 'events'
    append(panel,'summary','周期明细')
    const list = append(panel,'ul')
    for (const event of events) {
      const item = append(list,'li')
      const period = append(item,'time',event.date)
      append(period,'small',event.note)
      append(item,'span',event.label)
    }
  }
  const plots = append(card,'div')
  plots.className = 'plots'
  const colors = document.documentElement.classList.contains('light') ? palette.light : palette.dark
  for (const key of Object.keys(seriesNames)) {
    const canvas = append(plots,'canvas')
    canvas.setAttribute('role','img')
    canvas.setAttribute('aria-label',title+' · '+seriesNames[key]+' · '+range)
    canvas.draw = width => {
      const scale = Math.min(window.devicePixelRatio || 1,3)
      canvas.width = Math.ceil(width*scale)
      canvas.height = Math.ceil(chartHeight*scale)
      const ctx = canvas.getContext('2d')
      ctx.scale(scale,scale)
      drawSeries(ctx,section,key,width,colors)
    }
    observer.observe(canvas)
  }
  if (!rows.length) return append(card,'p',byCycle?'没有可识别的额度周期':'无记录')
  const table = append(card,'table')
  if (byCycle) table.className = 'cycles'
  const header = table.createTHead().insertRow()
  for (const column of columns) append(header,'th',column)
  const body = table.createTBody()
  for (const row of rows) {
    const tr = body.insertRow()
    const cell = append(tr,'td',byCycle ? row.range : row.name)
    if (byCycle) append(cell,'small',row.note)
    const track = append(tr,'td')
    track.className = 'track'
    if (row.fraction==null) tr.className = 'missing'
    else {
      const bar = append(track,'span')
      bar.className = 'bar'
      append(bar,'span').style.width = row.fraction * 100 + '%'
    }
    append(tr,'td',row.used)
    const end = append(tr,'td',byCycle ? row.name : row.detail)
    if (byCycle) append(end,'small',row.detail)
  }
}

const csvHeading = '窗口,记录,起始时间,结束时间,用量(%),每小时均耗(%),余额(%),消耗速率(%/h),分段,备注'
function csvCell(value) {
  if (value==null) return ''
  if (typeof value==='number') return Number.isFinite(value)?String(value):''
  // Quoting alone does not prevent a spreadsheet from evaluating a formula.
  const flat = String(value).replace(/[\x00-\x1f\x7f]/g,' ')
  const safe = /^[\s\uFEFF]*[=+@\-＝＋＠－]/u.test(flat) ? "'"+flat : flat
  return '"'+safe.replaceAll('"','""')+'"'
}
function csv(sections, selected) {
  const lines = [csvHeading]
  function date(ms) {
    const d = new Date(ms)
    const offset = -d.getTimezoneOffset()
    const zone = (offset<0?'-':'+')+pad(Math.floor(Math.abs(offset)/60))+':'+pad(Math.abs(offset)%60)
    return d.getFullYear()+'-'+timestamp(ms)+':'+pad(d.getSeconds())+zone
  }
  for (const s of sections) {
    function line(...cells) { lines.push([s.title,...cells].map(csvCell).join(',')) }
    if (selected.summary) {
      if (Number.isFinite(s.averageCycleUsage)) {
        line('每周期平均',date(s.start),date(s.end),s.averageCycleUsage,null,null,null,null,'仅计完整周期')
      }
      if (!s.byCycle) {
        for (const d of s.days) line('每日实耗',date(d.start),date(d.end),d.used,d.rate,null,null,null,d.used==null?'无记录':'连续采样')
      }
      for (const c of s.cycles) {
        const closed = c.endKind==='scheduled' || c.endKind==='early'
        line('额度周期',date(c.windowStart),closed?date(c.windowEnd):null,null,null,null,null,null,cycleInfo(c).note)
        if (c.endKind==='uncertain') line('结束区间',date(c.end),date(c.windowEnd),null,null,null,null,null,'边界不确定')
        if (c.endKind==='expected') line('预计重置',null,date(c.windowEnd),null,null,null,null,null,'进行中')
        line('周期累计',date(c.start),date(c.end),c.used,null,null,null,null,c.complete?'计入均值':'截至末次采样，未计入均值')
      }
    }
    for (const key of Object.keys(seriesNames)) if (selected[key]) {
      s[key].forEach((run,i) => {
        for (const [at,value] of run) line(seriesNames[key],date(at),null,null,null,
          key==='balance'?value:null,key==='rate'?value:null,i+1,'')
      })
    }
  }
  if (lines.length===1) throw Error('所选内容暂无记录')
  return new TextEncoder().encode('\uFEFF'+lines.join('\r\n')+'\r\n')
}

const lineHeight = s => s.byCycle ? 46 : 29
function cardHeight(s, selected) {
  const details = selected.summary ? (s.rows.length+1)*lineHeight(s) + s.events.length*42 + 42 : 0
  const charts = (Number(selected.balance)+Number(selected.rate))*(chartHeight+18)
  return 86 + details + charts
}

// Always render from the complete snapshot, never the clipped viewport.
// Limit both canvas dimensions and total allocation for long monthly reports.
async function png(sections, selected, caption, note) {
  const width = 720
  const heights = sections.map(s => cardHeight(s,selected))
  const height = heights.reduce((sum,h) => sum+h+16,104)
  const scale = Math.min(2,15990/height,Math.sqrt(12_000_000/(height*width)))
  if (scale<.65) throw Error('所选内容过长，请分开保存图片或导出 CSV')
  const canvas = document.createElement('canvas')
  canvas.width = Math.ceil(width*scale)
  canvas.height = Math.ceil(height*scale)
  const ctx = canvas.getContext('2d')
  if (!ctx) throw Error('无法生成图片，请缩小导出范围')
  ctx.scale(scale,scale)
  const {ink,muted,balance,grid,panel} = palette.light
  function text(value,x,y,color=ink,size=14,align='left',maxWidth=width-80) {
    ctx.fillStyle = color
    ctx.textAlign = align
    ctx.font = (size>14?'600 ':'')+size+'px system-ui, "Microsoft YaHei", sans-serif'
    ctx.fillText(value,x,y,maxWidth)
  }
  ctx.fillStyle = '#f0f3f6'
  ctx.fillRect(0,0,width,height)
  text('Codex 用量历史 · '+caption,24,39,ink,22)
  text(note,24,66,muted,13)
  let top = 88
  sections.forEach((s,i) => {
    ctx.fillStyle = panel
    ctx.fillRect(20,top,width-40,heights[i])
    text(s.title,40,top+31,ink,17,'left',270)
    if (s.total !== null) text('连续采样实耗 '+s.total,500,top+31,balance,15,'right',180)
    text('每周期平均 '+s.average,width-40,top+31,balance,15,'right',166)
    text(s.range,40,top+54,muted,13)
    let y = top+68
    for (const key of Object.keys(seriesNames)) if (selected[key]) {
      ctx.save()
      ctx.translate(40,y)
      drawSeries(ctx,s,key,width-80,palette.light)
      ctx.restore()
      y += chartHeight+18
    }
    if (selected.summary) {
      const rowHeight = lineHeight(s)
      if (s.events.length || s.byCycle) text('周期明细',40,y+17,ink)
      y += 22
      for (const event of s.events) {
        text(event.date,40,y+16,ink,13,'left',345)
        text(event.note,40,y+33,muted,12)
        text(event.label,width-40,y+16,muted,13,'right',285)
        y += 42
      }
      y += 10
      const usedX = width-172
      text(s.columns[0],40,y+17,muted,13)
      text(s.columns[2],usedX,y+17,muted,13,'right')
      text(s.columns[3],width-40,y+17,muted,13,'right')
      y += rowHeight
      const barX = s.byCycle?318:120
      for (const row of s.rows) {
        const color = row.fraction==null?muted:ink
        text(s.byCycle?row.range:row.name,40,y+17,color,14,'left',barX-52)
        if (s.byCycle) {
          text(row.note,40,y+35,muted,12,'left',usedX-55)
          text(row.name,width-40,y+17,muted,12,'right',118)
        }
        if (row.fraction!=null) {
          const w = usedX-barX-116
          ctx.fillStyle = grid
          ctx.fillRect(barX,y+9,w,6)
          ctx.fillStyle = balance
          ctx.fillRect(barX,y+9,w*row.fraction,6)
        }
        text(row.used,usedX,y+17,color,14,'right',110)
        text(row.detail,width-40,y+(s.byCycle?35:17),color,14,'right',118)
        y += rowHeight
      }
    }
    top += heights[i]+16
  })
  const blob = await new Promise(resolve => canvas.toBlob(resolve,'image/png'))
  if (!blob) throw Error('无法生成 PNG 图片')
  return new Uint8Array(await blob.arrayBuffer())
}

function startReport() {
  const {invoke} = window.__TAURI__.core
  const get = selector => document.querySelector(selector)
  const main = get('main'), status = get('output'), dialog = get('dialog')
  const open = get('#export'), save = get('#save'), csvButton = get('#csv')
  const tabs = [...document.querySelectorAll('nav [data-range]')]
  const older = get('#older'), newer = get('#newer')
  let week = 1
  const checks = [...dialog.querySelectorAll('input')]
  const observer = new ResizeObserver(entries => {
    for (const {target,contentRect} of entries) if (target.isConnected && contentRect.width>0) target.draw(contentRect.width)
  })
  let preferences, sections=[], generation=0, saving=false, caption, note, revision
  function sync() {
    open.disabled = !sections.length || !revision || saving
    save.disabled = csvButton.disabled = open.disabled || !checks.some(c=>c.checked)
  }
  window.expireReport = () => {
    ++generation
    observer.disconnect()
    if (dialog.open) dialog.close()
    revision = null
    sections = []
    main.replaceChildren()
    get('#export-range').textContent = ''
    status.textContent = '用量历史已失效，请重新打开。'
    sync()
  }
  async function load(range) {
    const current = ++generation
    const {light,weighted,smoothMinutes} = preferences
    const byCycle = range==='cycles'
    document.documentElement.classList.toggle('light',light)
    observer.disconnect()
    if (dialog.open) dialog.close()
    const weekly = range.startsWith('week')
    older.disabled = week===8
    newer.disabled = week===1
    for (const tab of tabs) {
      if (tab.dataset.range==='week') tab.textContent = week===1 ? '上周' : week+' 周前'
      const selected = tab.dataset.range===(weekly?'week':range)
      tab.setAttribute('aria-pressed',String(selected))
      if (selected) caption = tab.textContent
    }
    note = byCycle
      ? '近 8 周 · 按实际周期列出末次读数。断采后最终用量可能未知。'
      : (range.startsWith('week') ? '从各窗口本期起点向前分周，最多回看 8 周。' : '近 30 天。')+
        '每日实耗仅计连续采样。'
    revision = null
    sections = []
    main.replaceChildren()
    window.scrollTo(0,0)
    sync()
    status.textContent = '正在计算用量…'
    try {
      const data = await invoke('weekly_report_data',{weighted,smoothMinutes,range})
      if (current!==generation) return
      revision = data.revision
      sections = data.sections.map(section=>formatSection(section,byCycle))
      append(main,'p',note)
      for (const section of sections) render(section,main,observer)
      status.textContent = sections.length?'':'该范围没有可用的 Codex 窗口记录。'
    } catch (error) {
      if (current!==generation) return
      sections = []
      main.replaceChildren()
      status.textContent = String(error)
    }
    sync()
  }
  async function saveReport(format) {
    if (saving || !revision || !sections.length || !checks.some(c=>c.checked)) return
    const current = generation
    const selected = Object.fromEntries(checks.map(c=>[c.value,c.checked]))
    dialog.close()
    saving = true
    sync()
    status.textContent = '正在保存…'
    try {
      const image = format==='PNG'
      const bytes = image ? await png(sections,selected,caption,note) : csv(sections,selected)
      if (current!==generation) return
      if (bytes.length>(image?16:32)*1024*1024) throw Error('文件过大，请分开导出')
      const saved = await invoke(image?'save_weekly_png':'save_weekly_csv',bytes,{
        headers:{'x-qd-report-revision':revision}
      })
      if (current===generation) status.textContent = saved?'已保存 '+format:'已取消保存'
    } catch (error) {
      if (current===generation) {
        if (String(error)==='用量历史已失效，请重新打开。') window.expireReport()
        else status.textContent = String(error)
      }
    } finally {
      saving = false
      sync()
    }
  }
  function page(n) {
    week = Math.max(1,Math.min(8,n))
    return load('week'+week)
  }
  older.addEventListener('click',()=>page(week+1))
  newer.addEventListener('click',()=>page(week-1))
  for (const tab of tabs) tab.addEventListener('click',()=>tab.dataset.range==='week'?page(week):load(tab.dataset.range))
  for (const check of checks) check.addEventListener('change',sync)
  open.addEventListener('click',()=>{
    get('#export-range').textContent = caption+' · 全部 '+sections.length+' 个额度窗口'
    dialog.showModal()
  })
  get('#cancel').addEventListener('click',()=>dialog.close())
  save.addEventListener('click',()=>saveReport('PNG'))
  csvButton.addEventListener('click',()=>saveReport('CSV'))
  window.loadReport = options => {
    preferences = options
    return page(options.week||1)
  }
  window.loadReport(window.reportPreferences)
}
startReport()
