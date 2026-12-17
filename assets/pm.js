(()=>{
  // Password manager in the page: notices login forms and offers saved logins in a closed popup.
  // It talks to the browser only (the per-launch nonce channel); it never talks to other page scripts.
  if(window.__lumenPm||window.top!==window)return;window.__lumenPm=1;
  const N='__NONCE__',J=JSON.stringify.bind(JSON);
  const P=(()=>{const w=window,c=w.chrome&&w.chrome.webview;if(c&&c.postMessage)return c.postMessage.bind(c);const k=w.webkit&&w.webkit.messageHandlers&&w.webkit.messageHandlers.ipc;if(k)return k.postMessage.bind(k);return w.ipc&&w.ipc.postMessage.bind(w.ipc)})();
  const send=o=>{try{o.n=N;P&&P(J(o))}catch(e){}};
  // Keep the natives we rely on; page scripts never get a chance to replace them first.
  const nativeAttach=Element.prototype.attachShadow;
  const nativeAdd=EventTarget.prototype.addEventListener;
  const vis=e=>{const r=e.getBoundingClientRect();return r.width>0&&r.height>0&&getComputedStyle(e).visibility!=='hidden'};
  const texty=i=>/^(text|email|tel|)$/i.test(i.getAttribute('type')||'text');
  const eligible=i=>{
    if(!i||i.tagName!=='INPUT'||i.disabled||i.readOnly)return false;
    if(i.type==='password')return true;
    if(!texty(i))return false;
    const ac=(i.autocomplete||'').toLowerCase();
    if(ac.includes('username')||ac.includes('email'))return true;
    if(/user|email|login|account/i.test((i.name||'')+(i.id||'')+(i.placeholder||'')))return true;
    const f=i.form;
    return !!(f&&[...f.querySelectorAll('input[type=password]')].some(vis));
  };

  // ---- the saved-login popup (closed shadow root: page scripts cannot read it) ----
  const CSS=[
    '.af{width:280px;max-width:calc(100vw - 16px);background:#fff;color:#1d1d1f;border:1px solid rgba(0,0,0,.12);border-radius:10px;box-shadow:0 12px 36px rgba(0,0,0,.2);padding:5px;font:12px/1.4 -apple-system,"Segoe UI",system-ui,sans-serif;user-select:none;-webkit-user-select:none}',
    '.hd{display:flex;align-items:baseline;gap:6px;padding:6px 8px 7px;font-size:10.5px;font-weight:600;letter-spacing:.05em;text-transform:uppercase;color:#6e6e73}',
    '.hd .host{margin-left:auto;text-transform:none;letter-spacing:0;font-weight:400;font-size:10.5px;max-width:140px;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}',
    '.it{display:flex;align-items:center;gap:8px;padding:6px 8px;border-radius:6px;cursor:default}',
    '.it:hover,.it.sel{background:rgba(0,113,227,.1)}',
    '.it .u{flex:1;min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}',
    '.av{width:18px;height:18px;border-radius:5px;background:#e8e8ed;color:#3a3a3c;display:grid;place-items:center;font-size:9px;font-weight:600;flex:none}',
    '.sep{height:1px;background:rgba(0,0,0,.08);margin:4px 2px}',
    '.mg{color:#0071e3}',
    '.mg .u{font-weight:500}',
    '@media (prefers-color-scheme:dark){',
    '.af{background:#1d1d1f;color:#f5f5f7;border-color:rgba(255,255,255,.14);box-shadow:0 12px 36px rgba(0,0,0,.6)}',
    '.hd{color:#a1a1a6}.av{background:#333336;color:#d1d1d6}',
    '.it:hover,.it.sel{background:rgba(10,132,255,.22)}',
    '.sep{background:rgba(255,255,255,.12)}.mg{color:#0a84ff}',
    '}'
  ].join('');
  let host=null,box=null,open=false,entries=[],rows=[],idx=-1,cur=null,lastReq=0;
  function ensure(){
    if(host&&host.isConnected)return;
    host=document.createElement('lumen-autofill');
    host.style.cssText='all:initial;position:fixed;left:0;top:0;display:none;z-index:2147483647';
    const sh=nativeAttach.call(host,{mode:'closed'});
    try{
      const sheet=new CSSStyleSheet();sheet.replaceSync(CSS);sh.adoptedStyleSheets=[sheet];
    }catch(e){
      const st=document.createElement('style');st.textContent=CSS;sh.appendChild(st);
    }
    box=document.createElement('div');box.className='af';
    box.addEventListener('mousedown',e=>e.preventDefault());
    sh.appendChild(box);
    document.documentElement.appendChild(host);
  }
  function close(){
    open=false;idx=-1;
    if(host)host.style.display='none';
  }
  function place(){
    if(!open||!cur||!cur.isConnected)return;
    const r=cur.getBoundingClientRect();
    host.style.display='block';
    const bw=box.offsetWidth||280,bh=box.offsetHeight||0;
    const left=Math.min(Math.max(8,r.left),Math.max(8,innerWidth-bw-8));
    let top=r.bottom+4;
    if(top+bh>innerHeight-8)top=Math.max(8,r.top-bh-4);
    host.style.left=left+'px';host.style.top=top+'px';
  }
  function pick(i){
    const en=entries[i];
    close();
    if(en)send({cmd:'pm-autofill-pick',id:en.id});
  }
  function row(cls,label,fn,initial){
    const d=document.createElement('div');d.className='it'+(cls?' '+cls:'');
    if(initial!=null){const av=document.createElement('span');av.className='av';av.textContent=initial;d.appendChild(av)}
    else{
      const g=document.createElement('span');g.className='av';g.style.background='transparent';
      g.innerHTML=cls==='mg'
        ?'<svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M4 7h10M18 7h2M4 17h4M12 17h8"/><circle cx="16" cy="7" r="2"/><circle cx="10" cy="17" r="2"/></svg>'
        :'<svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><circle cx="8" cy="16" r="3.5"/><path d="M10.5 13.5L21 3M17 4l3 3M14 7l2 2"/></svg>';
      d.appendChild(g);
    }
    const t=document.createElement('span');t.className='u';t.textContent=label;d.appendChild(t);
    if(fn){
      d.addEventListener('mousedown',e=>e.preventDefault());
      d.addEventListener('click',e=>{e.preventDefault();e.stopPropagation();fn()});
    }
    return d;
  }
  function paint(data){
    ensure();box.replaceChildren();
    entries=(data.entries||[]).slice(0,6);rows=[];idx=-1;
    const hd=document.createElement('div');hd.className='hd';
    hd.appendChild(document.createTextNode('Saved logins'));
    const h=document.createElement('span');h.className='host';h.textContent=data.host||'';hd.appendChild(h);
    box.appendChild(hd);
    entries.forEach((en,i)=>{
      const r=row('',en.user||'(no username)',()=>pick(i),(en.user||'?').trim().charAt(0).toUpperCase()||'?');
      r.dataset.i=i;box.appendChild(r);rows.push(r);
    });
    const sep=document.createElement('div');sep.className='sep';box.appendChild(sep);
    box.appendChild(row('mg','Manage passwords',()=>{close();send({cmd:'pm-autofill-manage'})}));
    open=true;place();
  }
  Object.defineProperty(window,'__lumenAutofillShow',{value:data=>{try{paint(data)}catch(e){}},writable:false,configurable:false,enumerable:false});

  nativeAdd.call(document,'keydown',e=>{
    if(!open)return;
    if(e.key==='Escape'){e.preventDefault();e.stopPropagation();close();return}
    if(!rows.length)return;
    if(e.key==='ArrowDown'||e.key==='ArrowUp'){
      e.preventDefault();e.stopPropagation();
      const dir=e.key==='ArrowDown'?1:-1;
      idx=idx<0?(dir>0?0:rows.length-1):(idx+dir+rows.length)%rows.length;
      rows.forEach((r,i)=>r.classList.toggle('sel',i===idx));
    }else if(e.key==='Enter'&&idx>=0){
      e.preventDefault();e.stopPropagation();pick(idx);
    }
  },true);
  nativeAdd.call(document,'mousedown',e=>{
    if(!open)return;
    const path=e.composedPath?e.composedPath():[];
    if(!path.includes(host))close();
  },true);
  nativeAdd.call(document,'focusout',e=>{
    if(open&&e.target===cur)setTimeout(()=>{if(document.activeElement!==cur)close()},120);
  },true);
  nativeAdd.call(window,'scroll',()=>{if(open)place()},true);
  nativeAdd.call(window,'resize',()=>{if(open)place()});

  const request=i=>{
    cur=i;
    const t=Date.now();if(t-lastReq<250)return;lastReq=t;
    send({cmd:'pm-autofill'});
  };
  nativeAdd.call(document,'focusin',e=>{if(eligible(e.target))request(e.target)},true);
  nativeAdd.call(document,'click',e=>{if(eligible(e.target)&&cur!==e.target)request(e.target)},true);

  // ---- notice login forms, and offer the opt-in automatic fill ----
  let seen=false,timer=0,last=0;
  const scan=()=>{
    timer=0;if(seen)return;
    if([...document.querySelectorAll('input[type=password]')].some(vis)){
      seen=true;send({cmd:'pm-seen'});send({cmd:'pm-autofill-auto'});
    }
  };
  const sched=()=>{if(!seen&&!timer)timer=setTimeout(scan,700)};
  addEventListener('DOMContentLoaded',()=>{
    scan();
    const mo=new MutationObserver(sched);
    mo.observe(document.documentElement,{childList:true,subtree:true});
    setTimeout(()=>mo.disconnect(),20000);
  });
  addEventListener('submit',e=>{
    try{
      if(!e.isTrusted||!P)return;
      const f=e.target;if(!f||!f.querySelectorAll)return;
      const pws=[...f.querySelectorAll('input[type=password]')].filter(i=>i.value);
      if(!pws.length)return;
      const pass=pws.length>=3?pws[1].value:pws[0].value;      // change-password forms: current, NEW, confirm
      const all=[...f.querySelectorAll('input')];
      const before=all.slice(0,all.indexOf(pws[0])).filter(i=>/^(text|email|tel|)$/i.test(i.getAttribute('type')||'text')&&i.value);
      const user=before.length?before[before.length-1].value:'';
      const t=Date.now();if(t-last<1500)return;last=t;
      send({cmd:'pm-captured',user:user.slice(0,200),pass:pass.slice(0,1024)});
    }catch(_){}
  },true);
})();
