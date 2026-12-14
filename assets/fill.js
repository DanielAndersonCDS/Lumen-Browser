(()=>{
  // Runs only when you press Fill. Fills the visible login fields of this page; never submits anything.
  const U=__U__,P=__P__;
  const vis=e=>{const r=e.getBoundingClientRect(),s=getComputedStyle(e);return r.width>0&&r.height>0&&s.visibility!=='hidden'&&s.display!=='none'&&!e.disabled&&!e.readOnly};
  const setv=(el,v)=>{const d=Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,'value');d.set.call(el,v);el.dispatchEvent(new Event('input',{bubbles:true}));el.dispatchEvent(new Event('change',{bubbles:true}))};
  const inputs=[...document.querySelectorAll('input')].filter(vis);
  const pw=inputs.find(i=>i.type==='password');
  const texty=i=>/^(text|email|tel|)$/i.test(i.getAttribute('type')||'text');
  let user=null;
  if(pw){
    const before=inputs.slice(0,inputs.indexOf(pw)).filter(texty);
    user=before.length?before[before.length-1]:null;
  }else{
    user=inputs.find(i=>texty(i)&&/user|email|login|account|id/i.test((i.name||'')+(i.id||'')+(i.autocomplete||'')))||null;
  }
  if(user&&U)setv(user,U);
  if(pw)setv(pw,P);
  return {u:!!(user&&U),p:!!pw};
})()
