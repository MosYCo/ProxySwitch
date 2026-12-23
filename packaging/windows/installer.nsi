Unicode True
!include "x64.nsh"

Name "BackSwitch"
OutFile "{{OUTFILE}}"
InstallDir "$LOCALAPPDATA\BackSwitch"
InstallDirRegKey HKCU "Software\BackSwitch" "InstallDir"
RequestExecutionLevel user
BrandingText "BackSwitch {{VERSION}}"

Page directory
Page instfiles
UninstPage uninstConfirm
UninstPage instfiles

!macro StopInstalledCaddy
  InitPluginsDir
  File /oname=$PLUGINSDIR\stop-installed-caddy.ps1 "{{ROOT}}\packaging\windows\stop-installed-caddy.ps1"
  ${If} ${RunningX64}
    ${DisableX64FSRedirection}
  ${EndIf}
  nsExec::ExecToStack '"$SYSDIR\WindowsPowerShell\v1.0\powershell.exe" -NoLogo -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$PLUGINSDIR\stop-installed-caddy.ps1" -InstallDirectory "$INSTDIR"'
  Pop $0
  Pop $1
  ${If} ${RunningX64}
    ${EnableX64FSRedirection}
  ${EndIf}
  ${If} $0 != 0
    DetailPrint "$1"
    Abort "Unable to stop the installed Caddy. Exit BackSwitch from its tray menu and retry."
  ${EndIf}
!macroend

Section "BackSwitch" SecMain
  SectionIn RO
  ; A running BackSwitch may hold backswitch.exe open during an in-app update.
  nsExec::ExecToLog 'taskkill /IM backswitch.exe /F'
  Pop $0
  Sleep 600
  !insertmacro StopInstalledCaddy
  SetOutPath "$INSTDIR"
  File /r "{{STAGE}}\*.*"
  WriteUninstaller "$INSTDIR\uninstall.exe"
  WriteRegStr HKCU "Software\BackSwitch" "InstallDir" "$INSTDIR"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\BackSwitch" "DisplayName" "BackSwitch"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\BackSwitch" "DisplayVersion" "{{VERSION}}"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\BackSwitch" "Publisher" "BackSwitch"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\BackSwitch" "DisplayIcon" "$INSTDIR\backswitch.exe"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\BackSwitch" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegDWORD HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\BackSwitch" "NoModify" 1
  WriteRegDWORD HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\BackSwitch" "NoRepair" 1
  CreateDirectory "$SMPROGRAMS\BackSwitch"
  CreateShortcut "$SMPROGRAMS\BackSwitch\BackSwitch.lnk" "$INSTDIR\backswitch.exe"
  CreateShortcut "$DESKTOP\BackSwitch.lnk" "$INSTDIR\backswitch.exe"
  IfSilent no_launch
  ExecShell "open" "$INSTDIR\backswitch.exe"
  no_launch:
SectionEnd

Section "Uninstall"
  nsExec::ExecToLog 'taskkill /IM backswitch.exe /F'
  Pop $0
  Sleep 600
  !insertmacro StopInstalledCaddy
  Delete "$DESKTOP\BackSwitch.lnk"
  Delete "$SMPROGRAMS\BackSwitch\BackSwitch.lnk"
  RMDir "$SMPROGRAMS\BackSwitch"
  DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\BackSwitch"
  DeleteRegKey HKCU "Software\BackSwitch"
  RMDir /r "$INSTDIR"
SectionEnd
