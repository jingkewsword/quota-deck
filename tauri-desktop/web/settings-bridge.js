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
  // A native dialog also targets itself on its backdrop. Check the bounds so
  // padding, scrollbars and drags out of an input aren't mistaken for a click.
  let backdropPointer=null
  const outside=e=>{
    if(!panel.open||panel.dataset.kind!=='editor'||e.target!==panel)return false
    const r=panel.getBoundingClientRect()
    return e.clientX<r.left||e.clientX>=r.right||e.clientY<r.top||e.clientY>=r.bottom
  }
  panel.addEventListener('pointerdown',e=>{
    backdropPointer=e.isPrimary&&e.button===0&&outside(e)?e.pointerId:null
  })
  panel.addEventListener('pointercancel',()=>{backdropPointer=null})
  // Keep the modal in the top layer until click; closing on pointerup can
  // deliver the following click to the settings row underneath it.
  panel.addEventListener('click',e=>{
    const startedOutside=backdropPointer!==null&&e.pointerId===backdropPointer
    backdropPointer=null
    if(!startedOutside||e.button!==0||!outside(e))return
    e.preventDefault()
    e.stopPropagation()
    close()
  })
  const close=()=>{
    backdropPointer=null
    ++generation
    for(const field of panel.querySelectorAll('input'))field.value=''
    panel.close()
    panel.replaceChildren()
  }
  panel.addEventListener('cancel',e=>{e.preventDefault();close()})
  window.addEventListener('keydown',e=>{
    if(e.key==='Escape'&&panel.open){e.preventDefault();e.stopImmediatePropagation();close()}
  },true)
  async function dialog(id,edit=null,removing=null){
    send('opened')
    if(panel.open && panel.dataset.source===id)return
    if(panel.open)close()
    panel.dataset.source=id
    panel.dataset.kind=removing?'remove':edit||id==='@new'?'editor':id==='glm'?'glm':'authorize'
    const rev=++generation
    const status=el('small')
    status.setAttribute('role','status')
    const body=el('section'),actions=el('div')
    const styled=['editor','glm'].includes(panel.dataset.kind)
    actions.className=styled?'dialog-actions':'actions choices'
    const buttons=styled?el('div'):actions
    if(styled)buttons.className='dialog-buttons'
    let busy=false
    const button=(text,fn,kind='')=>{
      const b=el('button',text)
      b.className=kind?'action '+kind:'action'
      b.type='button'
      b.addEventListener('click',async()=>{
        if(b.disabled||rev!==generation||(busy&&fn!==close))return
        busy=true
        b.setAttribute('aria-busy','true')
        try{await fn()}catch(error){
          status.textContent=typeof error==='string'?error:'操作失败，请检查配置或授权'
        }finally{busy=false;b.setAttribute('aria-busy','false')}
      })
      if(kind==='dialog-clear')actions.prepend(b)
      else buttons.append(b)
      return b
    }
    const field=(title,placeholder,type='text',container=body,prefix='')=>{
      const input=el('input'),label=el('label',title)
      input.type=type;input.placeholder=placeholder;input.autocomplete='off'
      input.maxLength=2048
      input.setAttribute('aria-label',prefix+title)
      label.append(input);container.append(label)
      return input
    }
    const title=el('h2',id==='@new'?'新增自定义供应商':id==='glm'?'GLM Coding Plan':'核对连接目标')
    if(styled)actions.append(buttons)
    panel.append(title,body,status,actions)
    panel.showModal()
    const reopen=(sourceId=id,draft=null,remove=null)=>{
      if(rev!==generation)return
      close()
      return dialog(sourceId,draft,remove)
    }
    button('取消',edit||removing?()=>reopen():close)
    const changed=()=>{send('changed',id);if(rev===generation)close()}
    if(removing){
      title.textContent='删除「'+removing.name+'」？'
      status.textContent=removing.url+' · 将从配置文件移除此供应商，同时清除本机 Rust 客户端保存的 Key。此操作无法撤销。'
      button('确认删除并忘记 Key',async()=>{
        await invoke('delete_source',{id,revision:removing.revision})
        changed()
      })
      return
    }
    if(id==='@new'||edit){
      if(edit)title.textContent='编辑供应商配置'
      const initial=edit?.draft
      const name=field('名称','供应商名称')
      const url=field('HTTPS 接口','https://example.org/usage')
      name.value=initial?.name??''
      url.value=initial?.url??''
      const header=el('select')
      for(const [value,label] of [['bearer','Authorization · Bearer'],['raw','Authorization'],['api','X-API-Key']]){
        const option=el('option',label);option.value=value;header.append(option)
      }
      const line=el('label','认证方式');line.append(header);body.append(line)
      header.value=initial?.header??'bearer'
      const windowFields=(slot,label)=>{
        const previous=initial?.[slot]
        const group=el('div')
        const optional=slot!=='primary'
        let enabled
        if(optional){
          enabled=field('启用'+label,'','checkbox')
          enabled.checked=!!previous
          group.hidden=!enabled.checked
          enabled.addEventListener('change',()=>{group.hidden=!enabled.checked})
        }else body.append(el('h3',label))
        body.append(group)
        const fields={
          used:field('已用字段','data.used','text',group,label),
          limit:field('总量字段','留空则已用字段为百分比','text',group,label),
          reset:field('重置时间','data.reset_at（Unix 时间）','text',group,label),
          hours:field('周期小时','1–8784，留空不绘制周期图','number',group,label)
        }
        fields.hours.min=1;fields.hours.max=8784
        for(const [k,input] of Object.entries(fields))input.value=previous?.[k]??''
        return ()=>{
          if(optional&&!enabled.checked)return null
          if(fields.hours.validity?.badInput)throw '周期请填 1 到 8784 的整数小时'
          return Object.fromEntries(Object.entries(fields).map(([k,v])=>[k,v.value.trim()]))
        }
      }
      const primary=windowFields('primary','主窗口')
      const weekly=windowFields('weekly','周额度')
      const monthly=windowFields('monthly','月额度')
      status.textContent='请勿在这里填写 Key。'+(edit?'更改接口或认证方式会清除旧授权。取消勾选会移除对应窗口。':'保存后请核对地址并单独授权。')
      button(edit?'保存配置':'保存并核对',async()=>{
        const draft={name:name.value.trim(),url:url.value.trim(),header:header.value,
          primary:primary(),weekly:weekly(),monthly:monthly()}
        let sourceId=id
        if(edit)await invoke('edit_source',{id,revision:edit.revision,draft})
        else sourceId=(await invoke('add_source',{draft})).id
        send('changed',sourceId)
        await reopen(sourceId)
      },'dialog-save')
      return
    }
    const key=field('API Key','不回填已保存的密钥','password')
    key.disabled=true
    const take=()=>{const value=key.value;key.value='';return value}
    if(id==='glm'){
      const save=button('保存 GLM Key',async()=>{await invoke('save_glm_key',{key:take()});changed()},'dialog-save')
      const clear=button('清除本机 GLM Key',async()=>{await invoke('clear_glm_key');changed()},'dialog-clear')
      save.disabled=clear.disabled=true
      const result=await invoke('glm_key_status')
      status.textContent=result.environment?'GLM_API_KEY 环境变量优先':result.error?'无法读取本机凭据，请检查系统授权':result.saved?'已保存在 '+(result.vault||'系统凭据存储'):'尚未保存 Key'
      save.disabled=clear.disabled=key.disabled=!result.supported
      return
    }
    let review
    const resetReview=()=>{key.value='';key.disabled=authorize.disabled=true;review=null}
    button('核对地址',async()=>{
      resetReview()
      const checked=await invoke('inspect_extra_source',{id})
      if(rev!==generation)return
      review=checked
      title.textContent=checked.source.name
      status.textContent=[checked.source.url,checked.header,checked.addresses.join(', '),checked.private?'含私有地址，请确认网络可信':''].join(' · ')
      key.disabled=authorize.disabled=false;key.focus()
    })
    const authorize=button('保存并授权',async()=>{
      if(!review)return
      try{
        await invoke('authorize_extra_source',{id,revision:review.source.revision,binding:review.binding,key:take()})
      }catch(error){
        resetReview()
        throw error
      }
      changed()
    })
    authorize.disabled=true
    button('忘记 Key',async()=>{
      resetReview()
      await invoke('clear_extra_source',{id})
      changed()
    })
    let list
    try{list=await invoke('list_electron_sources')}
    catch{
      if(!review)status.textContent='无法读取供应商配置，请检查配置文件后重新打开。'
      return
    }
    const info=list.find(x=>x.id===id)
    if(!info&&!review)status.textContent='未找到该供应商，请刷新后重新打开。'
    if(info&&rev===generation){
      if(!review){
        title.textContent=info.name
        status.textContent=info.url+' · '+(info.saved?'已授权':'待授权')+' · 先核对地址再输入 Key'
      }
      button('编辑配置',async()=>{
        resetReview()
        const draft=await invoke('source_draft',{id,revision:info.revision})
        await reopen(id,{draft,revision:info.revision})
      })
      button('删除供应商',()=>{
        resetReview()
        return reopen(id,null,info)
      })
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
