// Vkládá se do každé stránky (hlavní rám) ještě před jejími skripty.
// 1) klávesové zkratky prohlížeče fungují i když je fokus ve stránce
// 2) kosmetické filtry adblocku – sbírá třídy/id prvků a Rust vrátí CSS, které schová reklamy
// Stránka s tmavým `color-scheme`, ale bez vlastního pozadí: Servo pod ni nakreslí bílou → doplnit
// tmavé pozadí, jinak by byl světlý text na bílé. Běží jen v enginu Servo.
(() => {
  if (!window.__ferroxQ || window.__ferroxCanvas) return;
  window.__ferroxCanvas = true;
  const none = (c) => !c || c === 'transparent' || /,\s*0\)$/.test(c);
  const fix = () => {
    const root = document.documentElement, cs = root && getComputedStyle(root);
    if (!cs || !/dark/.test(cs.colorScheme || '')) return;
    const body = document.body && getComputedStyle(document.body);
    const empty = (s) => !s || (none(s.backgroundColor) && (!s.backgroundImage || s.backgroundImage === 'none'));
    if (empty(cs) && empty(body)) root.style.backgroundColor = 'Canvas';
  };
  if (document.readyState === 'loading') addEventListener('DOMContentLoaded', fix, { once: true });
  else fix();
})();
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

// Servo: container queries na <html>/<body> (např. Google: `body.srp { container: srp / inline-size }`
// a `@container srp (min-width: 756px) { … }`) Servo nevyhodnotí – stránka pak spadne do úzkého
// základního rozvržení (výsledky Googlu vjedou pod levý panel). Kontejner na <body> je široký
// jako okno, takže stejné podmínky jde přepsat na @media a přidat hned za původní styl.
(() => {
  if (!window.__ferroxQ || window.__ferroxCQ) return;
  window.__ferroxCQ = true;
  const done = new WeakSet();

  // jména kontejnerů na <html>/<body>
  const rootNames = (styles) => {
    const names = new Set();
    for (const el of [document.documentElement, document.body]) {
      if (!el) continue;
      try {
        const cs = getComputedStyle(el);
        const type = cs.containerType || cs.getPropertyValue('container-type');
        const name = cs.containerName || cs.getPropertyValue('container-name');
        if (type && type !== 'normal' && name && name !== 'none') name.split(/\s+/).forEach((n) => n && names.add(n));
      } catch (_) {}
    }
    // Servo nemusí vlastnosti container-* počítat → najít je přímo v CSS (`.srp{container:srp/…}`)
    const decl = /([^{}@;]{1,200})\{[^{}]*?\bcontainer(?:-name)?\s*:\s*([a-zA-Z_][\w-]*)/g;
    for (const css of styles) {
      for (const m of css.matchAll(decl)) {
        const sel = m[1].trim();
        try {
          if ((document.body && document.body.matches(sel)) || document.documentElement.matches(sel)) names.add(m[2]);
        } catch (_) {}
      }
    }
    return names;
  };

  // podmínka kontejneru → podmínka @media (inline-size = šířka okna)
  const toMedia = (cond) => cond.replace(/\binline-size\b/g, 'width').replace(/\bblock-size\b/g, 'height');

  // vytáhne bloky `@container <jméno> (…) { … }` pro kořenové kontejnery a přepíše je na @media
  const convert = (css, names) => {
    let out = '';
    const head = /@container\s+([a-zA-Z_][\w-]*)\s*(?=[(n])/g;
    let m;
    while ((m = head.exec(css))) {
      const open = css.indexOf('{', head.lastIndex);
      if (open < 0) break;
      let depth = 0, i = open;
      for (; i < css.length; i++) {
        const c = css[i];
        if (c === '{') depth++;
        else if (c === '}' && --depth === 0) break;
      }
      const cond = css.slice(head.lastIndex, open).trim();
      if (names.has(m[1]) && !cond.includes('style(')) {
        // vnořené @container stejného kontejneru taky na @media
        const body = css.slice(open + 1, i).replace(/@container\s+([a-zA-Z_][\w-]*)\s+([^{]*)\{/g,
          (all, n, c) => (names.has(n) && !c.includes('style(') ? '@media ' + toMedia(c) + '{' : all));
        out += '@media ' + toMedia(cond) + '{' + body + '}\n';
      }
      head.lastIndex = i + 1;
    }
    return out;
  };

  const run = () => {
    const els = [...document.querySelectorAll('style:not([data-ferrox-cq])')].filter((s) => !done.has(s));
    const fresh = els.filter((s) => s.textContent.includes('@container'));
    if (!fresh.length) return;
    const names = rootNames([...document.querySelectorAll('style:not([data-ferrox-cq])')].map((s) => s.textContent));
    if (!names.size) return; // <body> zatím nemá třídu kontejneru → zkusí se znovu při další změně
    for (const s of els) done.add(s);
    for (const s of fresh) {
      const css = convert(s.textContent, names);
      if (!css) continue;
      const add = document.createElement('style');
      add.dataset.ferroxCq = '1';
      add.textContent = css;
      s.after(add); // hned za původní styl – pořadí pravidel (kaskáda) zůstane stejné
    }
  };

  let t = 0;
  const later = () => { clearTimeout(t); t = setTimeout(run, 50); };
  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', run, { once: true });
  else run();
  // nové <style> kdekoli v dokumentu
  new MutationObserver((muts) => {
    for (const m of muts) for (const n of m.addedNodes) if (n.nodeName === 'STYLE') { later(); return; }
  }).observe(document.documentElement, { childList: true, subtree: true });
  // třída kontejneru se na <html>/<body> může objevit až později
  const attrs = new MutationObserver(later);
  attrs.observe(document.documentElement, { attributes: true, attributeFilter: ['class'] });
  const watchBody = () => document.body && attrs.observe(document.body, { attributes: true, attributeFilter: ['class'] });
  if (document.body) watchBody(); else document.addEventListener('DOMContentLoaded', watchBody, { once: true });
})();

// Servo: container queries na vnitřních prvcích (Google: blok „Přehled od AI“ s panelem zdrojů
// vpravo, karty výsledků…). Šířku kontejnerů změříme sami, vyhodnotíme podmínky a splněné bloky
// označíme atributem `data-fxcq` na kontejneru; jejich pravidla přidáme omezená na potomky
// kontejneru – stejně jako to dělají container queries. Kontejnery na <body>/<html> řeší modul výše.
(() => {
  if (!window.__ferroxQ || window.__ferroxCQX) return;
  window.__ferroxCQX = true;
  const doneStyles = new WeakSet();
  const blocks = []; // { id, name, cond }
  const containers = new Map(); // selektor → { names: [], query: bool }
  let sheet = null;

  const splitTop = (s, sep) => {
    const out = []; let depth = 0, cur = '';
    for (const ch of s) {
      if (ch === '(' || ch === '[') depth++;
      else if (ch === ')' || ch === ']') depth--;
      if (ch === sep && depth === 0) { out.push(cur); cur = ''; } else cur += ch;
    }
    out.push(cur);
    return out.map((x) => x.trim()).filter(Boolean);
  };
  // bloky na nejvyšší úrovni: [hlavička, tělo]
  const topBlocks = (css) => {
    const out = []; let depth = 0, start = 0, head = '';
    for (let i = 0; i < css.length; i++) {
      const ch = css[i];
      if (ch === '{') { if (depth === 0) { head = css.slice(start, i).trim(); start = i + 1; } depth++; }
      else if (ch === '}') { if (--depth === 0) { out.push([head, css.slice(start, i)]); start = i + 1; } if (depth < 0) depth = 0; }
      else if (ch === ';' && depth === 0) start = i + 1;
    }
    return out;
  };

  // deklarace kontejnerů v CSS (`.x{container:jméno/inline-size}`, `container-type: inline-size` …)
  const scanContainers = (css) => {
    for (const [sel, body] of topBlocks(css)) {
      if (sel.startsWith('@') || !/container/.test(body)) continue;
      let names = [], query = false, hit = false;
      for (const d of splitTop(body, ';')) {
        const k = d.indexOf(':');
        if (k < 0) continue;
        const prop = d.slice(0, k).trim().toLowerCase(), val = d.slice(k + 1).replace(/!important/, '').trim();
        if (prop === 'container') {
          hit = true;
          const [n, t] = val.split('/').map((x) => x.trim());
          if (n && n !== 'none') names = n.split(/\s+/);
          query = !!t && /size/.test(t);
        } else if (prop === 'container-name') { hit = true; if (val !== 'none') names = val.split(/\s+/); }
        else if (prop === 'container-type') { hit = true; query = /size/.test(val); }
      }
      if (!hit) continue;
      const prev = containers.get(sel) || { names: [], query: false };
      containers.set(sel, { names: names.length ? names : prev.names, query: query || prev.query });
    }
  };

  // podmínka → funkce(šířka, výška, velikost písma)
  const compile = (cond) => {
    const parts = splitTop(cond.replace(/\s+and\s+/g, '\u0001').replace(/\s+or\s+/g, '\u0002'), '\u0002')
      .map((p) => splitTop(p, '\u0001'));
    const len = (v, fs) => {
      const m = String(v).trim().match(/^(-?[\d.]+)(px|em|rem)?$/);
      if (!m) return NaN;
      const n = parseFloat(m[1]);
      return m[2] === 'em' ? n * fs : m[2] === 'rem' ? n * 16 : n;
    };
    const feature = (f) => {
      let neg = false;
      f = f.trim();
      if (f.startsWith('not ')) { neg = true; f = f.slice(4).trim(); }
      const m = f.match(/^\((.*)\)$/);
      if (!m) return null;
      const inner = m[1].trim();
      const dim = (n) => (/height|block/.test(n) ? 'h' : /width|inline/.test(n) ? 'w' : null);
      let t;
      // (min-width: 600px)
      if ((t = inner.match(/^(min|max)-([a-z-]+)\s*:\s*(.+)$/))) {
        const d = dim(t[2]); if (!d) return null;
        const mode = t[1], v = t[3];
        return (s, fs) => { const x = s[d], n = len(v, fs); const r = mode === 'min' ? x >= n : x <= n; return neg ? !r : r; };
      }
      // (width: 600px)
      if ((t = inner.match(/^([a-z-]+)\s*:\s*(.+)$/))) {
        const d = dim(t[1]); if (!d) return null;
        return (s, fs) => { const r = Math.abs(s[d] - len(t[2], fs)) < 0.5; return neg ? !r : r; };
      }
      // (width >= 600px) / (600px < width <= 900px)
      const ops = inner.split(/\s*(<=|>=|<|>)\s*/);
      if (ops.length === 3 || ops.length === 5) {
        const tests = [];
        for (let i = 0; i + 2 < ops.length; i += 2) tests.push([ops[i], ops[i + 1], ops[i + 2]]);
        return (s, fs) => {
          const val = (x) => { const d = dim(x); return d ? s[d] : len(x, fs); };
          const r = tests.every(([a, op, b]) => {
            const A = val(a), B = val(b);
            return op === '<' ? A < B : op === '<=' ? A <= B : op === '>' ? A > B : A >= B;
          });
          return neg ? !r : r;
        };
      }
      return null;
    };
    const fns = parts.map((and) => and.map(feature));
    if (fns.some((and) => and.some((f) => !f))) return null; // nepodporovaná podmínka
    return (s, fs) => fns.some((and) => and.every((f) => f(s, fs)));
  };

  // pravidla uvnitř bloku → omezená na potomky kontejneru
  const scope = (body, id) => {
    let out = '';
    for (const [head, inner] of topBlocks(body)) {
      if (head.startsWith('@container')) continue; // vnořené kontejnery neřešíme
      if (head.startsWith('@')) { out += `${head}{${scope(inner, id)}}`; continue; }
      const sels = splitTop(head, ',').filter((s) => !/^(:root|html|body)\b/.test(s) && !s.includes('&'));
      // :where() → stejná váha (specificita) jako původní pravidlo
      if (sels.length) out += `${sels.map((s) => `:where([data-fxcq~="${id}"]) ${s}`).join(',')}{${inner}}`;
    }
    return out;
  };

  const rootNames = new Set();
  const collect = () => {
    let css = '';
    for (const s of document.querySelectorAll('style:not([data-ferrox-cq]):not([data-ferrox-col]):not([data-ferrox-cqx])')) {
      if (doneStyles.has(s)) continue;
      doneStyles.add(s);
      const text = s.textContent;
      if (!/container/.test(text)) continue;
      scanContainers(text);
      if (!text.includes('@container')) continue;
      for (const [head, body] of topBlocks(text)) {
        const m = head.match(/^@container\s*([a-zA-Z_][\w-]*)?\s*(.*)$/);
        if (!m || /style\(/.test(m[2])) continue;
        const name = m[1] && !/^(not|style)$/.test(m[1]) ? m[1] : '';
        const cond = name ? m[2] : (m[1] ? m[1] + ' ' + m[2] : m[2]);
        const test = compile(cond.trim());
        if (!test) continue;
        const id = 'q' + blocks.length;
        blocks.push({ id, name, test });
        css += scope(body, id);
      }
    }
    // jména kontejnerů na <body>/<html> → ty už převádí modul výše na @media
    for (const [sel, c] of containers) {
      try { if ((document.body && document.body.matches(sel)) || document.documentElement.matches(sel)) c.names.forEach((n) => rootNames.add(n)); } catch (_) {}
    }
    if (css) {
      if (!sheet) { sheet = document.createElement('style'); sheet.dataset.ferroxCqx = '1'; }
      sheet.textContent += css;
      document.head && document.head.appendChild(sheet); // na konec – jako původní pravidla v pořadí
    }
  };

  const measure = () => {
    if (!blocks.length) return;
    for (const [sel, c] of containers) {
      if (!c.query) continue;
      let els;
      try { els = document.querySelectorAll(sel); } catch (_) { continue; }
      for (const el of els) {
        const root = el === document.body || el === document.documentElement;
        const cs = getComputedStyle(el);
        const fs = parseFloat(cs.fontSize) || 16;
        const pad = (a, b) => (parseFloat(cs[a]) || 0) + (parseFloat(cs[b]) || 0);
        const size = { w: el.clientWidth - pad('paddingLeft', 'paddingRight'), h: el.clientHeight - pad('paddingTop', 'paddingBottom') };
        const on = [];
        for (const b of blocks) {
          // pojmenovaný dotaz jen na kontejner s tím jménem (kořenové řeší @media výše);
          // nepojmenovaný jen na vnitřní kontejnery – na <body> by se uplatnil i tam, kam nepatří
          if (b.name ? !c.names.includes(b.name) || (root && rootNames.has(b.name)) : root) continue;
          if (b.test(size, fs)) on.push(b.id);
        }
        const v = on.join(' ');
        if ((el.getAttribute('data-fxcq') || '') !== v) {
          if (v) el.setAttribute('data-fxcq', v); else el.removeAttribute('data-fxcq');
        }
      }
    }
  };

  let t = 0, busy = false;
  const update = () => {
    if (busy) return;
    busy = true;
    try { collect(); measure(); } catch (_) {}
    busy = false;
  };
  const later = (ms = 120) => { clearTimeout(t); t = setTimeout(update, ms); };
  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', update, { once: true });
  else update();
  addEventListener('load', () => later(50), { once: true });
  addEventListener('resize', () => later(60));
  new MutationObserver((muts) => {
    for (const m of muts) for (const n of m.addedNodes) if (n.nodeType === 1 && n.nodeName !== 'STYLE' || n.nodeName === 'STYLE' && !n.dataset.ferroxCqx) { later(); return; }
  }).observe(document.documentElement, { childList: true, subtree: true });
})();

// Servo: inline <svg> kreslí jako samostatný obrázek bez stylů stránky – barva z CSS (`fill` ve
// stylesheetu, `fill="currentColor"`) se ztratí a ikony vyjdou černé (na tmavém webu neviditelné:
// mikrofon a Lens v hledání Googlu, šipky u „Související otázky“…). Spočítanou barvu proto zapíšeme
// přímo do atributů SVG. Vícebarevné ikony s vlastními barvami (logo Googlu) zůstanou beze změny.
(() => {
  if (!window.__ferroxQ || window.__ferroxSvg) return;
  window.__ferroxSvg = true;
  const SHAPES = 'path,circle,rect,ellipse,polygon,polyline,line,g,text,tspan,use';
  const seen = new WeakMap();
  const isCur = (v) => /currentcolor/i.test(v || '');
  const valid = (v) => v && v !== 'currentcolor' && v !== 'currentColor';

  const paint = (el, prop, color, root) => {
    const attr = el.getAttribute(prop);
    if (attr && !isCur(attr)) return; // vlastní barva ikony
    let v = '';
    try { v = getComputedStyle(el).getPropertyValue(prop).trim(); } catch (_) {}
    if (!valid(v) || isCur(v)) {
      // Servo vlastnost nezná: vnitřní tvar bez barvy zdědí barvu z <svg>; <svg> a currentColor
      // dostanou barvu textu (ikony Googlu ji používají); obrys jen když byl currentColor
      if (!root && !isCur(attr)) return;
      if (prop === 'stroke' && !isCur(attr)) return;
      try { v = getComputedStyle(el).color || color; } catch (_) { v = color; }
    }
    if (prop === 'stroke' && v === 'none' && !attr) return;
    if (attr !== v) el.setAttribute(prop, v);
  };

  const fix = (svg) => {
    let color = '';
    try { color = getComputedStyle(svg).color; } catch (_) { return; }
    if (!color || seen.get(svg) === color) return;
    seen.set(svg, color);
    paint(svg, 'fill', color, true);
    paint(svg, 'stroke', color, true);
    for (const el of svg.querySelectorAll(SHAPES)) {
      paint(el, 'fill', color, false);
      paint(el, 'stroke', color, false);
    }
    for (const el of svg.querySelectorAll('stop[stop-color]')) {
      if (isCur(el.getAttribute('stop-color'))) el.setAttribute('stop-color', color);
    }
  };

  const fixAll = (root) => {
    if (root.nodeName === 'svg' || root.nodeName === 'SVG') fix(root);
    if (root.querySelectorAll) for (const s of root.querySelectorAll('svg')) fix(s);
  };
  const run = () => fixAll(document);
  let t = 0;
  const pending = new Set();
  const flush = () => { for (const n of pending) if (n.isConnected) fixAll(n); pending.clear(); };
  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', run, { once: true });
  else run();
  addEventListener('load', run, { once: true });
  new MutationObserver((muts) => {
    for (const m of muts) for (const n of m.addedNodes) if (n.nodeType === 1) pending.add(n);
    if (pending.size) { clearTimeout(t); t = setTimeout(flush, 80); }
  }).observe(document.documentElement, { childList: true, subtree: true });
  // změna motivu (tmavý/světlý) → barvy znovu
  try { matchMedia('(prefers-color-scheme: dark)').addEventListener('change', () => setTimeout(run, 100)); } catch (_) {}
})();

// Servo: novější barevné funkce CSS (`color-mix()`, `rgb(from …)`) a výchozí hodnoty proměnných
// z `@property`. Když je Servo neumí, deklarace se zahodí a weby (Google) mají jiné / chybějící
// barvy pozadí při najetí myší, vypnutých tlačítek apod. Spočítáme je tady a přidáme jako běžné
// barvy. Zapne se jen když `CSS.supports` řekne, že engine danou věc nezná.
(() => {
  if (!window.__ferroxQ || window.__ferroxColors) return;
  window.__ferroxColors = true;
  const sup = (v) => { try { return CSS.supports('color', v); } catch (_) { return true; } };
  const needMix = !sup('color-mix(in srgb, red 50%, blue)');
  const needFrom = !sup('rgb(from red r g b / 0.5)');
  const needProp = !(window.CSS && typeof CSS.registerProperty === 'function');
  if (!needMix && !needFrom && !needProp) return;
  const done = new WeakSet();

  // ---- barvy
  const NAMED = { transparent: [0, 0, 0, 0], black: [0, 0, 0, 1], white: [255, 255, 255, 1] };
  let ctx = null;
  try { ctx = document.createElement('canvas').getContext('2d'); } catch (_) {}
  const parseColor = (c) => {
    c = c.trim().toLowerCase();
    if (NAMED[c]) return NAMED[c];
    let m = c.match(/^#([0-9a-f]{3,8})$/);
    if (m) {
      let h = m[1];
      if (h.length <= 4) h = [...h].map((x) => x + x).join('');
      const n = (i) => parseInt(h.slice(i, i + 2), 16);
      return [n(0), n(2), n(4), h.length === 8 ? n(6) / 255 : 1];
    }
    m = c.match(/^rgba?\(([^)]+)\)$/);
    if (m) {
      const p = m[1].split(/[\s,/]+/).filter(Boolean).map((x) => (x.endsWith('%') ? parseFloat(x) / 100 : parseFloat(x)));
      if (p.length >= 3 && p.every((x) => !isNaN(x))) return [p[0], p[1], p[2], p[3] ?? 1];
    }
    if (ctx) { // jméno barvy, hsl() … → nechá spočítat canvas
      ctx.fillStyle = '#010203';
      ctx.fillStyle = c;
      const s = String(ctx.fillStyle);
      if (s !== '#010203' || c === '#010203') return s === c ? null : parseColor(s);
    }
    return null;
  };
  const fmt = ([r, g, b, a]) => `rgba(${Math.round(r)}, ${Math.round(g)}, ${Math.round(b)}, ${+a.toFixed(4)})`;

  // argumenty funkce rozdělené čárkami na nejvyšší úrovni
  const splitTop = (s, sep = ',') => {
    const out = []; let depth = 0, cur = '';
    for (const ch of s) {
      if (ch === '(') depth++;
      else if (ch === ')') depth--;
      if (ch === sep && depth === 0) { out.push(cur); cur = ''; } else cur += ch;
    }
    out.push(cur);
    return out.map((x) => x.trim());
  };
  // najde `name(` a vrátí [začátek, konec, vnitřek] s vyváženými závorkami
  const findCall = (s, name, from = 0) => {
    const i = s.indexOf(name + '(', from);
    if (i < 0) return null;
    let depth = 0;
    for (let j = i + name.length; j < s.length; j++) {
      if (s[j] === '(') depth++;
      else if (s[j] === ')' && --depth === 0) return [i, j + 1, s.slice(i + name.length + 1, j)];
    }
    return null;
  };

  let rootStyle = null;
  const varValue = (name) => {
    try {
      rootStyle = rootStyle || getComputedStyle(document.body || document.documentElement);
      return rootStyle.getPropertyValue(name).trim() || getComputedStyle(document.documentElement).getPropertyValue(name).trim();
    } catch (_) { return ''; }
  };
  const resolveVars = (v, depth = 0) => {
    if (depth > 8) return null;
    let c;
    while ((c = findCall(v, 'var'))) {
      const [a, b, inner] = c;
      const [name, ...fb] = splitTop(inner);
      let val = varValue(name);
      if (!val && fb.length) val = resolveVars(fb.join(','), depth + 1);
      if (!val) return null;
      v = v.slice(0, a) + val + v.slice(b);
    }
    return v;
  };

  const mix = (inner) => {
    const [space, a, b] = splitTop(inner);
    if (!/^in\s+(srgb|srgb-linear|oklab|oklch|lab|lch|hsl|hwb|xyz)/.test(space) || !a || !b) return null;
    const pct = (s) => { const m = s.match(/(-?[\d.]+)%/); return m ? parseFloat(m[1]) / 100 : null; };
    const col = (s) => s.replace(/(-?[\d.]+)%/, '').trim();
    let p1 = pct(a), p2 = pct(b);
    if (p1 == null && p2 == null) p1 = p2 = 0.5;
    else if (p1 == null) p1 = 1 - p2;
    else if (p2 == null) p2 = 1 - p1;
    const c1 = evalColor(col(a)), c2 = evalColor(col(b));
    if (!c1 || !c2) return null;
    const sum = p1 + p2 || 1;
    const w1 = p1 / sum, w2 = p2 / sum;
    const al = c1[3] * w1 + c2[3] * w2;
    const ch = (i) => (al ? (c1[i] * c1[3] * w1 + c2[i] * c2[3] * w2) / al : 0);
    return [ch(0), ch(1), ch(2), al * Math.min(1, sum)];
  };
  const from = (inner) => {
    const m = inner.match(/^from\s+(.+?)\s+r\s+g\s+b\s*(?:\/\s*([\d.]+%?|alpha))?\s*$/);
    if (!m) return null;
    const c = evalColor(m[1]);
    if (!c) return null;
    const a = !m[2] || m[2] === 'alpha' ? c[3] : m[2].endsWith('%') ? parseFloat(m[2]) / 100 : parseFloat(m[2]);
    return [c[0], c[1], c[2], a];
  };
  // barva, která může obsahovat color-mix / rgb(from …) (i vnořené)
  const evalColor = (s) => {
    s = s.trim();
    for (const [name, fn] of [['color-mix', mix], ['rgb', from], ['rgba', from]]) {
      if (s.startsWith(name + '(') && (name === 'color-mix' || /^rgba?\(\s*from\s/.test(s))) {
        const c = findCall(s, name);
        if (c && c[1] === s.length) return fn(c[2].trim());
      }
    }
    return parseColor(s);
  };
  // hodnota deklarace → nahradí color-mix(…) a rgb(from …) spočítanými barvami
  const compute = (value) => {
    let v = resolveVars(value);
    if (v == null) return null;
    for (const name of ['color-mix', 'rgb', 'rgba']) {
      let c, guard = 0;
      while ((c = findCall(v, name)) && guard++ < 20) {
        if (name !== 'color-mix' && !/^\s*from\s/.test(c[2])) { // obyčejné rgb(…) přeskočit
          const next = findCall(v, name, c[1]);
          if (!next) break;
          c = next;
        }
        const col = evalColor(v.slice(c[0], c[1]));
        if (!col) return null;
        v = v.slice(0, c[0]) + fmt(col) + v.slice(c[1]);
      }
    }
    return v;
  };

  // pravidla na nejvyšší úrovni (bez @media apod.) – `[selektor, deklarace]`
  const topRules = (css) => {
    const out = []; let depth = 0, start = 0, sel = '';
    for (let i = 0; i < css.length; i++) {
      const ch = css[i];
      if (ch === '{') { if (depth === 0) { sel = css.slice(start, i).trim(); start = i + 1; } depth++; }
      else if (ch === '}') { depth--; if (depth === 0) { if (!sel.startsWith('@')) out.push([sel, css.slice(start, i)]); start = i + 1; } if (depth < 0) depth = 0; }
      else if (ch === ';' && depth === 0) start = i + 1;
    }
    return out;
  };

  const process = (css) => {
    let out = '';
    if (needProp && css.includes('@property')) {
      const init = [];
      for (const m of css.matchAll(/@property\s+(--[\w-]+)\s*\{([^}]*)\}/g)) {
        const iv = m[2].match(/initial-value\s*:\s*([^;]+)/);
        if (iv) init.push(`${m[1]}:${iv[1].trim()}`);
      }
      if (init.length) out += `:where(:root){${init.join(';')}}\n`;
    }
    if ((needMix && css.includes('color-mix(')) || (needFrom && /rgba?\(\s*from\s/.test(css))) {
      for (const [sel, body] of topRules(css)) {
        if (!body.includes('color-mix(') && !/rgba?\(\s*from\s/.test(body)) continue;
        const decls = [];
        for (const d of splitTop(body, ';')) {
          const k = d.indexOf(':');
          if (k < 0) continue;
          const prop = d.slice(0, k).trim(), val = d.slice(k + 1).trim();
          if (!val.includes('color-mix(') && !/rgba?\(\s*from\s/.test(val)) continue;
          const imp = /!important\s*$/.test(val);
          const v = compute(val.replace(/!important\s*$/, ''));
          if (v) decls.push(`${prop}:${v}${imp ? ' !important' : ''}`);
        }
        if (decls.length) out += `${sel}{${decls.join(';')}}\n`;
      }
    }
    return out;
  };

  const run = () => {
    rootStyle = null;
    for (const s of document.querySelectorAll('style:not([data-ferrox-cq]):not([data-ferrox-col])')) {
      if (done.has(s)) continue;
      done.add(s);
      const css = process(s.textContent);
      if (!css) continue;
      const add = document.createElement('style');
      add.dataset.ferroxCol = '1';
      add.textContent = css;
      s.after(add);
    }
  };
  let t = 0;
  const later = () => { clearTimeout(t); t = setTimeout(run, 60); };
  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', run, { once: true });
  else run();
  new MutationObserver((muts) => {
    for (const m of muts) for (const n of m.addedNodes) if (n.nodeName === 'STYLE') { later(); return; }
  }).observe(document.documentElement, { childList: true, subtree: true });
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

// ---------- Najít na stránce (Ctrl+F) – stejně v Servu i v systémovém enginu ----------
// Lišta v uzavřeném shadow DOM (styly webu na ni nedosáhnou). Hledá bez ohledu na velikost
// písmen i diakritiku („skola“ najde „škola“), přes hranice tučného/odkazového textu.
// Zvýraznění: CSS Custom Highlight API; kde chybí (Servo), aspoň výběr aktuálního výsledku.
(() => {
  if (window.__ferroxFindInit || window.top !== window) return;
  window.__ferroxFindInit = true;

  const MAX_HITS = 1000;
  const MAX_CHARS = 3000000;
  const SKIP = new Set(['SCRIPT', 'STYLE', 'NOSCRIPT', 'TEMPLATE', 'TEXTAREA', 'SELECT', 'OPTION', 'SVG', 'HEAD', 'TITLE']);
  const hasHL = typeof Highlight === 'function' && typeof CSS !== 'undefined' && CSS.highlights;

  // znak → bez diakritiky a malými písmeny (může dát víc znaků, např. „ß“)
  const fold = (c) => c.normalize('NFD').replace(/[\u0300-\u036f]/g, '').toLowerCase();

  let host = null, root = null, input = null, count = null;
  let hits = [], cur = -1, query = '', styled = false, timer = 0;

  const ensureStyle = () => {
    if (styled || !hasHL) return;
    styled = true;
    const css = '::highlight(ferrox-find){background-color:#ffe066;color:#111}' +
      '::highlight(ferrox-find-cur){background-color:#ff8a3d;color:#111}';
    try {
      const sheet = new CSSStyleSheet();
      sheet.replaceSync(css);
      document.adoptedStyleSheets = [...document.adoptedStyleSheets, sheet];
    } catch (_) {
      const st = document.createElement('style');
      st.textContent = css;
      (document.head || document.documentElement).appendChild(st);
    }
  };

  const visible = new WeakMap();
  const isVisible = (el) => {
    if (visible.has(el)) return visible.get(el);
    let v = true;
    try {
      if (typeof el.checkVisibility === 'function') v = el.checkVisibility({ visibilityProperty: true });
      else { const cs = getComputedStyle(el); v = cs.display !== 'none' && cs.visibility !== 'hidden'; }
      // `display: contents` nemá vlastní box → rozhoduje rodič
      if (!v && el.parentElement && getComputedStyle(el).display === 'contents') v = isVisible(el.parentElement);
    } catch (_) {}
    visible.set(el, v);
    return v;
  };

  // celý viditelný text stránky jako jeden „složený“ řetězec + mapa zpět na (uzel, posun)
  const collect = () => {
    const nodes = [], starts = [], map = [];
    let text = '';
    const walker = document.createTreeWalker(document.body || document.documentElement, NodeFilter.SHOW_TEXT, {
      acceptNode(n) {
        const p = n.parentElement;
        if (!p || !n.data.trim()) return NodeFilter.FILTER_REJECT;
        for (let e = p; e; e = e.parentElement) {
          if (e === host) return NodeFilter.FILTER_REJECT;
          if (SKIP.has(e.tagName.toUpperCase())) return NodeFilter.FILTER_REJECT;
        }
        return isVisible(p) ? NodeFilter.FILTER_ACCEPT : NodeFilter.FILTER_REJECT;
      },
    });
    for (let n = walker.nextNode(); n && text.length < MAX_CHARS; n = walker.nextNode()) {
      const ni = nodes.length;
      nodes.push(n);
      starts.push(map.length);
      const d = n.data;
      for (let i = 0; i < d.length; i++) {
        const f = fold(d[i]);
        for (let j = 0; j < f.length; j++) map.push(ni, i);
        text += f;
      }
    }
    return { nodes, map, text };
  };

  // (Range.getBoundingClientRect nemusí být všude – pak rodičovský prvek)
  const rectBottom = (r) => {
    try { if (typeof r.getBoundingClientRect === 'function') return r.getBoundingClientRect().bottom; } catch (_) {}
    const el = r.startContainer.parentElement;
    return el ? el.getBoundingClientRect().bottom : 0;
  };

  const clearMarks = () => {
    if (hasHL) { CSS.highlights.delete('ferrox-find'); CSS.highlights.delete('ferrox-find-cur'); }
  };

  const search = (q) => {
    query = q;
    hits = []; cur = -1;
    clearMarks();
    const needle = Array.from(q).map(fold).join('');
    if (!needle.trim()) { render(); return; }
    const { nodes, map, text } = collect();
    let from = 0;
    while (hits.length < MAX_HITS) {
      const at = text.indexOf(needle, from);
      if (at < 0) break;
      const end = at + needle.length - 1;
      try {
        const r = document.createRange();
        r.setStart(nodes[map[at * 2]], map[at * 2 + 1]);
        r.setEnd(nodes[map[end * 2]], map[end * 2 + 1] + 1);
        hits.push(r);
      } catch (_) {}
      from = at + Math.max(1, needle.length);
    }
    if (hasHL && hits.length) { ensureStyle(); CSS.highlights.set('ferrox-find', new Highlight(...hits)); }
    // první výsledek pod aktuálním místem na stránce (jako v Chrome)
    if (hits.length) {
      cur = hits.findIndex((r) => rectBottom(r) >= 0);
      if (cur < 0) cur = 0;
      show();
    }
    render();
  };

  const show = () => {
    const r = hits[cur];
    if (!r) return;
    if (hasHL) CSS.highlights.set('ferrox-find-cur', new Highlight(r));
    else {
      try { const s = getSelection(); s.removeAllRanges(); s.addRange(r); } catch (_) {}
    }
    const el = r.startContainer.parentElement;
    try { el && el.scrollIntoView({ block: 'center', inline: 'nearest' }); } catch (_) { el && el.scrollIntoView(); }
  };

  const step = (dir) => {
    if (!input) return;
    // stránka se mezitím změnila (nový obsah, odstraněné uzly) → hledat znovu
    if (input.value !== query || hits.some((r) => !r.startContainer.isConnected)) { search(input.value); return; }
    if (!hits.length) return;
    cur = (cur + dir + hits.length) % hits.length;
    show();
    render();
  };

  const render = () => {
    if (!count) return;
    const empty = !input.value.trim();
    count.textContent = empty ? '' : hits.length ? `${cur + 1}/${hits.length}${hits.length >= MAX_HITS ? '+' : ''}` : '0/0';
    root.querySelector('.box').classList.toggle('none', !empty && !hits.length);
  };

  const build = () => {
    host = document.createElement('ferrox-find');
    host.style.cssText = 'all:initial;position:fixed;top:10px;right:18px;z-index:2147483647;';
    root = host.attachShadow({ mode: 'closed' });
    root.innerHTML = `<style>
      .box{display:flex;align-items:center;gap:2px;height:40px;box-sizing:border-box;padding:0 5px 0 16px;border-radius:999px;
        background:#232326;border:1px solid #2c2c30;box-shadow:0 10px 30px -10px rgba(0,0,0,.8);
        font:13.5px/1.2 "Segoe UI Variable Text","Segoe UI",system-ui,-apple-system,sans-serif;color:#f5f5f7;}
      input{all:unset;width:200px;font:inherit;color:inherit;caret-color:#4a9bff;}
      input::placeholder{color:#8d8d95;}
      .n{min-width:44px;text-align:right;color:#aeaeb5;font-variant-numeric:tabular-nums;padding-right:6px;}
      .none input{color:#ff5a52;}
      button{all:unset;width:30px;height:30px;border-radius:999px;display:grid;place-items:center;cursor:pointer;color:#aeaeb5;}
      button:hover{background:#2f2f33;color:#f5f5f7;}
      button:focus-visible{outline:2px solid #4a9bff;}
      svg{width:15px;height:15px;fill:none;stroke:currentColor;stroke-width:2;stroke-linecap:round;stroke-linejoin:round;}
      .sep{width:1px;height:18px;background:#3a3a3f;margin:0 3px;}
    </style>
    <div class="box">
      <input placeholder="Najít na stránce" spellcheck="false" autocomplete="off">
      <span class="n"></span><span class="sep"></span>
      <button class="prev" title="Předchozí (Shift+Enter)"><svg viewBox="0 0 24 24"><path d="M6 15l6-6 6 6"/></svg></button>
      <button class="next" title="Další (Enter)"><svg viewBox="0 0 24 24"><path d="M6 9l6 6 6-6"/></svg></button>
      <button class="close" title="Zavřít (Esc)"><svg viewBox="0 0 24 24"><path d="M6 6l12 12M18 6L6 18"/></svg></button>
    </div>`;
    input = root.querySelector('input');
    count = root.querySelector('.n');
    input.addEventListener('input', () => { clearTimeout(timer); timer = setTimeout(() => search(input.value), 120); });
    input.addEventListener('keydown', (e) => {
      if (e.key === 'Enter') { e.preventDefault(); clearTimeout(timer); step(e.shiftKey ? -1 : 1); }
      else if (e.key === 'Escape') { e.preventDefault(); close(); }
      else if (e.key === 'F3') { e.preventDefault(); step(e.shiftKey ? -1 : 1); }
      else return;
      e.stopPropagation();
    });
    // klávesy z lišty nepouštět do stránky (weby se zkratkami na písmena)
    for (const t of ['keydown', 'keyup', 'keypress']) host.addEventListener(t, (e) => e.stopPropagation());
    root.querySelector('.prev').onclick = () => step(-1);
    root.querySelector('.next').onclick = () => step(1);
    root.querySelector('.close').onclick = () => close();
  };

  const open = () => {
    if (!host) build();
    if (!host.isConnected) document.documentElement.appendChild(host);
    const sel = String(getSelection() || '').trim();
    if (sel && sel.length < 200 && !sel.includes('\n')) input.value = sel;
    input.focus();
    input.select();
    if (input.value && input.value !== query) search(input.value);
    render();
  };

  const close = () => {
    clearTimeout(timer);
    clearMarks();
    // výsledek zůstane vybraný (jako v Chrome) – Esc pak funguje i pro stránku
    const r = hits[cur];
    hits = []; cur = -1; query = '';
    if (host) host.remove();
    if (r && hasHL) { try { const s = getSelection(); s.removeAllRanges(); s.addRange(r); } catch (_) {} }
  };

  const api = Object.freeze({
    open,
    close,
    next: () => (host && host.isConnected ? step(1) : open()),
    prev: () => (host && host.isConnected ? step(-1) : open()),
  });
  try { Object.defineProperty(window, '__ferroxFind', { value: api, writable: false, configurable: false, enumerable: false }); } catch (_) {}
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

  // ---------- video v malém okně (Alt+P) ----------
  // největší hrající video → plovoucí okno, které zůstane nad ostatními programy
  const pip = () => {
    if (!document.pictureInPictureEnabled) return false;
    if (document.pictureInPictureElement) { document.exitPictureInPicture().catch(() => {}); return true; }
    const videos = [...document.querySelectorAll('video')].filter((v) => v.readyState >= 1 && v.videoWidth);
    const size = (v) => v.clientWidth * v.clientHeight * (v.paused ? 1 : 1000);
    const best = videos.sort((a, b) => size(b) - size(a))[0];
    if (!best) return false;
    best.disablePictureInPicture = false;
    best.requestPictureInPicture().catch(() => {});
    return true;
  };

  // ---------- přiblížení Ctrl+kolečkem (pamatuje se pro každý web) ----------
  if (window.top === window && !window.__ferroxQ) {
    let at = 0;
    addEventListener('wheel', (e) => {
      // (gesto dvěma prsty na touchpadu chodí taky jako Ctrl+kolečko, ale po malých dílcích → nechat)
      if (!e.ctrlKey || Math.abs(e.deltaY) < 50) return;
      e.preventDefault();
      const now = performance.now();
      if (now - at < 90) return;
      at = now;
      post({ t: 'key', k: e.deltaY < 0 ? 'zoomin' : 'zoomout' });
    }, { capture: true, passive: false });
  }

  // ---------- QR kód stránky ----------
  // kreslí se přes stránku v uzavřeném shadow DOM; zavře ho klik nebo Esc
  if (window.top === window) {
    try {
      Object.defineProperty(window, '__ferroxQr', { writable: false, configurable: false, enumerable: false, value: (q) => {
        const old = document.querySelector('ferrox-qr');
        if (old) { old.remove(); return; }
        const size = Math.max(21, Math.min(200, q.size | 0));
        if (!/^[Mhvz\d\s-]+$/.test(q.path)) return;
        const host = document.createElement('ferrox-qr');
        host.style.cssText = 'all:initial;position:fixed;inset:0;z-index:2147483647;';
        const root = host.attachShadow({ mode: 'closed' });
        root.innerHTML = `<style>
          .bg{position:fixed;inset:0;background:rgba(0,0,0,.6);display:grid;place-items:center;}
          .card{background:#161618;color:#f5f5f7;border-radius:20px;padding:22px;width:264px;text-align:center;
            font:14px/1.5 "Segoe UI Variable Text","Segoe UI",system-ui,-apple-system,sans-serif;}
          svg{display:block;width:264px;height:264px;background:#fff;border-radius:12px;}
          b{display:block;font-weight:650;font-size:16px;margin:16px 0 2px;}
          .u{color:#aeaeb5;font-size:12.5px;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;}
        </style><div class="bg"><div class="card" role="dialog"><svg viewBox="0 0 ${size} ${size}" shape-rendering="crispEdges"><path fill="#000"/></svg>
          <b>Otevřít v mobilu</b><div>Namiř na kód fotoaparát.</div><div class="u"></div></div></div>`;
        root.querySelector('path').setAttribute('d', q.path);
        root.querySelector('.u').textContent = String(q.url).replace(/^https?:\/\/(www\.)?/, '');
        const close = () => { host.remove(); removeEventListener('keydown', onKey, true); };
        const onKey = (e) => { if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); close(); } };
        root.querySelector('.bg').onclick = (e) => { if (e.target.className === 'bg') close(); };
        addEventListener('keydown', onKey, true);
        document.documentElement.appendChild(host);
      } });
    } catch (_) {}
  }

  // ---------- klávesové zkratky ----------
  addEventListener('keydown', (e) => {
    const k = e.key.toLowerCase();
    let combo = null;
    const mod = e.ctrlKey || e.metaKey;   // Ctrl na Windows/Linuxu, Cmd na Macu
    // Ctrl+1…9 (na české klávesnici i Ctrl+ě…í) = karta podle pořadí
    const tabn = k.length !== 1 ? 0 : '123456789'.includes(k) ? +k : 'ěščřžýáí'.indexOf(k) >= 0 ? 'ěščřžýáí'.indexOf(k) + 2 : 0;
    // Ctrl+F / F3 – hledání na stránce (lišta je přímo ve stránce, viz výše)
    if (window.__ferroxFind && ((mod && !e.altKey && !e.shiftKey && e.code === 'KeyF') || (!mod && !e.altKey && k === 'f3'))) {
      e.preventDefault();
      e.stopPropagation();
      if (k === 'f3') (e.shiftKey ? window.__ferroxFind.prev : window.__ferroxFind.next)();
      else window.__ferroxFind.open();
      return;
    }
    if (mod && !e.altKey && e.shiftKey && e.code === 'KeyT') combo = 'reopentab';
    else if (mod && !e.altKey && e.shiftKey && e.code === 'KeyN') combo = 'private';
    else if (!mod && e.altKey && e.shiftKey && e.code === 'KeyN') combo = 'tor';
    else if (mod && !e.altKey && !e.shiftKey && e.code === 'KeyN') combo = 'window';
    else if (mod && !e.altKey && e.shiftKey && e.code === 'KeyC') combo = 'copylink';
    else if (mod && !e.altKey && e.shiftKey && e.code === 'KeyB') combo = 'bookmarksbar';
    else if (mod && !e.altKey && (k === '+' || k === '=')) combo = 'zoomin';
    else if (mod && !e.altKey && k === '-') combo = 'zoomout';
    else if (mod && !e.altKey && k === '0') combo = 'zoomreset';
    else if (mod && !e.altKey && tabn >= 1) combo = 'tab' + tabn;
    else if (mod && !e.altKey) {
      if (k === 't') combo = 'newtab';
      else if (k === 'w') combo = 'closetab';
      else if (k === '[') combo = 'back';
      else if (k === ']') combo = 'forward';
      else if (k === 'l') combo = 'focusurl';
      else if (k === 'r') combo = 'reload';
      else if (k === 'd') combo = 'bookmark';
      else if (k === 'h') combo = 'history';
      else if (k === 'j') combo = 'downloads';
      else if (k === 'tab') combo = e.shiftKey ? 'prevtab' : 'nexttab';
      else if (k === 'pageup') combo = 'prevtab';
      else if (k === 'pagedown') combo = 'nexttab';
    } else if (e.altKey && !mod) {
      if (k === 'arrowleft') combo = 'back';
      else if (k === 'arrowright') combo = 'forward';
      else if (k === 'home') combo = 'home';
      else if (e.code === 'KeyP' && !e.shiftKey && pip()) { e.preventDefault(); e.stopPropagation(); return; }
    } else if (!mod && !e.altKey) {
      if (k === 'f5') combo = 'reload';
      else if (k === 'f9') combo = 'reader';
      else if (k === 'f11') combo = 'fullscreen';
      else if (k === 'f12') combo = 'devtools';
    }
    if (combo) {
      e.preventDefault();
      e.stopPropagation();
      post({ t: 'key', k: combo });
    }
  }, true);

  // ---------- uspávání karet ----------
  // Ferrox uspí kartu, kterou dlouho nikdo neotevřel. Rozepsaný formulář a hrající zvuk nebo
  // video tomu zabrání; při schování stránky se pošle, kam je odrolovaná.
  if (window.top === window && /^https?:/.test(location.protocol)) {
    let dirty = false, media = false, last = false;
    const report = () => {
      const busy = dirty || media;
      if (busy !== last) { last = busy; post({ t: 'busy', on: busy }); }
    };
    addEventListener('input', (e) => {
      const el = (e.composedPath && e.composedPath()[0]) || e.target;
      if (!e.isTrusted || !el || dirty) return;
      const text = el.tagName === 'TEXTAREA' || el.isContentEditable
        || (el.tagName === 'INPUT' && !/^(search|checkbox|radio|range|color|submit|button)$/i.test(el.type || ''));
      if (text) { dirty = true; report(); }
    }, true);
    addEventListener('submit', () => { dirty = false; report(); }, true);
    const checkMedia = () => {
      media = [...document.querySelectorAll('video,audio')].some((m) => !m.paused && !m.ended && !m.muted && m.volume > 0);
      report();
    };
    for (const ev of ['playing', 'pause', 'ended', 'volumechange', 'emptied']) addEventListener(ev, checkMedia, true);
    let sentY = 0;
    const sendY = () => {
      const y = Math.round(window.scrollY || 0);
      if (y !== sentY) { sentY = y; post({ t: 'scroll', y }); }
    };
    document.addEventListener('visibilitychange', () => { if (document.visibilityState === 'hidden') sendY(); });
    // Servo schování stránky neohlásí → poslat, jakmile se posouvání zastaví
    if (window.__ferroxQ) {
      let timer = 0;
      addEventListener('scroll', () => { clearTimeout(timer); timer = setTimeout(sendY, 500); }, { passive: true });
    }
  }

  // ---------- myš: odkaz do nové karty ----------
  // prostřední tlačítko nebo Ctrl/⌘+klik na odkaz → nová karta na pozadí (Shift = rovnou přepnout)
  const linkOf = (e) => {
    for (const n of e.composedPath ? e.composedPath() : [e.target]) {
      if (n && n.tagName === 'A' && n.href && !n.hasAttribute('download')) return n;
      if (n === document.body) break;
    }
    return null;
  };
  const openLink = (e) => {
    const a = linkOf(e);
    if (!a || !/^https?:/i.test(a.href)) return false;
    e.preventDefault();
    e.stopPropagation();
    post({ t: 'opentab', url: a.href, bg: !e.shiftKey });
    return true;
  };
  // (mouseup – Servo nemusí posílat auxclick; auxclick jen zastaví výchozí otevření okna)
  addEventListener('mouseup', (e) => { if (e.button === 1) openLink(e); }, true);
  addEventListener('auxclick', (e) => { if (e.button === 1 && linkOf(e)) { e.preventDefault(); e.stopPropagation(); } }, true);
  addEventListener('click', (e) => {
    if (e.button === 0 && (e.ctrlKey || e.metaKey) && !e.altKey) openLink(e);
  }, true);
  // prostřední tlačítko na odkazu nemá spustit automatické posouvání
  addEventListener('mousedown', (e) => { if (e.button === 1 && linkOf(e)) e.preventDefault(); }, true);

  // ---------- myš: gesta pravým tlačítkem (Windows) ----------
  // podržet pravé tlačítko a táhnout: ← zpět, → vpřed, ↑ nová karta, ↓ obnovit.
  // Krátký klik pravým tlačítkem dál otevře obvyklou nabídku. (Na macOS a Linuxu se nabídka
  // otevírá už při stisku, tam gesta nejsou.)
  if (window.top === window && /^Win/.test(navigator.platform || '')) {
    const GESTURES = { left: ['back', 'Zpět'], right: ['forward', 'Vpřed'], up: ['newtab', 'Nová karta'], down: ['reload', 'Obnovit'] };
    const ARROW = { left: 'M19 12H5M11 6l-6 6 6 6', right: 'M5 12h14M13 6l6 6-6 6', up: 'M12 19V5M6 11l6-6 6 6', down: 'M12 5v14M6 13l6 6 6-6' };
    let g = null;
    let swallow = false;
    let hint = null;
    let hintRoot = null;
    const dirOf = (dx, dy) => {
      if (Math.hypot(dx, dy) < 60) return null;
      return Math.abs(dx) > Math.abs(dy) * 1.4 ? (dx < 0 ? 'left' : 'right')
        : Math.abs(dy) > Math.abs(dx) * 1.4 ? (dy < 0 ? 'up' : 'down') : null;
    };
    const showHint = (dir) => {
      if (!hint) {
        hint = document.createElement('ferrox-gesture');
        hint.style.cssText = 'all:initial;position:fixed;left:50%;top:50%;transform:translate(-50%,-50%);z-index:2147483647;pointer-events:none;';
        hintRoot = hint.attachShadow({ mode: 'closed' });
        hintRoot.innerHTML = `<style>
          .g{display:flex;align-items:center;gap:10px;height:44px;padding:0 18px 0 14px;border-radius:999px;background:#232326;
            color:#f5f5f7;font:600 14px/1 "Segoe UI Variable Text","Segoe UI",system-ui,sans-serif;box-shadow:0 12px 32px -10px rgba(0,0,0,.8);}
          .g.none{color:#8d8d95;}
          svg{width:20px;height:20px;fill:none;stroke:#4a9bff;stroke-width:2.2;stroke-linecap:round;stroke-linejoin:round;}
        </style><div class="g"><svg viewBox="0 0 24 24"><path/></svg><span></span></div>`;
      }
      if (!hint.isConnected) document.documentElement.appendChild(hint);
      const box = hintRoot.querySelector('.g');
      box.classList.toggle('none', !dir);
      hintRoot.querySelector('path').setAttribute('d', dir ? ARROW[dir] : '');
      hintRoot.querySelector('svg').style.display = dir ? '' : 'none';
      hintRoot.querySelector('span').textContent = dir ? GESTURES[dir][1] : 'Gesto zrušeno';
    };
    const hideHint = () => { if (hint) hint.remove(); };
    addEventListener('mousedown', (e) => {
      if (e.button === 2) { g = { x: e.clientX, y: e.clientY, moved: false }; swallow = false; }
      else g = null;
    }, true);
    addEventListener('mousemove', (e) => {
      if (!g) return;
      if (!(e.buttons & 2)) { g = null; hideHint(); return; }
      const dx = e.clientX - g.x;
      const dy = e.clientY - g.y;
      if (!g.moved && Math.hypot(dx, dy) < 25) return;
      g.moved = true;
      showHint(dirOf(dx, dy));
    }, true);
    addEventListener('mouseup', (e) => {
      if (e.button !== 2 || !g) return;
      const dir = g.moved ? dirOf(e.clientX - g.x, e.clientY - g.y) : null;
      swallow = g.moved;   // po tažení nabídku neotevírat, ani když gesto nevyšlo
      g = null;
      hideHint();
      if (dir) post({ t: 'key', k: GESTURES[dir][0] });
    }, true);
    addEventListener('contextmenu', (e) => {
      if (swallow) { e.preventDefault(); e.stopImmediatePropagation(); swallow = false; }
    }, true);
    addEventListener('blur', () => { g = null; hideHint(); });
  }

  // ---------- kosmetické filtry (jen hlavní stránka, ne iframy) ----------
  if (!/^https?:/.test(location.protocol) || window.top !== window) return;

  // ---------- čtečka (F9 / ikona v adresním řádku) ----------
  // Vytáhne ze stránky text článku a ukáže ho čistě, bez reklam a menu. Obsah se skládá
  // znovu z povolených prvků (jen text, odkazy a obrázky) – ze stránky nic nespustí.
  (() => {
    let host = null;
    let root = null;
    let prevOverflow = '';
    const KEEP = new Set(['P', 'H1', 'H2', 'H3', 'H4', 'H5', 'H6', 'UL', 'OL', 'LI', 'BLOCKQUOTE', 'PRE', 'CODE', 'FIGURE',
      'FIGCAPTION', 'IMG', 'A', 'STRONG', 'B', 'EM', 'I', 'BR', 'HR', 'TABLE', 'THEAD', 'TBODY', 'TR', 'TD', 'TH', 'SUP', 'SUB', 'MARK']);
    const SKIP = 'script,style,noscript,iframe,form,button,input,select,textarea,nav,aside,footer,header,svg,canvas,video,audio,' +
      '[role=navigation],[role=complementary],[aria-hidden=true],[hidden],.ad,.ads,.advert,.share,.social,.related,.comments,#comments';
    const textLen = (el) => (el.textContent || '').replace(/\s+/g, ' ').trim().length;

    // kontejner s nejvíc textu v odstavcích
    const findArticle = () => {
      const scores = new Map();
      for (const p of document.querySelectorAll('p, pre, blockquote')) {
        if (p.closest(SKIP)) continue;
        const len = textLen(p);
        if (len < 40) continue;
        const parent = p.parentElement;
        if (!parent) continue;
        scores.set(parent, (scores.get(parent) || 0) + len);
        const gp = parent.parentElement;
        if (gp) scores.set(gp, (scores.get(gp) || 0) + len / 2);
      }
      let best = null, bestScore = 0;
      for (const [el, sc] of scores) if (sc > bestScore) { best = el; bestScore = sc; }
      const art = document.querySelector('article');
      if (art && textLen(art) > bestScore * 0.8 && (!best || art.contains(best) || best.contains(art))) best = art.contains(best) ? art : best;
      return bestScore >= 500 ? best : null;
    };

    // bezpečná kopie: jen povolené značky a pár atributů
    const copy = (node, out, depth) => {
      if (depth > 40) return;
      for (const n of node.childNodes) {
        if (n.nodeType === 3) { out.appendChild(document.createTextNode(n.textContent)); continue; }
        if (n.nodeType !== 1) continue;
        if (n.matches(SKIP)) continue;
        const tag = n.tagName;
        if (tag === 'IMG') {
          const src = n.currentSrc || n.src;
          if (!/^https?:/i.test(src) || (n.naturalWidth && n.naturalWidth < 80)) continue;
          const img = document.createElement('img');
          img.src = src;
          img.alt = n.alt || '';
          img.loading = 'lazy';
          out.appendChild(img);
          continue;
        }
        if (!KEEP.has(tag)) { copy(n, out, depth + 1); continue; }
        const el = document.createElement(tag === 'H1' ? 'h2' : tag.toLowerCase());
        if (tag === 'A') {
          if (/^https?:/i.test(n.href)) { el.href = n.href; el.target = '_blank'; el.rel = 'noopener noreferrer'; }
        }
        copy(n, el, depth + 1);
        if (tag !== 'BR' && tag !== 'HR' && !el.textContent.trim() && !el.querySelector('img')) continue;
        out.appendChild(el);
      }
    };

    const CSS = `
      :host { all: initial; }
      .wrap { position: fixed; inset: 0; overflow: auto; background: var(--bg); color: var(--ink);
        font: var(--size) / 1.7 "Segoe UI Variable Text", "Segoe UI", -apple-system, system-ui, sans-serif; letter-spacing: -.006em; }
      .wrap.dark { --bg: #0b0b0c; --ink: #ececef; --muted: #a2a2aa; --line: #2c2c30; --raised: #232326; --accent: #6aa8ff; }
      .wrap.light { --bg: #f7f6f3; --ink: #1c1c1f; --muted: #5f5f67; --line: #e2e1dc; --raised: #ebeae6; --accent: #0a6cf5; }
      .bar { position: sticky; top: 0; display: flex; align-items: center; gap: 6px; padding: 10px 16px;
        background: color-mix(in srgb, var(--bg) 88%, transparent); backdrop-filter: blur(12px); z-index: 1; }
      .bar .site { flex: 1; color: var(--muted); font-size: 13px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
      .bar button { all: unset; height: 32px; min-width: 32px; padding: 0 10px; box-sizing: border-box; border-radius: 999px;
        display: inline-grid; place-items: center; cursor: pointer; color: var(--muted); font: 600 13px "Segoe UI", system-ui, sans-serif; }
      .bar button:hover { background: var(--raised); color: var(--ink); }
      .bar button:focus-visible { outline: 2px solid var(--accent); }
      .bar .close { background: var(--ink); color: var(--bg); padding: 0 14px; }
      .bar .close:hover { background: var(--ink); color: var(--bg); opacity: .9; }
      article { max-width: 680px; margin: 0 auto; padding: 24px 24px 120px; }
      h1.t { font-size: 2em; line-height: 1.15; letter-spacing: -.03em; font-weight: 650; margin: 8px 0 10px; text-wrap: balance; }
      .meta { color: var(--muted); font-size: .8em; margin-bottom: 28px; padding-bottom: 20px; border-bottom: 1px solid var(--line); }
      h2, h3, h4, h5, h6 { line-height: 1.25; letter-spacing: -.02em; margin: 1.6em 0 .5em; font-weight: 650; }
      p, ul, ol, blockquote, pre, figure, table { margin: 0 0 1.1em; }
      p { text-wrap: pretty; }
      a { color: var(--accent); text-decoration: none; }
      a:hover { text-decoration: underline; }
      img { display: block; max-width: 100%; height: auto; border-radius: 12px; margin: 1.2em auto; }
      figcaption { color: var(--muted); font-size: .85em; text-align: center; }
      blockquote { border-left: 3px solid var(--line); padding-left: 1em; color: var(--muted); }
      pre, code { font-family: ui-monospace, Consolas, monospace; font-size: .88em; }
      pre { background: var(--raised); padding: 14px 16px; border-radius: 12px; overflow: auto; }
      table { border-collapse: collapse; width: 100%; font-size: .9em; }
      td, th { border-bottom: 1px solid var(--line); padding: 6px 8px; text-align: left; }
      hr { border: 0; border-top: 1px solid var(--line); margin: 2em 0; }
      .msg { position: fixed; left: 50%; bottom: 28px; transform: translateX(-50%); padding: 10px 18px; border-radius: 999px;
        background: #232326; color: #f5f5f7; font: 500 14px "Segoe UI", system-ui, sans-serif; box-shadow: 0 10px 30px -10px rgba(0,0,0,.8); }
    `;
    const SETTINGS_KEY = '__ferroxReader';
    const prefs = () => {
      try { return JSON.parse(sessionStorage.getItem(SETTINGS_KEY)) || {}; } catch (_) { return {}; }
    };
    const savePrefs = (p) => { try { sessionStorage.setItem(SETTINGS_KEY, JSON.stringify(p)); } catch (_) {} };

    const notice = (text) => {
      const h = document.createElement('ferrox-reader-msg');
      h.style.cssText = 'all:initial;position:fixed;z-index:2147483647;inset:0;pointer-events:none;';
      const r = h.attachShadow({ mode: 'closed' });
      r.innerHTML = `<style>${CSS}</style><div class="msg"></div>`;
      r.querySelector('.msg').textContent = text;
      document.documentElement.appendChild(h);
      setTimeout(() => h.remove(), 2600);
    };

    const close = () => {
      if (!host) return;
      host.remove();
      host = null;
      document.documentElement.style.overflow = prevOverflow;
    };

    const open = () => {
      const art = findArticle();
      if (!art) { notice('Tady čtečka nenašla žádný článek'); return; }
      const body = document.createElement('div');
      copy(art, body, 0);
      const h1 = document.querySelector('h1');
      const title = (h1 && textLen(h1) > 5 ? h1.textContent : document.title).replace(/\s+/g, ' ').trim();
      // nadpis už je nahoře – v textu ho nezdvojovat
      const first = body.querySelector('h2');
      if (first && first.textContent.trim() === title) first.remove();
      const words = (body.textContent.match(/\S+/g) || []).length;
      const p = prefs();
      let size = p.size || 19;
      host = document.createElement('ferrox-reader');
      host.style.cssText = 'all:initial;position:fixed;inset:0;z-index:2147483646;';
      root = host.attachShadow({ mode: 'closed' });
      root.innerHTML = `<style>${CSS}</style>
        <div class="wrap ${p.light ? 'light' : 'dark'}" tabindex="-1">
          <div class="bar">
            <span class="site"></span>
            <button class="smaller" title="Menší písmo">A−</button>
            <button class="bigger" title="Větší písmo">A+</button>
            <button class="theme" title="Světlý / tmavý"></button>
            <button class="close" title="Zavřít čtečku (Esc / F9)">Zavřít</button>
          </div>
          <article><h1 class="t"></h1><div class="meta"></div><div class="body"></div></article>
        </div>`;
      const wrap = root.querySelector('.wrap');
      const apply = () => {
        wrap.style.setProperty('--size', size + 'px');
        root.querySelector('.theme').textContent = wrap.classList.contains('light') ? 'Tmavý' : 'Světlý';
        savePrefs({ size, light: wrap.classList.contains('light') });
      };
      root.querySelector('.site').textContent = location.hostname.replace(/^www\./, '');
      root.querySelector('.t').textContent = title;
      root.querySelector('.meta').textContent = `${location.hostname.replace(/^www\./, '')} · čtení asi ${Math.max(1, Math.round(words / 200))} min`;
      root.querySelector('.body').appendChild(body);
      root.querySelector('.smaller').onclick = () => { size = Math.max(14, size - 1); apply(); };
      root.querySelector('.bigger').onclick = () => { size = Math.min(30, size + 1); apply(); };
      root.querySelector('.theme').onclick = () => { wrap.classList.toggle('light'); wrap.classList.toggle('dark'); apply(); };
      root.querySelector('.close').onclick = close;
      wrap.addEventListener('keydown', (e) => { if (e.key === 'Escape') { e.preventDefault(); close(); } });
      apply();
      prevOverflow = document.documentElement.style.overflow;
      document.documentElement.style.overflow = 'hidden';
      document.documentElement.appendChild(host);
      wrap.focus();
    };

    try {
      Object.defineProperty(window, '__ferroxReader', {
        value: Object.freeze({ toggle: () => (host ? close() : open()) }), configurable: false,
      });
    } catch (_) {}
  })();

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
      pw.style.backgroundColor = 'rgba(74,155,255,.12)';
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
