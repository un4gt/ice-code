// This isolated world has its own CDP binding. Page scripts can change the
// shared DOM, but cannot call the binding or synthesize trusted input.
(() => {
  const send = value => __iceHtmlBridge(JSON.stringify(value));
  let pointer, previous, height;
  function report() {
    const el = pointer && document.elementFromPoint(pointer.x, pointer.y);
    let mask = 0;
    for (let node = el; node; node = node.parentElement) {
      const style = getComputedStyle(node);
      if (node === document.scrollingElement || /auto|scroll/.test(style.overflowY)) {
        if (node.scrollTop > 0) mask |= 1;
        if (node.scrollHeight > node.clientHeight + node.scrollTop + 1) mask |= 2;
      }
      if (node === document.scrollingElement || /auto|scroll/.test(style.overflowX)) {
        if (node.scrollLeft > 0) mask |= 4;
        if (node.scrollWidth > node.clientWidth + node.scrollLeft + 1) mask |= 8;
      }
    }
    const active = document.activeElement;
    let caret = null;
    if (active?.matches("textarea,input:not([type]),input:is([type=text],[type=search],[type=password],[type=email],[type=tel],[type=url],[type=number])") || active?.isContentEditable) {
      let rect = active.getBoundingClientRect();
      const selection = getSelection();
      if (active.isContentEditable && selection.rangeCount) {
        rect = selection.getRangeAt(0).getBoundingClientRect();
      } else if (typeof active.selectionStart === "number") {
        const measure = document.createElement("canvas").getContext("2d");
        const style = getComputedStyle(active);
        measure.font = style.font;
        const lines = active.value.slice(0, active.selectionStart).split("\n");
        const lineHeight = parseFloat(style.lineHeight) || parseFloat(style.fontSize)*1.2;
        const x = measure.measureText(lines.at(-1)).width + parseFloat(style.paddingLeft) - active.scrollLeft;
        rect = {left:rect.left + Math.min(rect.width,x),top:rect.top + parseFloat(style.paddingTop) + lineHeight*(lines.length-1) - active.scrollTop,height:lineHeight};
      }
      caret = [rect.left,rect.top,rect.height];
    }
    const state = JSON.stringify({type:"pointer",mask,caret,cursor:el ? getComputedStyle(el).cursor : "auto"});
    if (previous !== state) {previous = state; __iceHtmlBridge(state);}
  }
  addEventListener("mousemove", e => {pointer = {x:e.clientX,y:e.clientY};report();}, true);
  for (const type of ["focusin","focusout","scroll","selectionchange","input","resize"])
    addEventListener(type,report,true);
  addEventListener("DOMContentLoaded", () => {
    new ResizeObserver(() => {
      const next = Math.ceil(document.documentElement.getBoundingClientRect().height);
      if (next && height !== next) send({type:"size",height:height=next});
      report();
    }).observe(document.documentElement);
  });
  addEventListener("click", e => {
    if (!e.isTrusted || e.defaultPrevented) return;
    const a = e.target.closest("a[href]");
    if (a && /^https?:/.test(a.href)) {
      e.preventDefault();
      send({type:"link",url:a.href});
    } else if (e.target.tagName === "IMG" && !e.target.closest("a,button,[role=button]")) {
      const images = [...document.images].filter(i=>i.naturalWidth && /^(https:|data:image\/)/i.test(i.currentSrc));
      const index = images.indexOf(e.target);
      if (index < 0) return;
      let size = 0;
      const urls = images.map(i=>i.currentSrc);
      for (const url of urls) size += url.length;
      if (size < 30*1024*1024 && urls.length < 64) send({type:"images",urls,index});
      else send({type:"images",urls:[urls[index]],index:0});
    }
  });
  // Native select popups live outside the captured compositor surface.
  let popup;
  function dismiss() {popup?.remove();popup = null;}
  function show(select) {
    dismiss();
    const rect = select.getBoundingClientRect();
    popup = document.createElement("div");
    popup.setAttribute("role","listbox");
    const below = innerHeight - rect.bottom;
    const above = below < 150 && rect.top > below;
    Object.assign(popup.style,{
      position:"fixed",zIndex:"2147483647",overflow:"auto",boxSizing:"border-box",
      left:rect.left+"px",width:rect.width+"px",font:getComputedStyle(select).font,
      [above?"bottom":"top"]:(above ? innerHeight-rect.top : rect.bottom)+"px",
      maxHeight:Math.max(28,Math.min(260,above ? rect.top : below))+"px",
      background:"var(--popover,Canvas)",color:"var(--popover-foreground,CanvasText)",
      border:"1px solid var(--border,GrayText)",borderRadius:"var(--radius,6px)",padding:"3px"
    });
    const options = [...select.options];
    let index = select.selectedIndex;
    function highlight(next) {
      if (next < 0 || next >= options.length || options[next].matches(":disabled")) return;
      if (popup.children[index]) popup.children[index].style.background="";
      index=next;
      const item=popup.children[next];
      item.style.background="color-mix(in srgb, var(--ring, Highlight) 24%, transparent)";
      if (item.offsetTop < popup.scrollTop) popup.scrollTop = item.offsetTop;
      if (item.offsetTop+item.offsetHeight > popup.scrollTop+popup.clientHeight)
        popup.scrollTop = item.offsetTop+item.offsetHeight-popup.clientHeight;
    }
    function commit() {
      dismiss();
      if (index === select.selectedIndex) return;
      select.selectedIndex=index;
      for (const type of ["input","change"]) select.dispatchEvent(new Event(type,{bubbles:true}));
    }
    options.forEach((option,i)=>{
      const item=document.createElement("div");
      item.setAttribute("role","option");
      item.textContent=option.label;
      item.style.padding="5px 8px";
      if (option.matches(":disabled")) item.style.opacity=".45";
      else {
        item.onmouseenter=()=>highlight(i);
        item.onclick=()=>{highlight(i);commit();};
      }
      popup.append(item);
    });
    popup.onmousedown=e=>e.preventDefault();
    popup.key=e=>{
      if (e.key==="Enter") commit();
      else if (e.key==="Escape") dismiss();
      else if (e.key==="ArrowUp" || e.key==="ArrowDown") {
        const step=e.key==="ArrowUp"?-1:1;
        let next=index+step;
        while (options[next]?.matches(":disabled")) next+=step;
        highlight(next);
      } else {dismiss();return;}
      e.preventDefault();e.stopPropagation();
    };
    document.body.append(popup);
    highlight(index);
  }
  addEventListener("mousedown",e=>{
    if (!e.isTrusted || popup?.contains(e.target)) return;
    dismiss();
    const select=e.target.closest("select");
    if (select && !select.multiple && select.size<=1 && !select.disabled) {
      e.preventDefault();select.focus();show(select);
    }
  },true);
  addEventListener("keydown", e=>{
    if (popup) popup.key(e);
    else if (e.target.matches("select:not([multiple])") && ["Enter"," "].includes(e.key)) {
      e.preventDefault();show(e.target);
    }
  },true);
  addEventListener("blur",dismiss);
})();
