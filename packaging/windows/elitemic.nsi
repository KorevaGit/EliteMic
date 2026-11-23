; EliteMic installer for Windows 10/11 x64. Built by scripts/build-windows.sh:
;   makensis -DVERSION=0.1.0 -DBIN=<dir with the binaries> -DOUT=<setup.exe> elitemic.nsi
Unicode true
!include "MUI2.nsh"
!include "x64.nsh"

Name "EliteMic"
OutFile "${OUT}"
InstallDir "$PROGRAMFILES64\EliteMic"
RequestExecutionLevel admin
SetCompressor /SOLID lzma
BrandingText "EliteMic ${VERSION}"

!define MUI_ICON "elitemic.ico"
!define MUI_UNICON "elitemic.ico"
!define MUI_FINISHPAGE_RUN "$INSTDIR\elitemic-gui.exe"
!define MUI_FINISHPAGE_RUN_TEXT "Открыть EliteMic"
!define UNINST "Software\Microsoft\Windows\CurrentVersion\Uninstall\EliteMic"

!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "Russian"

VIProductVersion "${VERSION}.0"
VIAddVersionKey /LANG=${LANG_RUSSIAN} "ProductName" "EliteMic"
VIAddVersionKey /LANG=${LANG_RUSSIAN} "FileDescription" "Установка EliteMic"
VIAddVersionKey /LANG=${LANG_RUSSIAN} "FileVersion" "${VERSION}"
VIAddVersionKey /LANG=${LANG_RUSSIAN} "ProductVersion" "${VERSION}"
VIAddVersionKey /LANG=${LANG_RUSSIAN} "LegalCopyright" "EliteMic contributors"

Function .onInit
  ${IfNot} ${RunningX64}
    MessageBox MB_ICONSTOP "EliteMic работает только на 64-битной Windows 10 или 11."
    Abort
  ${EndIf}
  SetRegView 64
FunctionEnd

Function un.onInit
  SetRegView 64
FunctionEnd

Section "EliteMic"
  ; Shortcuts for every account: trainees share the seats.
  SetShellVarContext all
  SetOutPath "$INSTDIR"
  ; An older version is loaded into the audio engine: take it off first so the DLL can be replaced.
  IfFileExists "$INSTDIR\elitemic.exe" 0 +3
    DetailPrint "Отключаю предыдущую версию"
    nsExec::ExecToLog '"$INSTDIR\elitemic.exe" off'
  File "${BIN}\elitemic.exe"
  File "${BIN}\elitemic-gui.exe"
  File "${BIN}\elitemic_apo.dll"
  File "elitemic.ico"
  WriteUninstaller "$INSTDIR\uninstall.exe"

  CreateShortcut "$SMPROGRAMS\EliteMic.lnk" "$INSTDIR\elitemic-gui.exe" "" "$INSTDIR\elitemic.ico"
  CreateShortcut "$DESKTOP\EliteMic.lnk" "$INSTDIR\elitemic-gui.exe" "" "$INSTDIR\elitemic.ico"

  WriteRegStr HKLM "${UNINST}" "DisplayName" "EliteMic"
  WriteRegStr HKLM "${UNINST}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKLM "${UNINST}" "Publisher" "EliteMic"
  WriteRegStr HKLM "${UNINST}" "DisplayIcon" "$INSTDIR\elitemic.ico"
  WriteRegStr HKLM "${UNINST}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKLM "${UNINST}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegDWORD HKLM "${UNINST}" "NoModify" 1
  WriteRegDWORD HKLM "${UNINST}" "NoRepair" 1

  ; Filter on the default microphone; the window can move it to another headset later.
  DetailPrint "Подключаю EliteMic к микрофону по умолчанию (звук Windows перезапустится)"
  nsExec::ExecToLog '"$INSTDIR\elitemic.exe" on --default'
  Pop $0
  ${If} $0 != 0
    MessageBox MB_ICONEXCLAMATION "EliteMic установлен, но не подключился к микрофону (код $0).$\nПодключите его в окне EliteMic или перезагрузите компьютер."
  ${EndIf}
SectionEnd

Section "Uninstall"
  SetShellVarContext all
  DetailPrint "Возвращаю микрофону прежние настройки"
  nsExec::ExecToLog '"$INSTDIR\elitemic.exe" off --unregister'
  Delete /REBOOTOK "$INSTDIR\elitemic_apo.dll"
  Delete "$INSTDIR\elitemic.exe"
  Delete "$INSTDIR\elitemic-gui.exe"
  Delete "$INSTDIR\elitemic.ico"
  Delete "$INSTDIR\uninstall.exe"
  RMDir /REBOOTOK "$INSTDIR"
  Delete "$SMPROGRAMS\EliteMic.lnk"
  Delete "$DESKTOP\EliteMic.lnk"
  RMDir /r "$APPDATA\EliteMic"
  DeleteRegKey HKLM "Software\EliteMic"
  DeleteRegKey HKLM "${UNINST}"
SectionEnd
