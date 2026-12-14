(()=>{
  if(window.__lumenIcon||window.top!==window)return;window.__lumenIcon=1;
  const N='__NONCE__';
  const P=(()=>{const w=window,c=w.chrome&&w.chrome.webview;if(c&&c.postMessage)return c.postMessage.bind(c);const k=w.webkit&&w.webkit.messageHandlers&&w.webkit.messageHandlers.ipc;if(k)return k.postMessage.bind(k);return w.ipc&&w.ipc.postMessage.bind(w.ipc)})();
  const J=JSON.stringify.bind(JSON);
  const send=u=>{try{P&&P(J({cmd:'icon',u:u,n:N}))}catch(e){}};
  let last='';
  const find=()=>{
    let best=null,bs=-Infinity;
    for(const l of document.querySelectorAll('link[rel~="icon" i]')){
      if(!l.href)continue;
      const m=/(\d+)x\d+/.exec((l.sizes&&l.sizes.value)||'');
      let s=m?+m[1]:16;                       // prefer the size nearest 32, never a huge one
      s=-Math.abs(s-32)-(s>64?1000:0);
      if(s>bs){bs=s;best=l.href}
    }
    return best||(location.origin+'/favicon.ico');
  };
  const go=()=>{const u=find();if(u&&u!==last&&/^https:/i.test(u)){last=u;send(u)}};
  const start=()=>{setTimeout(go,700);setTimeout(go,3500)};
  if(document.readyState==='loading')document.addEventListener('DOMContentLoaded',start,{once:true});else start();
})();
