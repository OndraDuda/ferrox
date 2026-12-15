// Ferrox – stránka ke stažení. Co je opravdu k dispozici, říká /ferrox/downloads/manifest.json
// (generuje /root/ondra/tools/ferrox-manifest.js). Co v manifestu není, zůstane „Připravujeme“.
(function () {
  'use strict';
  var BASE = '/ferrox/downloads/';
  var LABELS = { windows: 'Stáhnout pro Windows', mac: 'Stáhnout pro Mac', linux: 'Stáhnout pro Linux' };
  var INFO = { windows: 'Windows 10/11 · 64-bit', mac: 'macOS 11+ · Apple Silicon i Intel', linux: 'AppImage · x86_64' };

  function detectOs() {
    var ua = navigator.userAgent || '';
    if (/android|iphone|ipad|ipod/i.test(ua)) return null;
    var p = (navigator.userAgentData && navigator.userAgentData.platform) || navigator.platform || ua;
    if (/win/i.test(p)) return 'windows';
    if (/mac/i.test(p)) return navigator.maxTouchPoints > 1 ? null : 'mac'; // iPad se hlásí jako Mac
    if (/linux|x11/i.test(p)) return 'linux';
    return null;
  }

  function mb(bytes) { return Math.round(bytes / 1048576) + ' MB'; }

  function apply(manifest) {
    var files = (manifest && manifest.files) || {};
    var version = (manifest && manifest.version) || '';

    document.querySelectorAll('[data-file]').forEach(function (a) {
      var f = files[a.dataset.file];
      if (!f) return;
      a.href = BASE + encodeURIComponent(f.name);
      a.setAttribute('download', f.name);
      a.removeAttribute('aria-disabled');
      a.classList.remove('is-soon');
      a.textContent = a.dataset.label + ' · ' + mb(f.size);
      a.title = 'verze ' + (f.version || version);
      var sum = document.createElement('div');
      sum.className = 'sum';
      sum.textContent = 'verze ' + (f.version || version) + ' · SHA-256: ' + f.sha256;
      a.insertAdjacentElement('afterend', sum);
    });

    var os = detectOs();
    var main = document.getElementById('main-dl');
    var meta = document.getElementById('main-dl-meta');
    if (os) document.querySelector('.card[data-os="' + os + '"]').classList.add('rec');
    if (os && files[os]) {
      main.href = BASE + encodeURIComponent(files[os].name);
      main.setAttribute('download', files[os].name);
      document.getElementById('main-dl-text').textContent = LABELS[os];
      meta.textContent = 'verze ' + (files[os].version || version) + ' · ' + INFO[os] + ' · ' + mb(files[os].size);
    } else if (os) {
      document.getElementById('main-dl-text').textContent = 'Pro ' + { windows: 'Windows', mac: 'Mac', linux: 'Linux' }[os] + ' připravujeme';
      meta.textContent = 'verze ' + version + ' · zatím ke stažení: ' + Object.keys(files).map(function (k) { return { windows: 'Windows', mac: 'macOS', linux: 'Linux' }[k]; }).join(', ');
    } else if (version) {
      meta.textContent = 'verze ' + version;
    }
  }

  fetch(BASE + 'manifest.json', { cache: 'no-cache' })
    .then(function (r) { return r.ok ? r.json() : null; })
    .then(apply)
    .catch(function () { apply(null); });
})();
