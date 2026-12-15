# Ferrox

Prohlížeč napsaný v Rustu s **vlastním enginem Servo**, **šifrovaným trezorem hesel** a vestavěným blokováním reklam (stejný engine jako Brave).

## Co umí

- **Vlastní engine Servo**: webový engine napsaný v Rustu, je přímo v aplikaci (`servo` crate)
  - weby, které Servo zatím nezvládá (YouTube, Netflix, Discord, Google Docs, přihlášení přes Google…), se samy otevřou v **systémovém enginu** (Windows: WebView2/Chromium, macOS: WebKit, Linux: WebKitGTK)
  - přepínač **Servo / Systém** vedle adresního řádku, volba se pamatuje pro každý web
  - když stránka v Servu spadne, otevře se sama v systémovém enginu
- **Trezor hesel**
  - po přihlášení nabídne „Uložit heslo“, příště jméno i heslo vyplní sám
  - vyplňuje jen na **přesně stejném původu** (https + doména + port), jen v hlavním rámu
  - šifrování **ChaCha20-Poly1305** (256 bit, ověřované šifrování); datový klíč je obalený klíčem z trezoru systému (Windows Správce přihlašovacích údajů / macOS Klíčenka / Linux Secret Service)
  - volitelné **hlavní heslo** přes **Argon2id** (64 MiB, 3 průchody): trezor je po spuštění zamčený a po 15 minutách nečinnosti se zamkne sám
  - tajné údaje se po použití mažou z paměti (`zeroize`)
- **Šifrovaný profil**: historie, záložky, nastavení i seznam stažených souborů jsou na disku zašifrované
- **Štíty (adblock)**: EasyList, EasyPrivacy, uBlock, Peter Lowe, EasyList Czech & Slovak
  - v Servu se blokuje každý požadavek přímo v Rustu (na všech systémech)
  - kosmetické filtry, přeskakování reklam na YouTube, statistiky (`ferrox://stity`)
- **Záložky** (hvězdička / Ctrl+D), **historie** (Ctrl+H, vyhledávání), **stahování** (Ctrl+J, průběh)
- interní stránky: `ferrox://historie`, `ferrox://stazene`, `ferrox://hesla`, `ferrox://stity`, `ferrox://nastaveni`
- vyhledávač: Google / Seznam / DuckDuckGo / Bing
- přihlášení zůstávají uložená (cookies), přihlášení přes Google funguje přes systémový engine

### Klávesové zkratky

Ctrl+T nová karta · Ctrl+W zavřít · Ctrl+Tab další karta · Ctrl+L adresa · F5 obnovit · Alt+←/→ zpět/vpřed · Ctrl+D záložka · Ctrl+H historie · Ctrl+J stažené · Ctrl +/−/0 zoom · F11 celá obrazovka · F12 vývojářské nástroje (v systémovém enginu). Na Macu Cmd místo Ctrl.

## Instalačky

| systém | soubor |
|---|---|
| Windows 10/11 | `Ferrox-Setup.exe`: instalátor, nepotřebuje práva správce, obsahuje runtime Visual C++ |
| macOS 11+ | `Ferrox-macOS.dmg`: Apple Silicon i Intel |
| Linux | `Ferrox-x86_64.AppImage`: Ubuntu, Mint, Fedora, Debian, Arch… |

### Jak je postavit

**Nejjednodušší je GitHub Actions** (`.github/workflows/release.yml`). Nahraj projekt na GitHub a pushni tag:

```sh
git tag v0.3.0
git push --tags
```

Za zhruba hodinu jsou v *Releases* všechny tři soubory a `SHA256SUMS.txt`. První sestavení je pomalé, protože Servo je velký engine.

Ručně:
- Windows: `powershell -ExecutionPolicy Bypass -File packaging\windows\build-installer.ps1` (potřeba Rust, NSIS a LLVM)
- macOS: `sh packaging/macos/build-macos.sh` (potřeba Xcode Command Line Tools)
- Linux: `sh packaging/linux/build-appimage.sh` (závislosti jsou v `release.yml`)

## Struktura

```
src/main.rs          okno, karty, lišta, zkratky, stahování, propojení všeho
src/servo_engine.rs  vlastní engine Servo: vykreslování, vstup, adblock, interní stránky
src/surface.rs       nativní plocha pro Servo (Windows HWND / macOS NSView / Linux X11)
src/pages.rs         interní stránky ferrox://… a výběr enginu pro web
src/crypto.rs        šifrování (ChaCha20-Poly1305, Argon2id, klíč v trezoru systému)
src/passwords.rs     trezor hesel
src/store.rs         záložky, historie, stahování, nastavení (šifrovaně)
src/shields.rs       adblock (adblock-rust od Brave)
src/win_block.rs     adblock pro WebView2 (Windows)
src/cb_block.rs      adblock pro WebKit (macOS, Linux)
src/ui.html          horní lišta    src/newtab.html  nová karta    src/pages.html  ostatní stránky
src/content.js       skript ve stránkách (kosmetické filtry, YouTube, hesla)
src/menu.js          rozbalovací a kontextová menu pro Servo
```

Data jsou v `%LOCALAPPDATA%\Ferrox` (Windows), `~/Library/Application Support/Ferrox` (macOS) a `~/.local/share/Ferrox` (Linux). Data ze starého RustBrowseru se při prvním spuštění převezmou.

Licence: MPL-2.0 (stejně jako Servo) · Developed by [dudaondrej.eu](https://dudaondrej.eu)
