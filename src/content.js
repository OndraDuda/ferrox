// Vkládá se do každé stránky (hlavní rám) ještě před jejími skripty.
// 1) klávesové zkratky prohlížeče fungují i když je fokus ve stránce
// 2) kosmetické filtry adblocku – sbírá třídy/id prvků a Rust vrátí CSS, které schová reklamy
// Servo zatím neumí `background-clip: text` (přechodový text) ani `-webkit-text-stroke` (obrysový
// text) – místo neviditelného textu ukážeme text v barvě obrysu, nebo v první viditelné barvě
// přechodu (např. nadpis „QUANTUM RACING SERIES“ na qrstv.eu). Běží jen v enginu Servo.
(() => {
  if (!window.__ferroxQ || window.__ferroxGradFix) return;
  window.__ferroxGradFix = true;
  const transparent = (c) => !c || c === 'transparent' || /rgba\([^)]*,\s*0(\.0+)?\)$/.test(c);
  // první barva přechodu, která není průhledná (lesk „průhledná → barva → průhledná“ začíná průhlednou)
  const firstColor = (bg) =>
    (bg.match(/rgba?\([^)]*\)|#[0-9a-f]{3,8}\b/gi) || []).find((c) => !transparent(c)) || '';
  // poloprůhledná barva → plná, aby text nebyl vidět jen napůl
  const opaque = (c) => c.replace(/^rgba\(([^,]+),([^,]+),([^,]+),[^)]*\)$/, 'rgb($1,$2,$3)');
  const fixEl = (el) => {
    if (el.dataset.ferroxGrad) return;
    let hasText = false;
    for (const n of el.childNodes) if (n.nodeType === 3 && n.data.trim()) { hasText = true; break; }
    if (!hasText) return;
    const cs = getComputedStyle(el);
    const fill = cs.webkitTextFillColor || cs.getPropertyValue('-webkit-text-fill-color');
    if (!transparent(cs.color) && !transparent(fill)) return;
    const gradient = !!cs.backgroundImage && cs.backgroundImage.includes('gradient');
    const strokeW = parseFloat(cs.getPropertyValue('-webkit-text-stroke-width')) || 0;
    const strokeC = cs.getPropertyValue('-webkit-text-stroke-color');
    const stroke = strokeW > 0 && !transparent(strokeC) ? strokeC : '';
    if (!gradient && !stroke) return;
    const parent = el.parentElement ? getComputedStyle(el.parentElement).color : '';
    const color = opaque(
      stroke || firstColor(cs.backgroundImage) || (transparent(parent) ? '' : parent) || '#ffffff',
    );
    el.dataset.ferroxGrad = '1';
    if (gradient) {
      el.style.setProperty('background-image', 'none', 'important');
      el.style.setProperty('background-color', 'transparent', 'important');
    }
    el.style.setProperty('color', color, 'important');
    el.style.setProperty('-webkit-text-fill-color', color, 'important');
    el.style.setProperty('-webkit-text-stroke-width', '0', 'important');
  };
  // Výkon: celá stránka se projde jen při načtení; potom jen nově přidané prvky
  // (dřív se při každé změně stránky znovu počítaly styly až 4000 prvků).
  const BUDGET = 4000;
  const fixTree = (root, budget) => {
    if (root.nodeType !== 1) return budget;
    fixEl(root);
    budget--;
    const all = root.getElementsByTagName('*');
    for (let i = 0; i < all.length && budget > 0; i++, budget--) fixEl(all[i]);
    return budget;
  };
  let added = [];
  let full = false;
  let pending = false;
  const run = () => {
    pending = false;
    if (full) {
      full = false;
      added = [];
      if (document.body) fixTree(document.body, BUDGET);
      return;
    }
    const list = added;
    added = [];
    let budget = BUDGET;
    for (const el of list) {
      if (budget <= 0) break;
      if (el.isConnected) budget = fixTree(el, budget);
    }
  };
  const schedule = (all) => {
    if (all === true) full = true;
    if (pending) return;
    pending = true;
    setTimeout(run, 400);
  };
  const go = () => {
    schedule(true);
    new MutationObserver((mutations) => {
      for (const m of mutations) {
        for (const n of m.addedNodes) {
          if (n.nodeType !== 1) continue;
          if (added.length < 300) added.push(n);
          else full = true;
        }
      }
      if (added.length || full) schedule();
    }).observe(document.documentElement, { childList: true, subtree: true });
  };
  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', go, { once: true });
  else go();
  addEventListener('load', () => schedule(true));
})();

// Servo: doplní funkce prohlížeče, které Servo zatím nemá a weby je volají bez kontroly
// (jinak spadnou celé skripty stránky → nefunkční menu, tlačítka, prázdná stránka).
// Doplní se jen to, co opravdu chybí – v jiném enginu se nic nemění.
(() => {
  if (!window.__ferroxQ || window.__ferroxPoly) return;
  window.__ferroxPoly = true;
  const def = (obj, name, value) => {
    if (obj && !(name in obj)) {
      try { Object.defineProperty(obj, name, { value, writable: true, configurable: true }); } catch (_) {}
    }
  };
  // requestIdleCallback – hlavně React, Next.js, analytika
  def(window, 'requestIdleCallback', function (cb, opts) {
    const start = Date.now();
    return setTimeout(() => cb({ didTimeout: false, timeRemaining: () => Math.max(0, 50 - (Date.now() - start)) }),
      Math.min((opts && opts.timeout) || 1, 1));
  });
  def(window, 'cancelIdleCallback', function (id) { clearTimeout(id); });
  // navigator.clipboard (ve Servu vypnuté) – tlačítka „Kopírovat“ na webech
  if (navigator && !navigator.clipboard) {
    const copy = (text) => new Promise((resolve, reject) => {
      const ta = document.createElement('textarea');
      ta.value = String(text);
      ta.setAttribute('readonly', '');
      ta.style.cssText = 'position:fixed;top:-1000px;opacity:0';
      (document.body || document.documentElement).appendChild(ta);
      ta.select();
      let ok = false;
      try { ok = document.execCommand('copy'); } catch (_) {}
      ta.remove();
      ok ? resolve() : reject(new DOMException('Kopírování se nepovedlo', 'NotAllowedError'));
    });
    def(navigator, 'clipboard', {
      writeText: copy,
      write: () => Promise.reject(new DOMException('Nepodporováno', 'NotAllowedError')),
      readText: () => Promise.reject(new DOMException('Čtení schránky stránkám nepovolujeme', 'NotAllowedError')),
      read: () => Promise.reject(new DOMException('Čtení schránky stránkám nepovolujeme', 'NotAllowedError')),
    });
  }
  // Element.checkVisibility()
  if (window.Element) def(Element.prototype, 'checkVisibility', function () {
    if (!this.isConnected) return false;
    const cs = getComputedStyle(this);
    return cs.display !== 'none' && cs.visibility !== 'hidden' && this.getClientRects().length > 0;
  });
  // ResizeObserver – UI knihovny (menu, posuvníky, grafy) bez něj nefungují
  if (!window.ResizeObserver) {
    window.ResizeObserver = class {
      constructor(cb) { this.cb = cb; this.els = new Map(); this.t = null; }
      observe(el) {
        if (this.els.has(el)) return;
        this.els.set(el, '');
        if (!this.t) this.t = setInterval(() => this.check(), 250);
        this.check();
      }
      unobserve(el) { this.els.delete(el); if (!this.els.size) this.disconnect(); }
      disconnect() { clearInterval(this.t); this.t = null; this.els.clear(); }
      check() {
        const changed = [];
        for (const [el, last] of this.els) {
          const r = el.getBoundingClientRect();
          const key = r.width + 'x' + r.height;
          if (key !== last) {
            this.els.set(el, key);
            const size = [{ inlineSize: r.width, blockSize: r.height }];
            changed.push({ target: el, contentRect: r, borderBoxSize: size, contentBoxSize: size, devicePixelContentBoxSize: size });
          }
        }
        if (changed.length) { try { this.cb(changed, this); } catch (e) { setTimeout(() => { throw e; }); } }
      }
    };
  }
})();

// Servo: dekorativní nekonečné animace (pohyblivá pozadí, „aurora“, světelné pruhy) se zastaví
// ve svém aktuálním vzhledu. Servo počítá CSS animace v hlavním vlákně – každý snímek znamená
// nový výpočet stylů a rozložení celé stránky, takže stálé animace na pozadí způsobují sekání
// i při posouvání. Krátké animace (načítací kolečka, blikání) a animace při najetí zůstávají.
(() => {
  if (!window.__ferroxQ || window.__ferroxCalm) return;
  window.__ferroxCalm = true;
  const secs = (v) => v.trim().endsWith('ms') ? parseFloat(v) / 1000 : parseFloat(v);
  const calmTree = (root, budget) => {
    const all = root.getElementsByTagName('*');
    for (let i = -1; i < all.length && budget > 0; i++, budget--) {
      const el = i < 0 ? root : all[i];
      if (el.dataset && el.dataset.ferroxCalm) continue;
      const cs = getComputedStyle(el);
      if (!cs.animationName || cs.animationName === 'none' || !cs.animationIterationCount.includes('infinite')) continue;
      const longest = Math.max(...cs.animationDuration.split(',').map(secs).filter((n) => !isNaN(n)), 0);
      const r = el.getBoundingClientRect();
      if (longest >= 3 || r.width * r.height > 60000) {
        el.dataset.ferroxCalm = '1';
        el.style.setProperty('animation-play-state', 'paused', 'important');
      }
    }
    return budget;
  };
  let added = [];
  let timer = null;
  const run = () => {
    timer = null;
    const list = added;
    added = [];
    let budget = 3000;
    for (const el of list) if (el.isConnected && budget > 0) budget = calmTree(el, budget);
  };
  const start = () => {
    if (!document.body) return;
    calmTree(document.body, 4000);
    new MutationObserver((ms) => {
      for (const m of ms) for (const n of m.addedNodes) if (n.nodeType === 1 && added.length < 200) added.push(n);
      if (added.length && !timer) timer = setTimeout(run, 500);
    }).observe(document.body, { childList: true, subtree: true });
  };
  // až po úvodních animacích (najetí prvků při načtení doběhne normálně)
  addEventListener('load', () => setTimeout(start, 1500));
})();

// Servo: pozná stránku, která v něm nefunguje (chybí jí funkce prohlížeče, zůstala prázdná),
// a řekne Ferroxu, ať ji otevře v systémovém enginu. Jen hlavní rám, jen v Servu.
(() => {
  if (!window.__ferroxQ || window.__ferroxBroken || window.top !== window || !/^https?:/.test(location.protocol)) return;
  window.__ferroxBroken = true;
  const start = Date.now();
  let errors = 0;
  let reported = false;
  const report = (reason) => {
    if (reported) return;
    reported = true;
    try { window.ipc.postMessage(JSON.stringify({ t: 'servo_broken', reason: String(reason).slice(0, 200) })); } catch (_) {}
  };
  // počítadlo snímků requestAnimationFrame (animace kreslené JavaScriptem, hlavně do <canvas>)
  let rafCalls = 0;
  const nativeRaf = window.requestAnimationFrame;
  if (nativeRaf) {
    window.requestAnimationFrame = function (cb) { rafCalls++; return nativeRaf.call(window, cb); };
  }
  // typické chyby, když stránka volá něco, co Servo zatím neumí
  const MISSING = /is not a function|is not defined|is not a constructor|not supported|not implemented|NotSupportedError/i;
  const onError = (msg) => {
    if (reported || Date.now() - start > 20000 || !msg) return;
    if (MISSING.test(msg) && ++errors >= 3) report('chyby JavaScriptu: ' + msg);
  };
  addEventListener('error', (e) => { if (e && e.message) onError(e.message); }, true);
  addEventListener('unhandledrejection', (e) => {
    const r = e && e.reason;
    onError(r && (r.message || String(r)));
  });
  // design postavený na CSS, které Servo zatím neumí (barvy z Tailwindu 4, :has(), @container…)
  // → stránka by byla rozházená nebo bez barev. Co Servo umí, se zjistí přímo v něm (CSS.supports),
  // takže až to novější Servo bude umět, přestane se přepínat samo.
  const CSS_FEATURES = [
    ['barvy oklch()/oklab()', 'color: oklch(50% 0.1 200)', /\bokl(?:ch|ab)\(/g],
    ['barvy lch()/lab()', 'color: lch(50% 30 200)', /(?:^|[^k-])\b(?:lch|lab)\(/g],
    ['color-mix()', 'color: color-mix(in srgb, red, blue)', /\bcolor-mix\(/g],
    ['selektor :has()', 'selector(:has(a))', /:has\(/g],
    ['@container', 'container-type: inline-size', /@container\b/g],
    ['subgrid', 'grid-template-columns: subgrid', /\bsubgrid\b/g],
    ['relativní barvy', 'color: rgb(from red r g b)', /\b(?:rgb|hsl|oklch)\(\s*from\b/g],
  ];
  const supports = (t) => {
    try { return t.startsWith('selector(') ? CSS.supports(t) : CSS.supports(t.slice(0, t.indexOf(':')), t.slice(t.indexOf(':') + 1).trim()); }
    catch (_) { return true; }   // nevíme → raději nepřepínat
  };
  const missing = CSS_FEATURES.filter(([, test]) => !supports(test));
  const checkCss = async () => {
    if (!missing.length || reported || !document.head) return;
    let css = '';
    for (const st of document.querySelectorAll('style')) css += st.textContent;
    const links = [...document.querySelectorAll('link[rel~="stylesheet"][href]')].slice(0, 12);
    for (const l of links) {
      if (css.length > 3e6) break;
      try { css += await (await fetch(l.href, { cache: 'force-cache', credentials: 'omit' })).text(); } catch (_) {}
    }
    for (const [name, , re] of missing) {
      const hits = (css.match(re) || []).length;
      if (hits >= 8) { report('nepodporované CSS: ' + name + ' (' + hits + '×)'); return; }
    }
  };
  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', () => setTimeout(checkCss, 300), { once: true });
  else setTimeout(checkCss, 300);

  // stránka plná skriptů, ale po načtení prázdná (aplikace se v Servu nerozběhla)
  addEventListener('load', () => setTimeout(() => {
    const b = document.body;
    if (!b || reported) return;
    // velké animace kreslené do <canvas> (částice, 3D, pozadí) – kreslení na canvas je v Servu
    // zatím pomalé → web by se sekal; v systémovém enginu poběží plynule
    const vw = innerWidth * innerHeight;
    const canvasArea = [...b.querySelectorAll('canvas')].reduce((s, c) => {
      const r = c.getBoundingClientRect();
      return s + Math.max(0, Math.min(r.right, innerWidth) - Math.max(r.left, 0)) * Math.max(0, Math.min(r.bottom, innerHeight) - Math.max(r.top, 0));
    }, 0);
    if (canvasArea > vw * 0.15) {
      const before = rafCalls;
      setTimeout(() => { if (rafCalls - before >= 40) report('animace na canvasu (v Servu pomalé)'); }, 2000);
    }
    // video, které Servo neumí přehrát (chybí kodeky) → systémový engine
    const v = b.querySelector('video');
    if (v && v.getBoundingClientRect().width > 200) {
      const t = document.createElement('video');
      const can = (type) => { try { return t.canPlayType(type) !== ''; } catch (_) { return false; } };
      if (!can('video/mp4; codecs="avc1.42E01E"') && !can('video/webm; codecs="vp9"')) { report('video se v Servu nepřehraje'); return; }
      if (v.error) { report('chyba videa'); return; }
    }
    const text = (b.innerText || '').trim().length;
    const media = b.querySelector('img, video, canvas, svg, iframe, picture, embed, object');
    if (text < 30 && !media && document.scripts.length >= 3) report('prázdná stránka');
  }, 4000));
})();

(() => {
  if (window.__ferrox) return;
  window.__ferrox = true;

  // tajné číslo od Ferroxu pro zprávy o heslech – jen v tomto uzávěru, skript stránky ho nepřečte
  let N = '';
  try {
    Object.defineProperty(window, '__ferroxSetN', {
      value: (n) => { N = String(n || ''); }, writable: false, configurable: false, enumerable: false,
    });
  } catch (_) {}

  const post = (msg) => {
    try { window.ipc.postMessage(JSON.stringify(msg)); } catch (_) {}
  };
  // zpráva, která musí dorazit i když stránka hned odchází (Servo: přes požadavek, ne frontu)
  const postNow = (msg) => {
    if (window.__ferroxQ) {
      try {
        fetch('https://ferrox.internal/ipc?m=' + encodeURIComponent(JSON.stringify(msg)), { mode: 'no-cors', keepalive: true, credentials: 'omit' }).catch(() => {});
      } catch (_) {}
    }
    post(msg);
  };

  // ---------- klávesové zkratky ----------
  addEventListener('keydown', (e) => {
    const k = e.key.toLowerCase();
    let combo = null;
    const mod = e.ctrlKey || e.metaKey;   // Ctrl na Windows/Linuxu, Cmd na Macu
    // Ctrl+1…9 (na české klávesnici i Ctrl+ě…í) = karta podle pořadí
    const tabn = k.length !== 1 ? 0 : '123456789'.includes(k) ? +k : 'ěščřžýáí'.indexOf(k) >= 0 ? 'ěščřžýáí'.indexOf(k) + 2 : 0;
    if (mod && !e.altKey && e.shiftKey && e.code === 'KeyT') combo = 'reopentab';
    else if (mod && !e.altKey && e.shiftKey && e.code === 'KeyN') combo = 'private';
    else if (mod && !e.altKey && tabn >= 1) combo = 'tab' + tabn;
    else if (mod && !e.altKey) {
      if (k === 't') combo = 'newtab';
      else if (k === 'w') combo = 'closetab';
      else if (k === '[') combo = 'back';
      else if (k === ']') combo = 'forward';
      else if (k === 'l') combo = 'focusurl';
      else if (k === 'r') combo = 'reload';
      else if (k === 'd') combo = 'bookmark';
      else if (k === 'tab') combo = e.shiftKey ? 'prevtab' : 'nexttab';
      else if (k === 'pageup') combo = 'prevtab';
      else if (k === 'pagedown') combo = 'nexttab';
    } else if (e.altKey && !mod) {
      if (k === 'arrowleft') combo = 'back';
      else if (k === 'arrowright') combo = 'forward';
      else if (k === 'home') combo = 'home';
    } else if (!mod && !e.altKey) {
      if (k === 'f5') combo = 'reload';
      else if (k === 'f11') combo = 'fullscreen';
      else if (k === 'f12') combo = 'devtools';
    }
    if (combo) {
      e.preventDefault();
      e.stopPropagation();
      post({ t: 'key', k: combo });
    }
  }, true);

  // ---------- kosmetické filtry (jen hlavní stránka, ne iframy) ----------
  if (!/^https?:/.test(location.protocol) || window.top !== window) return;

  let styleEl = null;
  window.__rbCss = (css) => {
    if (!css) return;
    if (!styleEl || !styleEl.isConnected) {
      styleEl = document.createElement('style');
      styleEl.id = '__rb_shields';
      (document.head || document.documentElement).appendChild(styleEl);
    }
    styleEl.textContent += css;
  };

  // Pokročilá (procedurální) pravidla uBlock Origin: :has-text(), :upward(), :matches-css(),
  // :style(), :remove()… – Rust pošle JSON z adblock-rust, tady se provedou a při změnách
  // stránky (nekonečné scrollování, načítané příspěvky) se zopakují.
  const toMatcher = (arg) => {
    const m = /^\/(.+)\/([dgimsuy]*)$/.exec(arg || '');
    if (m) { try { const re = new RegExp(m[1], m[2]); return (t) => re.test(t); } catch (_) { return () => false; } }
    return (t) => t.includes(arg);
  };
  const attrMatcher = (arg) => {
    const i = arg.indexOf('=');
    const unq = (v) => v.trim().replace(/^"(.*)"$/, '$1');
    const name = toMatcher(unq(i < 0 ? arg : arg.slice(0, i)));
    const value = i < 0 ? null : toMatcher(unq(arg.slice(i + 1)));
    return (el) => [...el.attributes].some((a) => name(a.name) && (!value || value(a.value)));
  };
  const cssMatcher = (arg, pseudo) => {
    const i = arg.indexOf(':');
    if (i < 0) return () => false;
    const prop = arg.slice(0, i).trim();
    const value = toMatcher(arg.slice(i + 1).trim());
    return (el) => value(getComputedStyle(el, pseudo).getPropertyValue(prop));
  };
  const step = (nodes, op, first) => {
    const out = new Set();
    const add = (n) => { if (n && n.nodeType === 1) out.add(n); };
    switch (op.type) {
      case 'css-selector':
        if (first) document.querySelectorAll(op.arg).forEach(add);
        else for (const n of nodes) n.querySelectorAll(':scope ' + op.arg).forEach(add);
        break;
      case 'has-text': { const t = toMatcher(op.arg); for (const n of nodes) if (t(n.textContent || '')) add(n); break; }
      case 'min-text-length': { const len = parseInt(op.arg, 10) || 0; for (const n of nodes) if ((n.textContent || '').length >= len) add(n); break; }
      case 'matches-attr': { const t = attrMatcher(op.arg); for (const n of nodes) if (t(n)) add(n); break; }
      case 'matches-css': { const t = cssMatcher(op.arg); for (const n of nodes) if (t(n)) add(n); break; }
      case 'matches-css-before': { const t = cssMatcher(op.arg, '::before'); for (const n of nodes) if (t(n)) add(n); break; }
      case 'matches-css-after': { const t = cssMatcher(op.arg, '::after'); for (const n of nodes) if (t(n)) add(n); break; }
      case 'matches-path': { if (toMatcher(op.arg)(location.pathname + location.search)) nodes.forEach(add); break; }
      case 'upward': {
        const k = Number(op.arg);
        for (const n of nodes) {
          if (Number.isInteger(k) && k > 0) { let p = n; for (let i = 0; i < k && p; i++) p = p.parentElement; add(p); }
          else add(n.parentElement && n.parentElement.closest(op.arg));
        }
        break;
      }
      case 'xpath':
        for (const n of nodes) {
          const r = document.evaluate(op.arg, n, null, XPathResult.ORDERED_NODE_SNAPSHOT_TYPE, null);
          for (let i = 0; i < r.snapshotLength; i++) add(r.snapshotItem(i));
        }
        break;
      default: return [];
    }
    return [...out];
  };
  const applyStyle = (el, decls) => {
    for (const d of String(decls).split(';')) {
      const i = d.indexOf(':');
      if (i < 0) continue;
      const imp = /!\s*important\s*$/i.test(d);
      el.style.setProperty(d.slice(0, i).trim(), d.slice(i + 1).replace(/!\s*important\s*$/i, '').trim(), imp ? 'important' : '');
    }
  };
  const runRule = (rule) => {
    let nodes = [document.documentElement];
    (rule.selector || []).forEach((op, i) => { if (nodes.length || i === 0) nodes = step(nodes, op, i === 0); });
    const a = rule.action;
    for (const el of nodes) {
      if (el === document.documentElement || el === document.body) {
        if (a && a.type === 'style') applyStyle(el, a.arg);   // :style() na body/html (např. odblokování scrollu)
        continue;
      }
      if (!a) el.style.setProperty('display', 'none', 'important');
      else if (a.type === 'remove') el.remove();
      else if (a.type === 'style') applyStyle(el, a.arg);
      else if (a.type === 'remove-attr') el.removeAttribute(a.arg);
      else if (a.type === 'remove-class') el.classList.remove(a.arg);
    }
  };
  let procRules = [];
  let procTimer = null;
  const runAll = () => {
    procTimer = null;
    for (const r of procRules) { try { runRule(r); } catch (_) {} }
  };
  window.__rbProcedural = (list) => {
    for (const j of list || []) { try { procRules.push(JSON.parse(j)); } catch (_) {} }
    if (!procRules.length) return;
    const go = () => {
      runAll();
      new MutationObserver(() => { if (!procTimer) procTimer = setTimeout(runAll, 300); })
        .observe(document.documentElement, { childList: true, subtree: true });
    };
    if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', go, { once: true });
    else go();
  };

  // Rust zavolá __rbEnable(css), jen když jsou štíty pro tento web zapnuté.
  let ytTimer = null;
  window.__rbEnable = (css) => {
    window.__rbCss(css);
    // YouTube: reklamy ve videu jdou ze stejného serveru jako video, proto je přeskakujeme
    if (!ytTimer && /(^|\.)youtube\.com$/.test(location.hostname)) {
      ytTimer = setInterval(() => {
        const player = document.querySelector('.html5-video-player');
        if (!player || !player.classList.contains('ad-showing')) return;
        const v = player.querySelector('video');
        if (v && isFinite(v.duration) && v.duration > 0) { v.muted = true; v.currentTime = v.duration; }
        document.querySelectorAll('.ytp-ad-skip-button, .ytp-ad-skip-button-modern, .ytp-skip-ad-button')
          .forEach((b) => b.click());
      }, 500);
    }
  };

  // stránkově specifická pravidla (např. example.com##.banner)
  post({ t: 'cosmetic', url: location.href });

  const seenClasses = new Set();
  const seenIds = new Set();
  let newClasses = [];
  let newIds = [];
  let timer = null;

  const collect = (el) => {
    if (el.nodeType !== 1) return;
    if (el.id && !seenIds.has(el.id)) { seenIds.add(el.id); newIds.push(el.id); }
    const cl = el.classList;
    if (cl) for (const c of cl) if (!seenClasses.has(c)) { seenClasses.add(c); newClasses.push(c); }
  };

  const flush = () => {
    timer = null;
    if (!newClasses.length && !newIds.length) return;
    post({ t: 'classes', c: newClasses, i: newIds });
    newClasses = [];
    newIds = [];
  };
  const schedule = () => { if (!timer) timer = setTimeout(flush, 250); };

  const scanAll = () => {
    document.querySelectorAll('[id],[class]').forEach(collect);
    schedule();
  };


  // ---------- hesla: nabídnout uložení po přihlášení + automatické vyplnění ----------
  const pwFields = () => [...document.querySelectorAll('input[type=password]')].filter((i) => !i.disabled);
  const userFieldFor = (pw) => {
    const scope = pw.form || document;
    const inputs = [...scope.querySelectorAll('input')].filter((i) =>
      !i.disabled && /^(text|email|tel|)$/i.test(i.type) && i.offsetParent !== null);
    const before = inputs.filter((i) => i.compareDocumentPosition(pw) & Node.DOCUMENT_POSITION_FOLLOWING);
    const named = before.find((i) => /user|login|mail|name|jmeno|uziv/i.test(i.name + ' ' + i.id + ' ' + i.autocomplete));
    return named || before[before.length - 1] || null;
  };
  let lastSent = '';
  const capture = () => {
    const pw = pwFields().find((i) => i.value);
    if (!pw) return;
    const user = userFieldFor(pw);
    const username = user ? user.value.trim() : '';
    const key = username + '\u0000' + pw.value;
    if (key === lastSent) return;
    lastSent = key;
    postNow({ t: 'login_save', origin: location.origin, username, password: pw.value, n: N });
  };
  addEventListener('submit', capture, true);
  addEventListener('keydown', (e) => { if (e.key === 'Enter' && e.target && e.target.type === 'password') capture(); }, true);
  addEventListener('click', (e) => {
    const b = e.target && e.target.closest && e.target.closest('button, input[type=submit], [role=button]');
    if (b && pwFields().some((i) => i.value)) setTimeout(capture, 0);
  }, true);
  addEventListener('pagehide', capture);

  const setValue = (input, value) => {
    const proto = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value');
    if (proto && proto.set) proto.set.call(input, value); else input.value = value;
    input.dispatchEvent(new Event('input', { bubbles: true }));
    input.dispatchEvent(new Event('change', { bubbles: true }));
  };
  let logins = null;
  // Rust zavolá __ferroxFill([{username, password}]) jen pro přesně tento původ.
  // Nepřepisovatelné – skript stránky si ji nemůže podstrčit a hesla odchytit.
  Object.defineProperty(window, '__ferroxFill', {
    value: (list) => { logins = list || []; fill(); },
    writable: false, configurable: false, enumerable: false,
  });
  const fill = () => {
    if (!logins || !logins.length) return;
    for (const pw of pwFields()) {
      // jen viditelná pole (do skrytých by heslo „vyplnil“ jen podvodný formulář)
      if (pw.value || pw.dataset.ferroxFilled || !pw.getClientRects().length) continue;
      const user = userFieldFor(pw);
      const typed = user && user.value.trim();
      const login = (typed && logins.find((l) => l.username === typed)) || logins[0];
      if (user && !user.value) setValue(user, login.username);
      setValue(pw, login.password);
      pw.dataset.ferroxFilled = '1';
      pw.style.backgroundColor = 'rgba(255,106,61,.10)';
    }
  };
  // Hesla se vyplní až po akci uživatele (klik / Tab do přihlašovacího pole), ne samy při
  // načtení – jinak by je skrytý formulář přidaný cizím skriptem dostal bez vědomí uživatele.
  let asked = false;
  let userWants = false;
  const isLoginField = (t) => t && t.tagName === 'INPUT' &&
    (t.type === 'password' || pwFields().some((pw) => userFieldFor(pw) === t));
  const onUserField = (t) => {
    if (!isLoginField(t)) return;
    userWants = true;
    lookForLogin();
  };
  addEventListener('pointerdown', (e) => { if (e.isTrusted) onUserField(e.target); }, true);
  addEventListener('mousedown', (e) => { if (e.isTrusted) onUserField(e.target); }, true);
  addEventListener('keyup', (e) => { if (e.isTrusted && e.key === 'Tab') onUserField(document.activeElement); }, true);
  const lookForLogin = () => {
    if (!userWants || !pwFields().length) return;
    if (!asked) { if (!N) return; asked = true; post({ t: 'login_query', origin: location.origin, n: N }); }
    else fill();
  };

  const start = () => {
    lookForLogin();
    scanAll();
    new MutationObserver((mutations) => {
      for (const m of mutations) {
        if (m.type === 'attributes') collect(m.target);
        else for (const n of m.addedNodes) {
          if (n.nodeType !== 1) continue;
          collect(n);
          if (n.querySelectorAll) n.querySelectorAll('[id],[class]').forEach(collect);
        }
      }
      schedule();
      lookForLogin();
    }).observe(document.documentElement, {
      childList: true, subtree: true, attributes: true, attributeFilter: ['class', 'id'],
    });
  };

  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', start);
  else start();
})();
