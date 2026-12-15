// Vyskakovací menu pro engine Servo (rozbalovací <select> a menu pravého tlačítka).
// Vykreslí se přímo do stránky (styly s !important, aby je web nerozbil).
// Volá se jako: (MENU_JS)(spec) – spec připraví Rust (servo_engine::menu_spec).
(function (spec) {
  const ID = '__ferrox_menu';
  // <select>: hodnotu nastavíme přímo v prvku (Servo by jinak čekalo s překreslením)
  const target = spec.kind === 'select'
    ? ((document.activeElement && document.activeElement.tagName === 'SELECT')
        ? document.activeElement
        : document.elementFromPoint(spec.x + 3, spec.top + 3))
    : null;
  const old = document.getElementById(ID);
  if (old) old.remove();

  const host = document.createElement('div');
  host.id = ID;
  host.style.cssText = 'position:fixed;left:0;top:0;right:0;bottom:0;z-index:2147483647;margin:0;padding:0;border:0;background:transparent;';
  const root = host; // (Servo zatím nevykresluje obsah Shadow DOM vloženého skriptem)
  let done = false;
  const send = (value) => {
    if (done) return;
    done = true;
    host.remove();
    if (target && target.tagName === 'SELECT' && value != null) {
      const idx = parseInt(value, 10);
      if (!isNaN(idx) && target.selectedIndex !== idx) {
        target.selectedIndex = idx;
        target.dispatchEvent(new Event('input', { bubbles: true }));
        target.dispatchEvent(new Event('change', { bubbles: true }));
      }
    }
    if (target && target.focus) target.focus();
    removeEventListener('keydown', onKey, true);
    removeEventListener('blur', onBlur);
    window.ipc.postMessage(JSON.stringify({ t: 'menu', token: spec.token, value }));
  };

  root.innerHTML = `<style>
    #__ferrox_menu .m {
      position: fixed !important; min-width: 180px; max-width: 420px; max-height: 70vh; overflow: auto;
      padding: 5px !important; margin: 0 !important; border-radius: 12px !important; box-sizing: border-box !important;
      background: #1a1a21 !important; border: 1px solid rgba(255,255,255,.12) !important; color: #f2f0ee !important;
      font: 500 13.5px/1.3 "Segoe UI", system-ui, -apple-system, sans-serif !important; text-align: left !important;
      box-shadow: 0 18px 50px -12px rgba(0,0,0,.75), 0 0 0 1px rgba(0,0,0,.4) !important;
    }
    #__ferrox_menu .i { display: block !important; padding: 7px 12px !important; margin: 0 !important; border-radius: 8px; cursor: default; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; color: #f2f0ee !important; background: none; }
    #__ferrox_menu .i.sel { color: #ffa070 !important; }
    #__ferrox_menu .i.sel::before { content: "✓ "; }
    #__ferrox_menu .i.hot { background: #ff6a3d !important; color: #1a0a04 !important; }
    #__ferrox_menu .i.dis { color: #66636e !important; }
    #__ferrox_menu .g { display: block !important; padding: 8px 12px 3px !important; font-size: 11.5px !important; font-weight: 700; letter-spacing: .06em; text-transform: uppercase; color: #9c99a4 !important; }
    #__ferrox_menu .s { display: block !important; height: 1px !important; margin: 5px 6px !important; background: rgba(255,255,255,.1) !important; }
  </style><div class="m" role="listbox"></div>`;
  const menu = root.querySelector('.m');

  const rows = [];
  for (const it of spec.items) {
    if (it.sep) { menu.appendChild(Object.assign(document.createElement('div'), { className: 's' })); continue; }
    if (it.group != null) { const g = document.createElement('div'); g.className = 'g'; g.textContent = it.group; menu.appendChild(g); continue; }
    const r = document.createElement('div');
    r.className = 'i' + (it.selected ? ' sel' : '') + (it.disabled ? ' dis' : '');
    r.textContent = it.label;
    if (!it.disabled) {
      r.addEventListener('mouseenter', () => hot(rows.indexOf(r)));
      r.addEventListener('mouseup', (e) => { e.stopPropagation(); send(it.value); });
      rows.push(r);
      r._value = it.value;
    }
    menu.appendChild(r);
  }

  let current = -1;
  const hot = (i) => {
    if (current >= 0 && rows[current]) rows[current].classList.remove('hot');
    current = i;
    if (rows[i]) {
      rows[i].classList.add('hot');
      // posun jen uvnitř menu (scrollIntoView by v Servu posunul celou stránku)
      const r = rows[i];
      if (r.offsetTop < menu.scrollTop) menu.scrollTop = r.offsetTop;
      else if (r.offsetTop + r.offsetHeight > menu.scrollTop + menu.clientHeight) menu.scrollTop = r.offsetTop + r.offsetHeight - menu.clientHeight;
    }
  };

  const onKey = (e) => {
    e.preventDefault(); e.stopPropagation();
    if (e.key === 'Escape' || e.key === 'Tab') send(null);
    else if (e.key === 'ArrowDown') hot(Math.min(rows.length - 1, current + 1));
    else if (e.key === 'ArrowUp') hot(Math.max(0, current - 1));
    else if (e.key === 'Enter' && rows[current]) send(rows[current]._value);
  };
  const onBlur = () => send(null);
  addEventListener('keydown', onKey, true);
  addEventListener('blur', onBlur);

  // klik mimo menu = zavřít
  host.addEventListener('mousedown', (e) => {
    if (!menu.contains(e.target)) { e.preventDefault(); send(null); }
  });
  host.addEventListener('contextmenu', (e) => e.preventDefault());

  (document.body || document.documentElement).appendChild(host);

  // umístění – pod prvek (select) nebo k myši (kontextové menu), vždy uvnitř okna
  const vw = innerWidth, vh = innerHeight;
  menu.style.minWidth = Math.max(180, spec.minWidth || 0) + 'px';
  const w = menu.offsetWidth, h = menu.offsetHeight;
  let x = Math.min(spec.x, vw - w - 6);
  let y = spec.y;
  if (y + h > vh - 6) y = spec.kind === 'select' ? Math.max(6, spec.top - h - 2) : Math.max(6, vh - h - 6);
  menu.style.left = Math.max(6, x) + 'px';
  menu.style.top = y + 'px';

  const sel = rows.findIndex((r) => r.classList.contains('sel'));
  if (sel >= 0) hot(sel);
})
