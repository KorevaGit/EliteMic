; EliteMic installer for Windows 10/11 x64. Built by scripts/build-windows.sh:
;   makensis -DVERSION=0.1.0 -DBIN=<dir with the binaries> -DOUT=<setup.exe> elitemic.nsi
Unicode true
!include "MUI2.nsh"
!include "x64.nsh"
!include "LogicLib.nsh"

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

; Files that may be running (window, tray, updater) or loaded into audiodg.exe (the filter)
; cannot be overwritten but can be renamed: the running copies keep the old file, the new one
; takes over at the next start (the filter: at the Windows audio restart below).
; No reboot is ever needed: a .old file still in use stays until the next install deletes it
; (Delete would make the finish page offer a restart).
!macro Replace NAME
  Delete "$INSTDIR\${NAME}.old"
  ${If} ${FileExists} "$INSTDIR\${NAME}"
    Rename "$INSTDIR\${NAME}" "$INSTDIR\${NAME}.old"
  ${EndIf}
  File "${BIN}\${NAME}"
  Delete "$INSTDIR\${NAME}.old"
!macroend

!define RUN "Software\Microsoft\Windows\CurrentVersion\Run"
!define TASK_SETTINGS "New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -MultipleInstances IgnoreNew"
; Users may start the tasks (from the window and the tray) but not change them, like EliteSIP\AudioRepair.
!define TASK_ACL "D:P(A;;FA;;;BA)(A;;FA;;;SY)(A;;FRFX;;;AU)"

Section "EliteMic"
  ; Shortcuts for every account: trainees share the seats.
  SetShellVarContext all
  SetOutPath "$INSTDIR"
  !insertmacro Replace "elitemic.exe"
  !insertmacro Replace "elitemic-gui.exe"
  !insertmacro Replace "elitemic-updater.exe"
  !insertmacro Replace "elitemic_apo.dll"
  File "elitemic.ico"
!ifdef PROVISIONING
  ; Channel and Basic pair: SYSTEM and administrators only.
  File "/oname=provisioning.json" "${PROVISIONING}"
  nsExec::ExecToLog 'icacls "$INSTDIR\provisioning.json" /inheritance:r /grant:r *S-1-5-18:F *S-1-5-32-544:F'
!endif
  WriteUninstaller "$INSTDIR\uninstall.exe"
  CreateDirectory "$APPDATA\EliteMic\updates"

  CreateShortcut "$SMPROGRAMS\EliteMic.lnk" "$INSTDIR\elitemic-gui.exe" "" "$INSTDIR\elitemic.ico"
  CreateShortcut "$DESKTOP\EliteMic.lnk" "$INSTDIR\elitemic-gui.exe" "" "$INSTDIR\elitemic.ico"
  ; The tray at every login, for every account.
  WriteRegStr HKLM "${RUN}" "EliteMic" '"$INSTDIR\elitemic-gui.exe" --tray'

  WriteRegStr HKLM "${UNINST}" "DisplayName" "EliteMic"
  WriteRegStr HKLM "${UNINST}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKLM "${UNINST}" "Publisher" "EliteMic"
  WriteRegStr HKLM "${UNINST}" "DisplayIcon" "$INSTDIR\elitemic.ico"
  WriteRegStr HKLM "${UNINST}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKLM "${UNINST}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegDWORD HKLM "${UNINST}" "NoModify" 1
  WriteRegDWORD HKLM "${UNINST}" "NoRepair" 1

  ; Filter on every microphone without vendor effects: choosing a headset in the window then
  ; only switches the default microphone, which needs no administrator rights. Windows audio
  ; restarts to load the (new) filter, but not during a call or a recording: then the Attach
  ; task does it as soon as the microphone is free.
  DetailPrint "Подключаю EliteMic к микрофонам"
  nsExec::ExecToLog '"$INSTDIR\elitemic.exe" on --all --reload --default'
  Pop $0
  ${If} $0 != 0
    MessageBox MB_ICONEXCLAMATION "EliteMic установлен, но пока не подключился к микрофонам (код $0).$\nОн подключится сам в течение 5 минут." /SD IDOK
  ${EndIf}

  ; Headsets plugged in later and a deferred audio restart: SYSTEM, at every logon and every 5 minutes.
  DetailPrint "Создаю задачи EliteMic"
  nsExec::ExecToLog `powershell -NoProfile -ExecutionPolicy Bypass -Command "$$a = New-ScheduledTaskAction -Execute '$INSTDIR\elitemic.exe' -Argument 'on --all'; $$t = @((New-ScheduledTaskTrigger -AtLogOn), (New-ScheduledTaskTrigger -Once -At (Get-Date) -RepetitionInterval (New-TimeSpan -Minutes 5))); $$p = New-ScheduledTaskPrincipal -UserId 'SYSTEM' -LogonType ServiceAccount -RunLevel Highest; $$s = ${TASK_SETTINGS} -ExecutionTimeLimit (New-TimeSpan -Minutes 5); Register-ScheduledTask -Force -TaskPath '\EliteMic\' -TaskName Attach -Action $$a -Trigger $$t -Principal $$p -Settings $$s | Out-Null; $$svc = New-Object -ComObject Schedule.Service; $$svc.Connect(); $$svc.GetFolder('\EliteMic').GetTask('Attach').SetSecurityDescriptor('${TASK_ACL}', 0)"`
  ; Updates from the EliteSIP channel: SYSTEM, at startup and every 4 hours (the tray also asks a minute after login).
  nsExec::ExecToLog `powershell -NoProfile -ExecutionPolicy Bypass -Command "$$a = New-ScheduledTaskAction -Execute '$INSTDIR\elitemic-updater.exe'; $$t = @((New-ScheduledTaskTrigger -AtStartup), (New-ScheduledTaskTrigger -Once -At (Get-Date) -RepetitionInterval (New-TimeSpan -Hours 4))); $$p = New-ScheduledTaskPrincipal -UserId 'SYSTEM' -LogonType ServiceAccount -RunLevel Highest; $$s = ${TASK_SETTINGS} -StartWhenAvailable -ExecutionTimeLimit (New-TimeSpan -Minutes 30); Register-ScheduledTask -Force -TaskPath '\EliteMic\' -TaskName Update -Action $$a -Trigger $$t -Principal $$p -Settings $$s | Out-Null; $$svc = New-Object -ComObject Schedule.Service; $$svc.Connect(); $$svc.GetFolder('\EliteMic').GetTask('Update').SetSecurityDescriptor('${TASK_ACL}', 0)"`
SectionEnd

Section "Uninstall"
  SetShellVarContext all
  ; Removing the filter restarts Windows audio, which is refused during a call or a recording.
  nsExec::ExecToLog '"$INSTDIR\elitemic.exe" off'
  Pop $0
  ${If} $0 != 0
    MessageBox MB_ICONEXCLAMATION "Микрофон сейчас занят (звонок или запись). Завершите его и запустите удаление снова." /SD IDOK
    SetErrorLevel 2
    Abort
  ${EndIf}
  nsExec::ExecToLog 'schtasks /Delete /F /TN "EliteMic\Attach"'
  nsExec::ExecToLog 'schtasks /Delete /F /TN "EliteMic\Update"'
  nsExec::ExecToLog 'taskkill /F /IM elitemic-gui.exe'
  DeleteRegValue HKLM "${RUN}" "EliteMic"
  DetailPrint "Возвращаю микрофону прежние настройки"
  nsExec::ExecToLog '"$INSTDIR\elitemic.exe" off --no-restart --unregister'
  Delete "$INSTDIR\elitemic_apo.dll"
  Delete "$INSTDIR\elitemic_apo.dll.old"
  Delete "$INSTDIR\elitemic.exe"
  Delete "$INSTDIR\elitemic-gui.exe"
  Delete "$INSTDIR\elitemic-gui.exe.old"
  Delete "$INSTDIR\elitemic-updater.exe"
  Delete "$INSTDIR\elitemic-updater.exe.old"
  Delete "$INSTDIR\elitemic.exe.old"
  Delete "$INSTDIR\provisioning.json"
  Delete "$INSTDIR\elitemic.ico"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\EliteMic.lnk"
  Delete "$DESKTOP\EliteMic.lnk"
  RMDir /r "$APPDATA\EliteMic"
  RMDir /r "$APPDATA\EliteMicUpdater"
  DeleteRegKey HKLM "Software\EliteMic"
  DeleteRegKey HKLM "${UNINST}"
SectionEnd
