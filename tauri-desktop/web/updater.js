'use strict'

// Each WebView observes the same native state. Only About sends user actions;
// the startup timer, throttling, preference persistence and install live in Rust.
;(() => {
  const {core:{invoke},window:{getCurrentWindow}}=window.__TAURI__
  const byId=id=>document.getElementById(id)
  const gear=byId('settings')
  const badge=gear || document.querySelector('nav [data-page="about"]')
  const control=id=>byId('update-'+id)
  let state=null, actionError=''
  const pending=new Set()

  function size(value) {
    if(value<1024)return value+' B'
    if(value<1048576)return (value/1024).toFixed(1)+' KB'
    return (value/1048576).toFixed(1)+' MB'
  }
  function showText(id,text) {
    const node=control(id)
    if(node.textContent!==text)node.textContent=text
    node.hidden=!text
  }
  function render() {
    const {phase,version,skippedVersion,currentVersion,autoCheck,date,notes,downloaded=0,total,error}=state||{}
    const available=phase==='available' && !!version
    const skipped=available && version===skippedVersion
    const notify=available && !skipped
    badge.classList.toggle('update-dot',notify)
    badge.setAttribute('aria-label',(gear?'设置':'关于')+(notify?'，有新版本':''))
    if(gear || !byId('updates'))return

    if(currentVersion)byId('version').textContent='版本 '+currentVersion+(state.portable?' · 免安装版':'')
    const check=control('check')
    const auto=control('auto')
    const downloading=phase==='downloading'
    const installing=phase==='installing'
    const busy=downloading || installing || phase==='checking' || pending.size>0
    check.disabled=busy
    const retry=phase==='error' || (!state && actionError)
    check.textContent=phase==='checking'?'检查中…':retry?'重试':'检查更新'
    auto.disabled=!state || busy
    auto.setAttribute('aria-checked',String(autoCheck!==false))

    const published=date?.match(/^\d{4}-\d\d-\d\d/)?.[0]
    const title={
      checking:'正在检查更新…',
      current:'已是最新版本',
      available:(skipped?'已跳过 ':'发现新版本 ') + version + (published?' · '+published:''),
      downloading:'正在下载 '+version,
      installing:state?.portable?'正在验证并替换程序，完成后将自动重启…':'正在安装更新，完成后将自动重启…',
      error:'更新未完成'
    }[phase]
    control('detail').hidden=!title && !actionError
    showText('status',title||'')
    showText('error',actionError || error || '')
    // Treat Release content as untrusted text, not HTML or Markdown links.
    const summary=available && notes ? notes.trim() : ''
    showText('notes',summary.length>480?summary.slice(0,480)+'…':summary)
    const progress=control('progress')
    progress.hidden=!downloading
    let amount=''
    if(downloading) {
      amount='已下载 '+size(downloaded)
      if(total>0) {
        progress.max=total
        progress.value=downloaded
        amount+=' / '+size(total)+' · '+Math.min(100,Math.floor(downloaded*100/total))+'%'
      } else progress.removeAttribute('value')
    }
    showText('size',amount)
    control('install').hidden=!available
    control('skip').hidden=!available || skipped
    control('cancel').hidden=!downloading
    control('cancel').disabled=pending.has('cancel')
    control('release').hidden=installing || downloading || phase==='checking'
    for(const id of ['install','skip','release'])control(id).disabled=busy
  }
  window.quotaUpdater={render}

  function accept(snapshot) {
    // An in-flight read or command can return after a newer native event.
    if(!snapshot || state && snapshot.revision<state.revision)return
    state=snapshot
    render()
  }

  async function run(command,args) {
    if(pending.has(command))return
    pending.add(command)
    actionError=''
    render()
    try {
      accept(await invoke('updater_'+command,args))
    } catch {
      actionError=command==='open_release'?'无法打开 Release 页面':'操作未完成，请重试'
      await read()
    } finally {
      pending.delete(command)
      render()
    }
  }

  if(!gear)document.addEventListener('click',e=>{
    const button=e.target.closest('button')
    if(!button || button.disabled || button.hidden)return
    switch(button.id) {
      case 'update-check': return run('check')
      case 'update-auto': return run('set_auto',{enabled:!state.autoCheck})
      case 'update-install': return run('install',{version:state.version})
      case 'update-skip': return run('skip',{version:state.version})
      case 'update-cancel': return run('cancel')
      case 'update-release': return run('open_release')
    }
  })

  async function read() {
    try { accept(await invoke('updater_state')) }
    catch {
      if(!state) {
        actionError='无法读取更新状态，请重试'
        render()
      }
    }
  }
  async function observe() {
    try {
      await getCurrentWindow().listen('updater-state',e=>accept(e.payload))
    } catch {
      // Even if the event bridge fails, re-opening About must allow cancelling
      // an existing download. This reads only local state, never the network.
      const poll=async()=>{
        await read()
        setTimeout(poll,state?.phase==='downloading'?500:10000)
      }
      return poll()
    }
    await read()
  }
  void observe()
})()
