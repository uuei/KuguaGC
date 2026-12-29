; UueiPulse NSIS Installer Script
; Copyright (c) 2026 uuei — MIT OR Apache-2.0

!include "MUI2.nsh"
!include "LogicLib.nsh"

!ifndef TARGET_DIR
  !define TARGET_DIR "..\..\target\x86_64-pc-windows-msvc\release"
!endif
!ifndef VERSION
  !define VERSION "1.0.0"
!endif

Name "UueiPulse by uuei"
OutFile "..\..\dist\UueiPulse-${VERSION}-x64-setup.exe"
InstallDir "$PROGRAMFILES64\UueiPulse"
InstallDirRegKey HKLM "Software\uuei\UueiPulse" "InstallDir"
RequestExecutionLevel admin
Unicode True

!define MUI_ICON "..\..\assets\uuei-pulse.ico"
!define MUI_UNICON "..\..\assets\uuei-pulse.ico"
!define MUI_ABORTWARNING

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_LICENSE "..\..\LICENSE-MIT"
!insertmacro MUI_PAGE_COMPONENTS
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "SimpChinese"
!insertmacro MUI_LANGUAGE "English"

!macro StopExistingUueiPulse
  ; Gracefully restore tracked processes, close GUI, stop service, and poll until STOPPED.
  IfFileExists "$INSTDIR\uuei-pulse.exe" 0 +2
    nsExec::ExecToLog '"$INSTDIR\uuei-pulse.exe" proc eco restore-all'
  nsExec::ExecToLog 'taskkill /F /IM UueiPulse.exe'
  nsExec::ExecToLog 'sc stop UueiPulseService'
  StrCpy $0 0
  ${DoWhile} $0 < 20
    nsExec::ExecToStack 'cmd /C sc query UueiPulseService | findstr /I "STOPPED"'
    Pop $1
    Pop $2
    ${If} $1 == 0
      ${ExitDo}
    ${EndIf}
    nsExec::ExecToStack 'cmd /C sc query UueiPulseService'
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

Function un.onInit
  SetRegView 64
  SetShellVarContext all
FunctionEnd

Section "UueiPulse Core (GUI + CLI + Rules)" SecCore
  SectionIn RO
  SetRegView 64
  SetShellVarContext all

  !insertmacro StopExistingUueiPulse

  SetOutPath "$INSTDIR"
  File "${TARGET_DIR}\UueiPulse.exe"
  File "${TARGET_DIR}\UueiPulseService.exe"
  File "${TARGET_DIR}\uuei-pulse.exe"
  File "..\..\LICENSE-MIT"
  File "..\..\LICENSE-APACHE"

  SetOutPath "$INSTDIR\assets\rules"
  File "..\..\assets\rules\ai-dev-rules.toml"
  File "..\..\assets\rules\winapp2-sample.ini"

  CreateDirectory "$SMPROGRAMS\UueiPulse"
  CreateShortcut "$SMPROGRAMS\UueiPulse\UueiPulse.lnk" "$INSTDIR\UueiPulse.exe"
  CreateShortcut "$SMPROGRAMS\UueiPulse\Uninstall UueiPulse.lnk" "$INSTDIR\Uninstall.exe"

  WriteRegStr HKLM "Software\uuei\UueiPulse" "InstallDir" "$INSTDIR"
  WriteRegStr HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\UueiPulse" "DisplayName" "UueiPulse by uuei"
  WriteRegStr HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\UueiPulse" "Publisher" "uuei"
  WriteRegStr HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\UueiPulse" "DisplayVersion" "${VERSION}"
  WriteRegStr HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\UueiPulse" "DisplayIcon" "$INSTDIR\UueiPulse.exe"
  WriteRegStr HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\UueiPulse" "URLInfoAbout" "https://github.com/uuei/UueiPulse"
  WriteRegStr HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\UueiPulse" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegStr HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\UueiPulse" "QuietUninstallString" '"$INSTDIR\Uninstall.exe" /S'
  WriteRegDWORD HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\UueiPulse" "NoModify" 1
  WriteRegDWORD HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\UueiPulse" "NoRepair" 1
  WriteUninstaller "$INSTDIR\Uninstall.exe"
SectionEnd

Section "Install Privileged Background Service (UueiPulseService)" SecService
  nsExec::ExecToLog '"$INSTDIR\UueiPulseService.exe" --install'
  nsExec::ExecToLog 'sc start UueiPulseService'
SectionEnd

Section "Add uuei-pulse CLI to System PATH" SecPath
  nsExec::ExecToLog `powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -Command "$$dir = '$INSTDIR'.TrimEnd('\'); $$cur = [Environment]::GetEnvironmentVariable('Path', 'Machine'); $$parts = @(); if ($$cur) { $$parts = @(($$cur -split ';') | Where-Object { $$_ -and $$_.TrimEnd('\') -ine $$dir }) }; $$parts += $$dir; [Environment]::SetEnvironmentVariable('Path', ($$parts -join ';'), 'Machine')"`
SectionEnd

Section "Start UueiPulse Minimized in System Tray on Login" SecAutostart
  WriteRegStr HKLM "Software\Microsoft\Windows\CurrentVersion\Run" "UueiPulse" '"$INSTDIR\UueiPulse.exe" --minimized'
SectionEnd

Section "Uninstall"
  SetRegView 64
  SetShellVarContext all

  !insertmacro StopExistingUueiPulse
  IfFileExists "$INSTDIR\UueiPulseService.exe" 0 +2
    nsExec::ExecToLog '"$INSTDIR\UueiPulseService.exe" --uninstall'

  DeleteRegValue HKLM "Software\Microsoft\Windows\CurrentVersion\Run" "UueiPulse"
  nsExec::ExecToLog `powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -Command "$$dir = '$INSTDIR'.TrimEnd('\'); $$cur = [Environment]::GetEnvironmentVariable('Path', 'Machine'); if ($$cur) { $$parts = @(($$cur -split ';') | Where-Object { $$_ -and $$_.TrimEnd('\') -ine $$dir }); [Environment]::SetEnvironmentVariable('Path', ($$parts -join ';'), 'Machine') }"`

  Delete "$INSTDIR\UueiPulse.exe"
  Delete "$INSTDIR\UueiPulseService.exe"
  Delete "$INSTDIR\uuei-pulse.exe"
  Delete "$INSTDIR\LICENSE-MIT"
  Delete "$INSTDIR\LICENSE-APACHE"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir /r "$INSTDIR\assets"
  RMDir "$INSTDIR"

  Delete "$SMPROGRAMS\UueiPulse\UueiPulse.lnk"
  Delete "$SMPROGRAMS\UueiPulse\Uninstall UueiPulse.lnk"
  RMDir "$SMPROGRAMS\UueiPulse"

  DeleteRegKey HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\UueiPulse"
  DeleteRegKey HKLM "Software\uuei\UueiPulse"
SectionEnd
