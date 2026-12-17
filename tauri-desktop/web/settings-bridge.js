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
  let backdropPointer=null, savingNetwork=false
  const outside=e=>{
    if(!panel.open||!['editor','network'].includes(panel.dataset.kind)||e.target!==panel)return false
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
    if(savingNetwork)return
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
  async function dialog(target,edit=null,removing=null){
    send('opened')
    const source=typeof target==='object'?target:null
    const id=source?source.id:target
    const network=!!source||id==='codex'
    if(savingNetwork||(panel.open && panel.dataset.source===id && (panel.dataset.kind==='network')===network))return
    if(panel.open)close()
    panel.dataset.source=id
    panel.dataset.kind=network?'network':removing?'remove':edit||id==='@new'?'editor':id==='glm'?'glm':'authorize'
    const rev=++generation
    const status=el('small')
    status.setAttribute('role','status')
    const body=el('section'),actions=el('div')
    const styled=panel.dataset.kind!=='remove'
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
      if(kind==='dialog-clear'||kind==='dialog-test')actions.prepend(b)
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
    if(network)title.textContent=(source?.name??'OpenAI Codex')+' · 网络设置'
    title.id='settings-dialog-title'
    panel.setAttribute('aria-labelledby',title.id)
    if(styled)actions.append(buttons)
    panel.append(title,body,status,actions)
    panel.showModal()
    const reopen=(sourceId=id,draft=null,remove=null)=>{
      if(rev!==generation)return
      close()
      return dialog(sourceId,draft,remove)
    }
    const cancel=button('取消',edit||removing?()=>reopen():close)
    const changed=()=>{send('changed',id);if(rev===generation)close()}
    if(network){
      const custom=id!=='codex'&&id!=='glm'
      const request=(prefix,config)=>{
        const args=config?{config}:{}
        if(!source)return invoke(prefix+'codex_network',config?args:undefined)
        return invoke(prefix+'provider_network',{id,revision:source.revision,...args})
      }
      const modes=[
        ['auto','自动',id==='glm'?'读取代理环境变量；未设置时直连，不读取系统代理。':'优先读取代理环境变量，其次使用系统静态代理。不支持 PAC。'],
        ['manual','手动代理',custom?'仅支持本机 HTTP 代理。私网供应商请使用直连。':'仅支持本机 HTTP 代理。请填写代理软件的实际端口。'],
        ['direct','直连',custom?'不使用代理。仅此供应商生效。':'忽略环境变量和系统代理，直接连接 '+(id==='glm'?'GLM':'OpenAI')+'。']
      ].filter(([value])=>!custom||value!=='auto')
      const safeErrors=new Set([
        '未授权此供应商','地址或配置已变化，已暂停；请核对并重新授权','私网供应商仅支持直连',
        'GLM 连接失败，请核对配置','代理连接失败，请检查本机 HTTP 代理','代理连接超时',
        '网络请求失败或超时','网络设置无效，请重新设置本机 HTTP 代理或连接方式',
        '只读跟随中，请在采集端测试连接','供应商凭据不可用，请重新授权','供应商 DNS 查询失败',
        '供应商 DNS 超时','GLM 代理环境变量无效','认证失败（HTTP 401）','访问被拒绝（HTTP 403）',
        '请求太频繁，请稍后重试'
      ])
      const results={
        connected:'连接成功，可以查询额度。',
        login:'网络已连通，请使用 Codex CLI 登录 ChatGPT。',
        denied:'服务拒绝访问，请检查账号权限或网络环境。',
        limited:'请求过于频繁，请稍后重试。',
        proxy:'通过代理连接失败，请检查代理服务和端口。',
        network:'直连失败，请检查网络或尝试手动代理。',
        service:'服务响应异常，请稍后重试。'
      }
      const row=el('div'),choices=el('div'),hint=el('small'),manual=el('div')
      row.className='row'
      choices.className='choices'
      choices.setAttribute('role','group')
      choices.setAttribute('aria-label','连接方式')
      row.append(el('span','连接方式'),choices)
      body.append(row,manual,hint)
      const needsAuth=custom&&!source.authorized
      if(needsAuth)body.append(el('small','请先在「配置 API 与管理」核对地址并授权，再测试连接。'))
      const address=field('代理地址','http://127.0.0.1:7897','text',manual)
      address.spellcheck=false
      address.maxLength=64
      address.addEventListener('input',()=>{status.textContent=''})
      manual.hidden=true
      let mode
      const options=modes.map(([value,label])=>{
        const b=el('button',label)
        b.type='button';b.className='option';b.disabled=true
        b.addEventListener('click',()=>{if(!b.disabled)select(value)})
        choices.append(b)
        return b
      })
      function select(value){
        mode=value
        manual.hidden=value!=='manual'
        modes.forEach(([key,,description],i)=>{
          options[i].setAttribute('aria-pressed',String(key===mode))
          if(key===mode)hint.textContent=description
        })
        status.textContent=''
      }
      async function run(saving){
        const config={mode,address:mode==='manual'?address.value.trim():''}
        const local=/^http:\/\/(?:127\.0\.0\.1|localhost|\[::1\]):([0-9]{1,5})\/?$/.exec(config.address)
        if(mode==='manual'&&(!local||Number(local[1])<1||Number(local[1])>65535)){
          status.textContent='请输入本机 HTTP 代理地址，例如 http://127.0.0.1:7897。'
          address.focus()
          return
        }
        disable(true)
        status.textContent=saving?'正在保存…':'正在测试连接…'
        try{
          if(saving){
            savingNetwork=cancel.disabled=true
            try{await request('save_',config)}
            finally{savingNetwork=cancel.disabled=false}
            if(source){send('networkChanged',id);close()}
            else changed()
          }else{
            const result=await request('test_',config)
            if(rev===generation)status.textContent=results[result]??results.service
          }
        }catch(error){
          if(rev===generation)status.textContent=safeErrors.has(error)?error:
            saving?'保存失败，请检查设置后重试。':'测试失败，请检查设置后重试。'
        }finally{if(rev===generation)disable(false)}
      }
      const test=button('测试连接',()=>run(false),'dialog-test')
      const save=button('保存',()=>run(true),'dialog-save')
      function disable(value){
        for(const control of [...options,address,save])control.disabled=value
        test.disabled=value||needsAuth
      }
      disable(true)
      status.textContent='正在读取网络设置…'
      try{
        const config=await request('')
        if(!modes.some(([value])=>value===config.mode))throw Error('invalid mode')
        if(rev!==generation)return
        address.value=config.address
        select(config.mode)
        disable(false)
      }catch{
        if(rev!==generation)return
        select(custom?'direct':'auto')
        disable(false)
        status.textContent='无法读取原设置，请重新选择并保存。'
      }
      return
    }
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
      const local=field('本机 HTTP 接口（仅回环直连）','','checkbox')
      local.checked=initial?.allowLocal===true
      const url=field('HTTPS 接口','https://example.org/usage')
      const updateMode=()=>{
        const title=local.checked?'接口地址':'HTTPS 接口'
        if(url.parentElement)url.parentElement.firstChild.textContent=title
        url.setAttribute('aria-label',title)
        url.placeholder=local.checked?'http://127.0.0.1:8080/usage':'https://example.org/usage'
      }
      local.addEventListener('change',updateMode)
      updateMode()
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
          hours:field('周期小时','1–8784，留空按自然日绘图','number',group,label)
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
        if(local.checked)draft.allowLocal=true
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
    const endpoint=el('div'),address=el('div'),details=el('div'),badge=el('span')
    endpoint.className='auth-endpoint'
    address.className='auth-url'
    badge.className='auth-state'
    endpoint.append(address,details)
    body.prepend(endpoint)
    const management=el('div')
    management.className='auth-management'
    management.setAttribute('role','group')
    management.setAttribute('aria-label','供应商管理')
    panel.append(management)
    let review,info
    const setTarget=source=>{
      title.textContent=source.name
      // Inspection returns endpoint metadata only. Never infer consent from a DNS result.
      const current=info?.revision===source.revision?info:null
      badge.textContent=current?.needsReview?'需重新授权':current?.saved?'已授权':'待授权'
      badge.dataset.saved=String(!!current?.saved&&!current.needsReview)
      title.append(badge)
      address.textContent=source.url
    }
    const resetReview=()=>{
      key.value='';key.disabled=authorize.disabled=true;review=null
      status.className=''
      details.replaceChildren()
      panel.dataset.reviewed='false'
      inspect.className='action dialog-save'
      inspect.textContent='核对地址'
    }
    const inspect=button('核对地址',async()=>{
      resetReview()
      status.textContent='正在核对地址…'
      const checked=await invoke('inspect_extra_source',{id})
      if(rev!==generation)return
      review=checked
      setTarget(checked.source)
      const local=checked.source.loopback===true
      details.append(el('div','认证头  '+checked.header),el('div',(local?'本机直连  ':'DNS  ')+checked.addresses.join(', ')))
      status.textContent=local?'请确认本机服务和端口，仅使用该服务的独立 Key。':
        checked.private?'含私有地址，请确认网络可信后再输入 Key。':'确认地址和认证头无误后，输入 Key 并授权。'
      status.className=local||checked.private?'auth-warning':''
      panel.dataset.reviewed='true'
      inspect.className='action'
      inspect.textContent='重新核对'
      key.disabled=authorize.disabled=false;key.focus()
    },'dialog-save')
    const authorize=button('保存并授权',async()=>{
      if(!review)return
      try{
        await invoke('authorize_extra_source',{id,revision:review.source.revision,binding:review.binding,key:take()})
      }catch(error){
        resetReview()
        throw error
      }
      changed()
    },'dialog-save auth-submit')
    resetReview()
    const forget=button('忘记 Key',async()=>{
      resetReview()
      await invoke('clear_extra_source',{id})
      changed()
    })
    management.append(forget)
    let list
    try{list=await invoke('list_electron_sources')}
    catch{
      if(!review)status.textContent='无法读取供应商配置，请检查配置文件后重新打开。'
      return
    }
    info=list.find(x=>x.id===id)
    if(!info&&!review)status.textContent='未找到该供应商，请刷新后重新打开。'
    if(info&&rev===generation){
      setTarget(review?.source??info)
      if(!review){
        status.textContent=info.saved&&!info.needsReview?'如需更换 Key，请先核对地址。':'先核对地址，再输入 API Key。'
      }
      const configure=button('编辑配置',async()=>{
        resetReview()
        const draft=await invoke('source_draft',{id,revision:info.revision})
        await reopen(id,{draft,revision:info.revision})
      })
      const remove=button('删除供应商',()=>{
        resetReview()
        return reopen(id,null,info)
      },'auth-remove')
      management.prepend(configure)
      management.append(remove)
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
