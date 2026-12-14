(()=>{
  // Notices login forms for the password manager. Reports to the browser (never to other page scripts).
  if(window.__lumenPm||window.top!==window)return;window.__lumenPm=1;
  const N='__NONCE__',J=JSON.stringify.bind(JSON);
  const P=(()=>{const w=window,c=w.chrome&&w.chrome.webview;if(c&&c.postMessage)return c.postMessage.bind(c);const k=w.webkit&&w.webkit.messageHandlers&&w.webkit.messageHandlers.ipc;if(k)return k.postMessage.bind(k);return w.ipc&&w.ipc.postMessage.bind(w.ipc)})();
  const send=o=>{try{o.n=N;P&&P(J(o))}catch(e){}};
  const vis=e=>{const r=e.getBoundingClientRect();return r.width>0&&r.height>0&&getComputedStyle(e).visibility!=='hidden'};
  let seen=false,timer=0,last=0;
  const scan=()=>{timer=0;if(seen)return;if([...document.querySelectorAll('input[type=password]')].some(vis)){seen=true;send({cmd:'pm-seen'})}};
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
