Unicode True
!include "MUI2.nsh"
!include "x64.nsh"
!include "WinVer.nsh"

!define APP "Searcle"
!define VER "1.7.0"
!define UNKEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP}"
!define WV2 "{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}"

Name "Searcle"
OutFile "..\dist\Searcle-Setup-${VER}-x64.exe"
InstallDir "$LOCALAPPDATA\Programs\Searcle"
; Per-user install, no administrator rights needed.
RequestExecutionLevel user
SetCompressor /SOLID lzma
!define MUI_ICON "..\res\icon.ico"
!define MUI_UNICON "..\res\icon.ico"
!define MUI_FINISHPAGE_RUN "$INSTDIR\Searcle.exe"
!define MUI_LANGDLL_ALLLANGUAGES

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_COMPONENTS
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "Russian"
!insertmacro MUI_LANGUAGE "English"

LangString SecMain ${LANG_RUSSIAN} "Программа"
LangString SecMain ${LANG_ENGLISH} "Application"
LangString SecDesk ${LANG_RUSSIAN} "Ярлык на рабочем столе"
LangString SecDesk ${LANG_ENGLISH} "Desktop shortcut"
LangString SecAuto ${LANG_RUSSIAN} "Запускать вместе с Windows"
LangString SecAuto ${LANG_ENGLISH} "Start with Windows"
LangString Need ${LANG_RUSSIAN} "Нужна 64-битная Windows 10 или 11."
LangString Need ${LANG_ENGLISH} "64-bit Windows 10 or 11 is required."
LangString WvGet ${LANG_RUSSIAN} "Устанавливается Microsoft Edge WebView2 Runtime..."
LangString WvGet ${LANG_ENGLISH} "Installing Microsoft Edge WebView2 Runtime..."
LangString WvFail ${LANG_RUSSIAN} "Не удалось установить WebView2 Runtime. Установите его вручную с сайта Microsoft, затем запустите Searcle."
LangString WvFail ${LANG_ENGLISH} "Could not install WebView2 Runtime. Install it manually from Microsoft, then start Searcle."

Function .onInit
  ${IfNot} ${RunningX64}
  ${OrIfNot} ${AtLeastWin10}
    MessageBox MB_ICONSTOP "$(Need)" /SD IDOK
    Abort
  ${EndIf}
  !insertmacro MUI_LANGDLL_DISPLAY
FunctionEnd

Function StopApp
  IfFileExists "$INSTDIR\Searcle.exe" 0 done
    ExecWait '"$INSTDIR\Searcle.exe" --quit'
    Sleep 1500
    ; in case a running copy is stuck
    nsExec::Exec '"$SYSDIR\taskkill.exe" /F /IM Searcle.exe'
    Pop $0
    Sleep 300
  done:
FunctionEnd

; the app's former name
Function RemoveOld
  nsExec::Exec '"$SYSDIR\taskkill.exe" /F /IM obvodka.exe'
  Pop $0
  Sleep 300
  Delete "$LOCALAPPDATA\Programs\Obvodka\obvodka.exe"
  Delete "$LOCALAPPDATA\Programs\Obvodka\WebView2Loader.dll"
  Delete "$LOCALAPPDATA\Programs\Obvodka\uninstall.exe"
  RMDir "$LOCALAPPDATA\Programs\Obvodka"
  RMDir /r "$LOCALAPPDATA\Obvodka"
  Delete "$SMPROGRAMS\Obvodka.lnk"
  Delete "$DESKTOP\Obvodka.lnk"
  SetRegView 64
  DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "Obvodka"
  DeleteRegKey HKCU "Software\Obvodka"
  DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Obvodka"
FunctionEnd

Function HasWebView2
  SetRegView 64
  ReadRegStr $0 HKLM "SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\${WV2}" "pv"
  ${If} $0 == ""
    ReadRegStr $0 HKCU "Software\Microsoft\EdgeUpdate\Clients\${WV2}" "pv"
  ${EndIf}
  ${If} $0 == "0.0.0.0"
    StrCpy $0 ""
  ${EndIf}
FunctionEnd

Section "$(SecMain)" S_MAIN
  SectionIn RO
  Call StopApp
  Call RemoveOld
  SetOutPath "$INSTDIR"
  File "..\dist\Searcle.exe"
  File "..\dist\WebView2Loader.dll"
  WriteUninstaller "$INSTDIR\uninstall.exe"

  ${If} $LANGUAGE == ${LANG_RUSSIAN}
    WriteRegStr HKCU "Software\Searcle" "Language" "ru"
  ${Else}
    WriteRegStr HKCU "Software\Searcle" "Language" "en"
  ${EndIf}
  CreateShortcut "$SMPROGRAMS\Searcle.lnk" "$INSTDIR\Searcle.exe"

  SetRegView 64
  WriteRegStr HKCU "${UNKEY}" "DisplayName" "Searcle (Circle to Search)"
  WriteRegStr HKCU "${UNKEY}" "DisplayVersion" "${VER}"
  WriteRegStr HKCU "${UNKEY}" "DisplayIcon" "$INSTDIR\Searcle.exe"
  WriteRegStr HKCU "${UNKEY}" "Publisher" "Searcle"
  WriteRegStr HKCU "${UNKEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "${UNKEY}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNKEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNKEY}" "NoRepair" 1

  Call HasWebView2
  ${If} $0 == ""
    DetailPrint "$(WvGet)"
    InitPluginsDir
    nsExec::ExecToLog `"$SYSDIR\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -Command "[Net.ServicePointManager]::SecurityProtocol='Tls12'; $$p='$PLUGINSDIR\wv2.exe'; Invoke-WebRequest -UseBasicParsing 'https://go.microsoft.com/fwlink/p/?LinkId=2124703' -OutFile $$p; if ((Get-AuthenticodeSignature $$p).Status -ne 'Valid') { exit 1 }; Start-Process -Wait $$p -ArgumentList '/silent','/install'"`
    Pop $1
    Call HasWebView2
    ${If} $0 == ""
      MessageBox MB_ICONEXCLAMATION "$(WvFail)" /SD IDOK
    ${EndIf}
  ${EndIf}
SectionEnd

Section "$(SecDesk)" S_DESK
  CreateShortcut "$DESKTOP\Searcle.lnk" "$INSTDIR\Searcle.exe"
SectionEnd

Section "$(SecAuto)" S_AUTO
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "Searcle" '"$INSTDIR\Searcle.exe" --background'
SectionEnd

Function un.onInit
  !insertmacro MUI_UNGETLANGUAGE
FunctionEnd

Section "Uninstall"
  ExecWait '"$INSTDIR\Searcle.exe" --quit'
  Sleep 1500
  nsExec::Exec '"$SYSDIR\taskkill.exe" /F /IM Searcle.exe'
  Pop $0
  Sleep 500
  Delete "$INSTDIR\Searcle.exe"
  Delete "$INSTDIR\WebView2Loader.dll"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\Searcle.lnk"
  Delete "$DESKTOP\Searcle.lnk"
  RMDir /r "$APPDATA\Searcle"
  RMDir /r "$LOCALAPPDATA\Searcle"
  SetRegView 64
  DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "Searcle"
  DeleteRegKey HKCU "Software\Searcle"
  DeleteRegKey HKCU "${UNKEY}"
SectionEnd
