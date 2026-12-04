(()=>{
  if(window.top!==window)return;
  const CFG=__SITECFG__;
  const host=location.hostname.toLowerCase().replace(/^www\./,'');
  const FLT='invert(1) hue-rotate(180deg)';
  let st=null;
  const effective=(force,site)=>{
    const m=(site&&site.mode)||'default';
    if(m==='off')return null;
    if(m==='custom')return Object.assign({t:'custom'},site);
    if(m==='dark'||(m==='default'&&force))return{t:'dark'};
    return null;
  };
  const cssFor=e=>{
    if(e.t==='dark')
      return 'html{filter:'+FLT+'!important;background:#fff!important}'
        +'img,picture,video,canvas,iframe,embed,object,svg image,[style*="background-image"]{filter:'+FLT+'!important}';
    const {bg,text,link}=e;
    let c='html,body{background-color:'+bg+'!important;color:'+text+'!important}'
      +'input,textarea,select{background-color:color-mix(in srgb,'+bg+' 88%,'+text+')!important;color:'+text+'!important}'
      +'html body a[href],html body a[href] *{color:'+link+'!important}';
    if(e.strong)
      c+='body *:not(img):not(picture):not(video):not(canvas):not(svg):not(iframe){background-color:transparent!important;color:'+text+'!important;border-color:color-mix(in srgb,'+text+' 25%,transparent)!important}'
        +'html body a[href],html body a[href] *{color:'+link+'!important}';
    return c;
  };
  const lumOf=c=>{
    const m=c&&c.match(/[\d.]+/g);
    if(!m||m.length<3)return null;
    if((m.length>3?+m[3]:1)<0.1)return null;
    return(0.2126*m[0]+0.7152*m[1]+0.0722*m[2])/255;
  };
  const pageIsDark=()=>{
    for(const e of [document.body,document.documentElement]){
      if(!e)continue;
      const v=lumOf(getComputedStyle(e).backgroundColor);
      if(v!=null)return v<0.4;
    }
    return false;
  };
  const remove=()=>{if(st){st.remove();st=null}};
  const mount=e=>{
    remove();
    if(!e)return;
    const make=()=>{
      st=document.createElement('style');st.textContent=cssFor(e);
      document.documentElement.appendChild(st);
      if(e.t==='dark'){
        // Pages that are already dark must not be inverted back to light.
        const chk=()=>{if(!st)return;st.disabled=true;const d=pageIsDark();st.disabled=false;if(d)remove()};
        if(document.readyState==='loading')document.addEventListener('DOMContentLoaded',()=>setTimeout(chk,0));else chk();
        addEventListener('load',()=>setTimeout(chk,300));
      }
    };
    if(document.documentElement)make();
    else new MutationObserver((_,o)=>{if(document.documentElement){o.disconnect();make()}}).observe(document,{childList:true});
  };
  Object.defineProperty(window,'__lumenSite',{configurable:true,value:c=>{try{mount(effective(c.force,c.site))}catch(e){}}});
  mount(effective(CFG.force,CFG.sites[host]));
})();
