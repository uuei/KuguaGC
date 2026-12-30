; KuguaGC NSIS Installer Script
; Copyright (c) 2026 uuei — MIT OR Apache-2.0

!include "MUI2.nsh"
!include "LogicLib.nsh"
!include "FileFunc.nsh"

!ifndef TARGET_DIR
  !define TARGET_DIR "..\..\target\x86_64-pc-windows-msvc\release"
!endif
!ifndef VERSION
  !define VERSION "2.2.3"
!endif

Name "KuguaGC by uuei"
OutFile "..\..\dist\KuguaGC-${VERSION}-x64-setup.exe"
InstallDir "$PROGRAMFILES64\KuguaGC"
InstallDirRegKey HKLM "Software\uuei\KuguaGC" "InstallDir"
RequestExecutionLevel admin
Unicode True

!define MUI_ICON "..\..\assets\kugua-gc.ico"
!define MUI_UNICON "..\..\assets\kugua-gc.ico"
!define MUI_ABORTWARNING

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_LICENSE "..\..\LICENSE-MIT"
!insertmacro MUI_PAGE_COMPONENTS
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!define MUI_FINISHPAGE_RUN
!define MUI_FINISHPAGE_RUN_FUNCTION "LaunchKuguaGCUser"
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "SimpChinese"
!insertmacro MUI_LANGUAGE "English"

!macro StopExistingKuguaGC
  ; Gracefully restore tracked processes, close GUI, stop service, and poll until STOPPED.
  IfFileExists "$INSTDIR\kugua-gc.exe" 0 +2
    nsExec::ExecToLog '"$INSTDIR\kugua-gc.exe" proc eco restore-all'
  nsExec::ExecToLog 'taskkill /F /IM KuguaGC.exe'
  Sleep 300
  nsExec::ExecToLog 'sc stop KuguaGCService'
  StrCpy $0 0
  ${DoWhile} $0 < 20
    nsExec::ExecToStack 'cmd /C sc query KuguaGCService | findstr /I "STOPPED"'
    Pop $1
    Pop $2
    ${If} $1 == 0
      ${ExitDo}
    ${EndIf}
    nsExec::ExecToStack 'cmd /C sc query KuguaGCService'
    Pop $1
    Pop $2
    ${If} $1 != 0
      ${ExitDo}
    ${EndIf}
    Sleep 500
    IntOp $0 $0 + 1
  ${Loop}
!macroend

Function .onInit
  SetRegView 64
  SetShellVarContext all
FunctionEnd

Function LaunchKuguaGCUser
  Exec 'explorer.exe "$INSTDIR\KuguaGC.exe"'
FunctionEnd

Function .onInstSuccess
  ${GetParameters} $R0
  ClearErrors
  ${GetOptions} $R0 "/LAUNCH" $R1
  ${IfNot} ${Errors}
    Exec 'explorer.exe "$INSTDIR\KuguaGC.exe"'
  ${EndIf}
FunctionEnd

Function un.onInit
  SetRegView 64
  SetShellVarContext all
FunctionEnd

Section "KuguaGC Core (GUI + CLI + Rules)" SecCore
  SectionIn RO
  SetRegView 64
  SetShellVarContext all

  !insertmacro StopExistingKuguaGC

  SetOutPath "$INSTDIR"
  File "${TARGET_DIR}\KuguaGC.exe"
  File "${TARGET_DIR}\KuguaGCService.exe"
  File "${TARGET_DIR}\kugua-gc.exe"
  File "..\..\LICENSE-MIT"
  File "..\..\LICENSE-APACHE"

  SetOutPath "$INSTDIR\assets\rules"
  File "..\..\assets\rules\ai-dev-rules.toml"
  File "..\..\assets\rules\winapp2-sample.ini"

  CreateDirectory "$SMPROGRAMS\KuguaGC"
  CreateShortcut "$SMPROGRAMS\KuguaGC\KuguaGC.lnk" "$INSTDIR\KuguaGC.exe"
  CreateShortcut "$SMPROGRAMS\KuguaGC\Uninstall KuguaGC.lnk" "$INSTDIR\Uninstall.exe"

  WriteRegStr HKLM "Software\uuei\KuguaGC" "InstallDir" "$INSTDIR"
  WriteRegStr HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\KuguaGC" "DisplayName" "KuguaGC by uuei"
  WriteRegStr HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\KuguaGC" "Publisher" "uuei"
  WriteRegStr HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\KuguaGC" "DisplayVersion" "${VERSION}"
  WriteRegStr HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\KuguaGC" "DisplayIcon" "$INSTDIR\KuguaGC.exe"
  WriteRegStr HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\KuguaGC" "URLInfoAbout" "https://github.com/uuei/KuguaGC"
  WriteRegStr HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\KuguaGC" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegStr HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\KuguaGC" "QuietUninstallString" '"$INSTDIR\Uninstall.exe" /S'
  WriteRegDWORD HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\KuguaGC" "NoModify" 1
  WriteRegDWORD HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\KuguaGC" "NoRepair" 1
  WriteUninstaller "$INSTDIR\Uninstall.exe"
SectionEnd

Section "Install Privileged Background Service (KuguaGCService)" SecService
  nsExec::ExecToLog '"$INSTDIR\KuguaGCService.exe" --install'
  nsExec::ExecToLog 'sc start KuguaGCService'
SectionEnd

Section "Add kugua-gc CLI to System PATH" SecPath
  nsExec::ExecToLog `powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -Command "$$dir = '$INSTDIR'.TrimEnd('\'); $$cur = [Environment]::GetEnvironmentVariable('Path', 'Machine'); $$parts = @(); if ($$cur) { $$parts = @(($$cur -split ';') | Where-Object { $$_ -and $$_.TrimEnd('\') -ine $$dir }) }; $$parts += $$dir; [Environment]::SetEnvironmentVariable('Path', ($$parts -join ';'), 'Machine')"`
SectionEnd

Section "Start KuguaGC Minimized in System Tray on Login" SecAutostart
  WriteRegStr HKLM "Software\Microsoft\Windows\CurrentVersion\Run" "KuguaGC" '"$INSTDIR\KuguaGC.exe" --minimized'
SectionEnd

Section "Uninstall"
  SetRegView 64
  SetShellVarContext all

  !insertmacro StopExistingKuguaGC
  IfFileExists "$INSTDIR\KuguaGCService.exe" 0 +2
    nsExec::ExecToLog '"$INSTDIR\KuguaGCService.exe" --uninstall'

  DeleteRegValue HKLM "Software\Microsoft\Windows\CurrentVersion\Run" "KuguaGC"
  nsExec::ExecToLog `powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -Command "$$dir = '$INSTDIR'.TrimEnd('\'); $$cur = [Environment]::GetEnvironmentVariable('Path', 'Machine'); if ($$cur) { $$parts = @(($$cur -split ';') | Where-Object { $$_ -and $$_.TrimEnd('\') -ine $$dir }); [Environment]::SetEnvironmentVariable('Path', ($$parts -join ';'), 'Machine') }"`

  Delete "$INSTDIR\KuguaGC.exe"
  Delete "$INSTDIR\KuguaGCService.exe"
  Delete "$INSTDIR\kugua-gc.exe"
  Delete "$INSTDIR\LICENSE-MIT"
  Delete "$INSTDIR\LICENSE-APACHE"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir /r "$INSTDIR\assets"
  RMDir /r "$INSTDIR\KuguaGC.exe.WebView2"
  RMDir "$INSTDIR"

  Delete "$SMPROGRAMS\KuguaGC\KuguaGC.lnk"
  Delete "$SMPROGRAMS\KuguaGC\Uninstall KuguaGC.lnk"
  RMDir "$SMPROGRAMS\KuguaGC"

  DeleteRegKey HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\KuguaGC"
  DeleteRegKey HKLM "Software\uuei\KuguaGC"
SectionEnd
