(()=>{
  if(window.top!==window)return;
  const css='ins.adsbygoogle,.adsbygoogle,[id^="div-gpt-ad"],[id^="google_ads"],[aria-label="Advertisement"],.taboola,[id^="taboola-"],.OUTBRAIN,[id^="outbrain_"]{display:none!important}';
  const add=()=>{const s=document.createElement('style');s.textContent=css;(document.head||document.documentElement).appendChild(s)};
  if(document.documentElement)add();else new MutationObserver((_,o)=>{if(document.documentElement){o.disconnect();add()}}).observe(document,{childList:true});
})();
