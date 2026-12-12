'use strict'
;(() => {
  const channel=new BroadcastChannel('quota-deck-settings-v2')
  const send=(type,value)=>channel.postMessage({type,value})
  const invoke=window.__TAURI__.core.invoke
  const current=window.__TAURI__.window.getCurrentWindow()
  const listeners=new Set()
  let first, generation=0
  const initial=new Promise(resolve=>{first=resolve})
  const panel=document.createElement('dialog')
  const notice=document.createElement('div')
  notice.className='settings-notice'
  notice.hidden=true
  notice.setAttribute('role','status')
  document.body.append(panel,notice)
  let timer
  function toast(text) {
    notice.hidden=false;notice.textContent=text
    clearTimeout(timer);timer=setTimeout(()=>{notice.hidden=true},5000)
  }
  function el(tag,text){
    const n=document.createElement(tag)
    if(text!==undefined)n.textContent=text
    return n
  }
  const close=()=>{
    ++generation
    for(const field of panel.querySelectorAll('input'))field.value=''
    panel.close()
    panel.replaceChildren()
  }
  panel.addEventListener('cancel',e=>{e.preventDefault();close()})
  window.addEventListener('keydown',e=>{
    if(e.key==='Escape'&&panel.open){e.preventDefault();e.stopImmediatePropagation();close()}
  },true)
  async function dialog(id){
    send('opened')
    if(panel.open && panel.dataset.source===id)return
    if(panel.open)close()
    panel.dataset.source=id
    const rev=++generation
    const status=el('small')
    status.setAttribute('role','status')
    const body=el('section'),actions=el('div')
    actions.className='actions'
    const button=(text,fn)=>{
      const b=el('button',text)
      b.className='action'
      b.type='button'
      b.addEventListener('click',async()=>{
        if(b.disabled||rev!==generation)return
        b.disabled=true
        try{await fn()}catch(error){
          status.textContent=typeof error==='string'?error:'操作失败，请检查配置或授权'
        }finally{b.disabled=false}
      })
      actions.append(b)
      return b
    }
    const field=(title,placeholder,type='text')=>{
      const input=el('input'),label=el('label',title)
      input.type=type;input.placeholder=placeholder;input.autocomplete='off'
      input.maxLength=2048
      input.setAttribute('aria-label',title)
      label.append(input);body.append(label)
      return input
    }
    const title=el('h2',id==='new'?'新增自定义供应商':id==='glm'?'GLM Coding Plan':'核对连接目标')
    panel.append(title,body,status,actions)
    panel.showModal()
    button('取消',close)
    if(id==='new'){
      const fields={
        name:field('名称','供应商名称'),
        url:field('HTTPS 接口','https://example.org/usage'),
        used:field('已用字段','data.used'),
        limit:field('总量字段','留空则已用字段为百分比'),
        reset:field('重置时间','data.reset_at（Unix 时间）'),
        hours:field('周期小时','1–168，留空不绘制周期图','number')
      }
      const header=el('select')
      for(const [value,label] of [['bearer','Authorization · Bearer'],['raw','Authorization'],['api','X-API-Key']]){
        const option=el('option',label);option.value=value;header.append(option)
      }
      const line=el('label','认证方式');line.append(header);body.append(line)
      status.textContent='仅保存字段映射。请勿将 Key 填入网址或其他字段，保存后另行核对并授权。'
      button('保存并核对',async()=>{
        const draft=Object.fromEntries(Object.entries(fields).map(([k,v])=>[k,v.value.trim()]))
        const source=await invoke('add_source',{draft:{...draft,header:header.value}})
        send('changed',null)
        if(rev===generation)await dialog(source.id)
      })
      return
    }
    const key=field('API Key','不回填已保存的密钥','password')
    key.disabled=true
    const changed=()=>{send('changed',id);if(rev===generation)close()}
    const take=()=>{const value=key.value;key.value='';return value}
    if(id==='glm'){
      const save=button('保存 GLM Key',async()=>{await invoke('save_glm_key',{key:take()});changed()})
      const clear=button('清除本机 GLM Key',async()=>{await invoke('clear_glm_key');changed()})
      save.disabled=clear.disabled=true
      const result=await invoke('glm_key_status')
      status.textContent=result.environment?'GLM_API_KEY 环境变量优先':result.saved?'已保存在 Windows 凭据管理器':'尚未保存 Key'
      save.disabled=clear.disabled=key.disabled=!result.supported
      return
    }
    let review
    button('核对地址',async()=>{
      key.value='';key.disabled=authorize.disabled=true;review=null
      const checked=await invoke('inspect_extra_source',{id})
      if(rev!==generation)return
      review=checked
      title.textContent=checked.source.name
      status.textContent=[checked.source.url,checked.header,checked.addresses.join(', '),checked.private?'含私有地址，请确认网络可信':''].join(' · ')
      key.disabled=authorize.disabled=false;key.focus()
    })
    const authorize=button('保存并授权',async()=>{
      if(!review)return
      await invoke('authorize_extra_source',{id,revision:review.source.revision,binding:review.binding,key:take()})
      changed()
    })
    authorize.disabled=true
    button('忘记 Key',async()=>{await invoke('clear_extra_source',{id});changed()})
    const list=await invoke('list_electron_sources')
    const info=list.find(x=>x.id===id)
    if(info&&rev===generation){
      title.textContent=info.name
      status.textContent=info.url+' · '+(info.saved?'已授权':'待授权')+' · 先核对地址再输入 Key'
    }
  }
  channel.onmessage=({data:{type,value}})=>{
    if(type==='model'){
      first(value)
      for(const listener of listeners)listener(value)
    }else if(type==='notice')toast(value)
    else if(type==='dialog')void dialog(value).catch(()=>toast('无法读取供应商配置'))
  }
  document.querySelector('header').addEventListener('mousedown',e=>{
    if(e.button===0&&!e.target.closest('button'))void current.startDragging()
  })
  window.settings={
    read(){send('read');return initial},
    subscribe(fn){listeners.add(fn);return ()=>listeners.delete(fn)},
    select(key){send('select',key)},
    adjust(key,amount){send('adjust',{key,amount})},
    resetTuning(){send('reset')},
    navigate(page,chartPage){send('navigate',{page,chartPage})},
    open(action){void invoke('widget_action',{action}).catch(()=>toast('无法打开目标'))},
    close(){close();void current.close()}
  }
})()
