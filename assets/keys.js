(()=>{
  if(window.__lumenKeys)return;window.__lumenKeys=1;
  const N='__NONCE__',J=JSON.stringify.bind(JSON);
  // The browser channel is captured now, before any page script can replace it.
  const P=(()=>{const w=window,c=w.chrome&&w.chrome.webview;if(c&&c.postMessage)return c.postMessage.bind(c);const k=w.webkit&&w.webkit.messageHandlers&&w.webkit.messageHandlers.ipc;if(k)return k.postMessage.bind(k);return w.ipc&&w.ipc.postMessage.bind(w.ipc)})();
  const send=o=>{try{o.n=N;P&&P(J(o))}catch(e){}};
  addEventListener('keydown',e=>{
    if(!e.isTrusted||!e.ctrlKey||e.altKey||e.metaKey)return;
    const k=e.key.toLowerCase();
    let c=null;
    if(e.shiftKey){
      if(k==='t')c='reopen';else if(k==='n')c='private';else if(k==='r')c='reader';
      else if(k==='h')c='hide';else if(k==='u')c='unhide';else if(k==='b')c='bookmarks';
      else if(k==='tab')c='prev';else if(k==='l')c='fill';else if(k==='e')c='split';
    }else{
      if(k==='l')c='address';else if(k==='t')c='new';else if(k==='w')c='close';
      else if(k==='d')c='bookmark';else if(k==='y')c='history';else if(k==='b')c='fold';
      else if(k==='tab')c='next';else if(k===',')c='settings';else if(k>='1'&&k<='9')c='tab'+k;
    }
    if(!c)return;
    e.preventDefault();e.stopPropagation();
    send({cmd:'key',combo:c});
  },true);
  // Split view: tell the browser which pane you are working in (it makes that tab the active one).
  let lf=0;const fo=()=>{const t=Date.now();if(t-lf>250){lf=t;send({cmd:'focus'})}};
  addEventListener('pointerdown',e=>{if(e.isTrusted)fo()},true);
  addEventListener('focus',fo);
})();
