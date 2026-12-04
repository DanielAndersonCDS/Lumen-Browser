(()=>{
  if(window.top!==window)return;
  const N='__NONCE__',J=JSON.stringify.bind(JSON);
  let P=window.ipc&&window.ipc.postMessage.bind(window.ipc),last='';
  const pick=()=>{
    let best='',bs=1e9;
    for(const l of document.querySelectorAll('link[rel~="icon"],link[rel="shortcut icon"],link[rel="apple-touch-icon"]')){
      const h=l.href;if(!h)continue;
      const m=/(\d+)x\d+/.exec((l.sizes&&l.sizes.value)||'');
      const score=m?Math.abs(+m[1]-32):(/apple/.test(l.rel)?60:50);
      if(score<bs){bs=score;best=h}
    }
    return best||(/^https?:$/.test(location.protocol)?location.origin+'/favicon.ico':'');
  };
  const send=()=>{
    const u=pick();
    if(!u||u===last)return;
    last=u;
    try{P=P||(window.ipc&&window.ipc.postMessage.bind(window.ipc));P&&P(J({cmd:'icon',url:u,n:N}))}catch(e){}
  };
  addEventListener('DOMContentLoaded',()=>{
    send();
    if(document.head)new MutationObserver(send).observe(document.head,{childList:true,subtree:true,attributes:true,attributeFilter:['href','rel']});
  });
  addEventListener('load',send);
})();
