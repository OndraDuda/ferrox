#!/usr/bin/env node
// Ferrox – po nahrání instalaček do /srv/ferrox/downloads spusť:  node /root/ondra/tools/ferrox-manifest.js <verze> [os=verze …]
//   např. node ferrox-manifest.js 0.2.2 mac=0.2.1   (Mac zatím ve starší verzi)
// Zapíše manifest.json (co je ke stažení, velikost, SHA-256, verze) a SHA256SUMS.txt.
// Stránka /ferrox podle manifestu ukáže tlačítko ke stažení, nebo „Připravujeme“.
const fs = require('fs');
const path = require('path');
const crypto = require('crypto');

const DIR = process.env.FERROX_DIR || '/srv/ferrox/downloads';
const VERSION = process.argv[2] || process.env.FERROX_VERSION || '0.2.0';
// verze jednotlivých souborů: výchozí = VERSION, výjimky argumentem os=verze
const OVERRIDE = Object.fromEntries(process.argv.slice(3).map((a) => a.split('=')));
const FILES = {
  windows: 'Ferrox-Setup.exe',
  mac: 'Ferrox-macOS.dmg',
  linux: 'Ferrox-x86_64.AppImage',
};

const sha256 = (file) => new Promise((resolve, reject) => {
  const h = crypto.createHash('sha256');
  fs.createReadStream(file).on('error', reject).on('data', (d) => h.update(d)).on('end', () => resolve(h.digest('hex')));
});

(async () => {
  const manifest = { version: VERSION, updated: new Date().toISOString(), files: {} };
  const sums = [];
  for (const [os, name] of Object.entries(FILES)) {
    const p = path.join(DIR, name);
    if (!fs.existsSync(p)) continue;
    const hash = await sha256(p);
    manifest.files[os] = { name, size: fs.statSync(p).size, sha256: hash, version: OVERRIDE[os] || VERSION };
    sums.push(`${hash}  ${name}`);
  }
  fs.writeFileSync(path.join(DIR, 'manifest.json'), JSON.stringify(manifest, null, 2) + '\n', { mode: 0o644 });
  fs.writeFileSync(path.join(DIR, 'SHA256SUMS.txt'), sums.join('\n') + '\n', { mode: 0o644 });
  console.log(JSON.stringify(manifest, null, 2));
})().catch((e) => { console.error(e); process.exit(1); });
