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
    if (mod && !e.altKey) {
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
