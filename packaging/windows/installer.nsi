; =====================================================================
;  Ferrox – instalátor pro Windows (NSIS)
;  sestavení:  makensis -DVERSION=0.1.0 packaging/windows/installer.nsi
;  (cesty jsou relativní ke kořeni projektu, viz SOURCE_EXE níže)
; =====================================================================
; Soubor MUSÍ být uložený jako UTF-8 s BOM – jinak ho makensis čte v kódování Windows (ACP)
; a čeština se v instalátoru rozsype na „divné znaky“.
Unicode true
ManifestDPIAware true
SetCompressor /SOLID lzma

!ifndef VERSION
  !define VERSION "0.1.0"
!endif
!ifndef SOURCE_EXE
  !define SOURCE_EXE "..\..\target\release\ferrox.exe"
!endif
!ifndef SOURCE_DLL
  !define SOURCE_DLL ""
!endif
; SOURCE_DIR = složka se vším, co patří vedle Ferrox.exe (DLL knihovny); připraví ji release.yml
; WV2_SETUP  = MicrosoftEdgeWebview2Setup.exe (oficiální bootstrapper ~2 MB) – když WebView2 chybí,
;              instalátor ho sám tiše doinstaluje (pro aktuálního uživatele, bez práv správce)
!ifndef OUTFILE
  !define OUTFILE "..\..\dist\Ferrox-Setup.exe"
!endif

!define APP        "Ferrox"
!define PUBLISHER  "Ondřej Duda"
!define WEBSITE    "https://dudaondrej.eu"
!define EXE        "Ferrox.exe"
!define UNINST_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP}"
!define CLIENT_KEY "Software\Clients\StartMenuInternet\${APP}"

Name "${APP}"
OutFile "${OUTFILE}"
; instalace jen pro aktuálního uživatele → není potřeba heslo správce
RequestExecutionLevel user
InstallDir "$LOCALAPPDATA\Programs\${APP}"
InstallDirRegKey HKCU "Software\${APP}" "InstallDir"
BrandingText "${APP} ${VERSION} · dudaondrej.eu"

VIProductVersion "${VERSION}.0"
VIAddVersionKey /LANG=1029 "ProductName" "${APP}"
VIAddVersionKey /LANG=1029 "FileDescription" "${APP} – instalace"
VIAddVersionKey /LANG=1029 "CompanyName" "dudaondrej.eu"
VIAddVersionKey /LANG=1029 "LegalCopyright" "© 2026 ${PUBLISHER}"
VIAddVersionKey /LANG=1029 "FileVersion" "${VERSION}"
VIAddVersionKey /LANG=1029 "ProductVersion" "${VERSION}"

; ---------------------------------------------------------------- vzhled
!include "MUI2.nsh"
!include "LogicLib.nsh"
!include "FileFunc.nsh"

!define MUI_ICON   "..\..\assets\icon.ico"
!define MUI_UNICON "..\..\assets\icon.ico"
!define MUI_ABORTWARNING
!define MUI_WELCOMEPAGE_TITLE "Vítej v instalaci ${APP}"
!define MUI_WELCOMEPAGE_TEXT "Prohlížeč napsaný v Rustu s vlastním enginem Servo, šifrovaným trezorem hesel a vestavěným blokováním reklam a trackerů.$\r$\n$\r$\nInstalace trvá pár sekund a nepotřebuje práva správce."
!define MUI_FINISHPAGE_RUN "$INSTDIR\${EXE}"
!define MUI_FINISHPAGE_RUN_TEXT "Spustit ${APP}"
!define MUI_FINISHPAGE_SHOWREADME ""
!define MUI_FINISHPAGE_SHOWREADME_NOTCHECKED
!define MUI_FINISHPAGE_SHOWREADME_TEXT "Nastavit jako výchozí prohlížeč"
!define MUI_FINISHPAGE_SHOWREADME_FUNCTION OpenDefaultApps
!define MUI_FINISHPAGE_LINK "dudaondrej.eu"
!define MUI_FINISHPAGE_LINK_LOCATION "${WEBSITE}"

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_COMPONENTS
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "Czech"

; ---------------------------------------------------------------- aktualizace z Ferroxu
; Ferrox spouští staženou aktualizaci jako `Ferrox-Setup.exe /S /relaunch`:
; počkat, až se prohlížeč sám zavře, nainstalovat do stejné složky a znovu ho spustit.
Var UPDATE
Function .onInit
  StrCpy $UPDATE "0"
  ${GetParameters} $R0
  ClearErrors
  ${GetOptions} $R0 "/relaunch" $R1
  ${IfNot} ${Errors}
    StrCpy $UPDATE "1"
  ${EndIf}
FunctionEnd

Function .onInstSuccess
  ${If} $UPDATE == "1"
    Exec '"$INSTDIR\${EXE}"'
  ${EndIf}
FunctionEnd

; ---------------------------------------------------------------- kontrola WebView2
Var WV2
Function DetectWebView2
  ; WebView2 Runtime je ve Windows 10/11 standardně (součást Edge) – ale ne všude
  StrCpy $WV2 ""
  ; 64bitový pohled: celostrojová instalace (WOW6432Node) i nativní klíč
  SetRegView 64
  ReadRegStr $WV2 HKLM "SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}" "pv"
  ${If} $WV2 == ""
  ${OrIf} $WV2 == "0.0.0.0"
    ReadRegStr $WV2 HKLM "SOFTWARE\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}" "pv"
  ${EndIf}
  SetRegView lastused
  ${If} $WV2 == ""
  ${OrIf} $WV2 == "0.0.0.0"
    ReadRegStr $WV2 HKCU "Software\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}" "pv"
  ${EndIf}
  ${If} $WV2 == "0.0.0.0"
    StrCpy $WV2 ""
  ${EndIf}
FunctionEnd

Function OpenDefaultApps
  ExecShell "open" "ms-settings:defaultapps?registeredAppUser=${APP}"
FunctionEnd

; ---------------------------------------------------------------- instalace
Section "${APP} (povinné)" SecMain
  SectionIn RO
  ; aktualizace: Ferrox se zavírá sám – dát mu chvilku, ať si uloží nastavení
  ${If} $UPDATE == "1"
    Sleep 2500
  ${EndIf}
  ; zavřít běžící prohlížeč, ať jde přepsat
  nsExec::Exec 'taskkill /f /im ${EXE}'

  ; chybí-li WebView2 Runtime, doinstalovat ho (záložní engine bez něj nepoběží)
  Call DetectWebView2
  ${If} $WV2 == ""
    !ifdef WV2_SETUP
      DetailPrint "Instaluji Microsoft Edge WebView2 Runtime…"
      InitPluginsDir
      File "/oname=$PLUGINSDIR\MicrosoftEdgeWebview2Setup.exe" "${WV2_SETUP}"
      ExecWait '"$PLUGINSDIR\MicrosoftEdgeWebview2Setup.exe" /silent /install' $0
      Call DetectWebView2
    !endif
    ${If} $WV2 == ""
      MessageBox MB_YESNO|MB_ICONEXCLAMATION "${APP} potřebuje Microsoft Edge WebView2 Runtime, který se nepodařilo nainstalovat.$\r$\n$\r$\nOtevřít stránku ke stažení?" /SD IDNO IDNO +2
        ExecShell "open" "https://go.microsoft.com/fwlink/p/?LinkId=2124703"
    ${EndIf}
  ${EndIf}

  SetOutPath "$INSTDIR"
  File "/oname=${EXE}" "${SOURCE_EXE}"
  !ifdef SOURCE_DIR
    ; všechny DLL, které exe potřebuje (WebView2Loader, případně ANGLE apod.)
    File /nonfatal "${SOURCE_DIR}\*.dll"
  !endif
  !if "${SOURCE_DLL}" != ""
    File "${SOURCE_DLL}"
  !endif
  ; runtime Visual C++ (Servo ho potřebuje; přibalený, ať nic nechybí)
  !ifdef VCRT_DIR
    File "${VCRT_DIR}\vcruntime140.dll"
    File "${VCRT_DIR}\vcruntime140_1.dll"
    File "${VCRT_DIR}\msvcp140.dll"
  !endif
  File "/oname=icon.ico" "..\..\assets\icon.ico"

  WriteRegStr HKCU "Software\${APP}" "InstallDir" "$INSTDIR"
  WriteUninstaller "$INSTDIR\Odinstalovat.exe"

  ; zástupce ve Startu
  CreateShortCut "$SMPROGRAMS\${APP}.lnk" "$INSTDIR\${EXE}" "" "$INSTDIR\${EXE}" 0

  ; položka v Nastavení → Aplikace
  WriteRegStr   HKCU "${UNINST_KEY}" "DisplayName" "${APP}"
  WriteRegStr   HKCU "${UNINST_KEY}" "DisplayIcon" "$INSTDIR\${EXE},0"
  WriteRegStr   HKCU "${UNINST_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr   HKCU "${UNINST_KEY}" "Publisher" "${PUBLISHER}"
  WriteRegStr   HKCU "${UNINST_KEY}" "URLInfoAbout" "${WEBSITE}"
  WriteRegStr   HKCU "${UNINST_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr   HKCU "${UNINST_KEY}" "UninstallString" '"$INSTDIR\Odinstalovat.exe"'
  WriteRegStr   HKCU "${UNINST_KEY}" "QuietUninstallString" '"$INSTDIR\Odinstalovat.exe" /S'
  WriteRegDWORD HKCU "${UNINST_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINST_KEY}" "NoRepair" 1
  WriteRegDWORD HKCU "${UNINST_KEY}" "EstimatedSize" 120000
SectionEnd

Section "Zástupce na ploše" SecDesktop
  ; při aktualizaci nevytvářet zástupce, kterého si uživatel dřív nevybral (nebo ho smazal)
  ${If} $UPDATE == "1"
  ${AndIfNot} ${FileExists} "$DESKTOP\${APP}.lnk"
    Return
  ${EndIf}
  CreateShortCut "$DESKTOP\${APP}.lnk" "$INSTDIR\${EXE}" "" "$INSTDIR\${EXE}" 0
SectionEnd

Section "Zaregistrovat jako webový prohlížeč" SecBrowser
  ; díky tomu jde Ferrox vybrat ve Výchozích aplikacích a otevírat v něm odkazy
  WriteRegStr HKCU "Software\Classes\${APP}URL" "" "${APP} URL"
  WriteRegStr HKCU "Software\Classes\${APP}URL" "URL Protocol" ""
  WriteRegStr HKCU "Software\Classes\${APP}URL\DefaultIcon" "" "$INSTDIR\${EXE},0"
  WriteRegStr HKCU "Software\Classes\${APP}URL\shell\open\command" "" '"$INSTDIR\${EXE}" "%1"'

  WriteRegStr HKCU "Software\Classes\${APP}HTML" "" "${APP} HTML dokument"
  WriteRegStr HKCU "Software\Classes\${APP}HTML\DefaultIcon" "" "$INSTDIR\${EXE},0"
  WriteRegStr HKCU "Software\Classes\${APP}HTML\shell\open\command" "" '"$INSTDIR\${EXE}" "%1"'

  WriteRegStr HKCU "${CLIENT_KEY}" "" "${APP}"
  WriteRegStr HKCU "${CLIENT_KEY}\DefaultIcon" "" "$INSTDIR\${EXE},0"
  WriteRegStr HKCU "${CLIENT_KEY}\shell\open\command" "" '"$INSTDIR\${EXE}"'
  WriteRegStr HKCU "${CLIENT_KEY}\Capabilities" "ApplicationName" "${APP}"
  WriteRegStr HKCU "${CLIENT_KEY}\Capabilities" "ApplicationIcon" "$INSTDIR\${EXE},0"
  WriteRegStr HKCU "${CLIENT_KEY}\Capabilities" "ApplicationDescription" "Prohlížeč s vestavěným blokováním reklam"
  WriteRegStr HKCU "${CLIENT_KEY}\Capabilities\URLAssociations" "http" "${APP}URL"
  WriteRegStr HKCU "${CLIENT_KEY}\Capabilities\URLAssociations" "https" "${APP}URL"
  WriteRegStr HKCU "${CLIENT_KEY}\Capabilities\FileAssociations" ".htm" "${APP}HTML"
  WriteRegStr HKCU "${CLIENT_KEY}\Capabilities\FileAssociations" ".html" "${APP}HTML"
  WriteRegStr HKCU "${CLIENT_KEY}\Capabilities\StartMenu" "StartMenuInternet" "${APP}"
  WriteRegStr HKCU "Software\RegisteredApplications" "${APP}" "${CLIENT_KEY}\Capabilities"
  ; dát Windows vědět o změně
  System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
SectionEnd

!insertmacro MUI_FUNCTION_DESCRIPTION_BEGIN
  !insertmacro MUI_DESCRIPTION_TEXT ${SecMain}    "Samotný prohlížeč a zástupce v nabídce Start."
  !insertmacro MUI_DESCRIPTION_TEXT ${SecDesktop} "Ikona Ferrox na ploše."
  !insertmacro MUI_DESCRIPTION_TEXT ${SecBrowser} "Umožní nastavit Ferrox jako výchozí prohlížeč (odkazy z jiných aplikací se pak otevřou v něm)."
!insertmacro MUI_FUNCTION_DESCRIPTION_END

; ---------------------------------------------------------------- odinstalace
Section "Uninstall"
  nsExec::Exec 'taskkill /f /im ${EXE}'
  Delete "$INSTDIR\${EXE}"
  ; DLL jen ze složky Ferroxu a jen když je to opravdu ona (pojistka proti smazání cizí složky)
  ${If} ${FileExists} "$INSTDIR\icon.ico"
    Delete "$INSTDIR\*.dll"
  ${EndIf}
  Delete "$INSTDIR\icon.ico"
  Delete "$INSTDIR\Odinstalovat.exe"
  RMDir "$INSTDIR"

  Delete "$DESKTOP\${APP}.lnk"
  Delete "$SMPROGRAMS\${APP}.lnk"

  DeleteRegKey HKCU "${UNINST_KEY}"
  DeleteRegKey HKCU "${CLIENT_KEY}"
  DeleteRegKey HKCU "Software\Classes\${APP}URL"
  DeleteRegKey HKCU "Software\Classes\${APP}HTML"
  DeleteRegValue HKCU "Software\RegisteredApplications" "${APP}"
  DeleteRegKey HKCU "Software\${APP}"
  System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'

  MessageBox MB_YESNO|MB_ICONQUESTION "Smazat i tvoje data (záložky, přihlášení, historii, nastavení, uložená hesla)?" /SD IDNO IDNO keep_data
    RMDir /r "$LOCALAPPDATA\${APP}"
    ; klíč trezoru ve Správci přihlašovacích údajů Windows (keyring: cíl „uživatel.služba“)
    nsExec::Exec 'cmdkey /delete:trezor-hesel.${APP}'
  keep_data:
SectionEnd
