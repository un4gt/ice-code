(() => {
  const root = document.documentElement;
  const params = new URLSearchParams(location.hash.slice(1));
  const apply = (mode, variables) => {
    if (mode === "dark" || mode === "light") root.style.colorScheme = mode;
    for (const [key, value] of Object.entries(variables ?? {})) {
      if (key.startsWith("--") && typeof value === "string") root.style.setProperty(key, value);
    }
  };
  try {
    const initial = JSON.parse(params.get("t3-theme"));
    if (initial) apply(initial.appearance, initial.variables);
  } catch {}
  addEventListener("message", ({source, data}) => {
    if (source === parent && data?.method === "ui/notifications/host-context-changed")
      apply(data.params?.theme, data.params?.styles?.variables);
  });
  if (params.has("t3-contain-scroll")) {
    const scroll = Element.prototype.scrollIntoView;
    Element.prototype.scrollIntoView = function(options) {
      return scroll.call(this, {block: options === false ? "end" : "start", ...options, container:"nearest"});
    };
  }
  if (parent === window) return;
  const send = (method, params) => parent.postMessage({jsonrpc:"2.0", method, params}, "*");
  let height = 0;
  new ResizeObserver(() => {
    const next = Math.ceil(root.getBoundingClientRect().height);
    if (height !== next) send("ui/notifications/size-changed", {height: height = next});
  }).observe(root);
  addEventListener("click", event => {
    if (!event.isTrusted || event.defaultPrevented) return;
    const link = event.target.closest("a[href]");
    if (link && /^https?:/.test(link.href)) {
      event.preventDefault();
      parent.postMessage({jsonrpc:"2.0", id:Date.now(), method:"ui/open-link",
        params:{url:link.href, ctrlKey:event.ctrlKey, metaKey:event.metaKey}}, "*");
    } else if (event.target.tagName === "IMG" && !event.target.closest("button,a")) {
      const images = [...document.images];
      send("t3/notifications/open-image", {src:event.target.src, name:event.target.alt,
        images:images.map(image=>({src:image.currentSrc || image.src,name:image.alt})), index:images.indexOf(event.target)});
    }
  });
})();
