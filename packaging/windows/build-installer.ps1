# Sestaví dist\Ferrox-Setup.exe na tvém Windows PC
#   potřeba: Rust (rustup.rs) + NSIS (winget install NSIS.NSIS)
#   spuštění z kořene projektu:  powershell -ExecutionPolicy Bypass -File packaging\windows\build-installer.ps1
$ErrorActionPreference = "Stop"
cargo build --release --locked
$dll = Get-ChildItem target\release\build -Recurse -Filter WebView2Loader.dll |
       Where-Object { $_.FullName -like '*\x64\*' } | Select-Object -First 1
$ver = (Select-String -Path Cargo.toml -Pattern '^version = "(.+)"').Matches[0].Groups[1].Value
$env:PATH += ";C:\Program Files (x86)\NSIS"
New-Item -ItemType Directory -Force dist | Out-Null
# Sysnative = skutečné 64bitové System32 (makensis je 32bitový, jinak by vzal 32bitové DLL)
makensis "-DVERSION=$ver" "-DSOURCE_DLL=$($dll.FullName)" "-DVCRT_DIR=$env:WINDIR\Sysnative" packaging\windows\installer.nsi
Write-Host "Hotovo: dist\Ferrox-Setup.exe" -ForegroundColor Green
