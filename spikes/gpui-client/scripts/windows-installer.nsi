; Per-user Windows installer for the official native client (#2660).
;
; Build with release-windows.mjs, which passes VERSION, VERSION_NUMERIC,
; BINARY, HELPERS, ICON and OUTFILE. The installation mode matches the Tauri
; client's `bundle.windows.nsis.installMode: "currentUser"`: no administrator
; rights, `%LOCALAPPDATA%\Koushi`, and registry entries under HKCU.
;
; It accepts the arguments the Tauri updater passes to an NSIS installer
; (`tauri-plugin-updater`): `/S` silent, `/P` passive, `/UPDATE`, `/R`
; restart after installing, and `/ARGS <arguments...>` to give the new client.

Unicode true
!include "MUI2.nsh"
!include "FileFunc.nsh"
!include "StrFunc.nsh"
${StrStr}

!ifndef VERSION
  !error "VERSION is required"
!endif
!ifndef VERSION_NUMERIC
  !define VERSION_NUMERIC "0.0.0.0"
!endif
!ifndef BINARY
  !error "BINARY is required"
!endif
!ifndef HELPERS
  !error "HELPERS is required"
!endif
!ifndef OUTFILE
  !error "OUTFILE is required"
!endif

!define PRODUCT_NAME "Koushi"
!define PRODUCT_IDENTIFIER "chat.koushi.desktop"
!define UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${PRODUCT_NAME}"
!define SCHEME_MATRIX "com.github.shinaoka.koushi-matrix"
!define SCHEME_DESKTOP "koushi-desktop"

Name "${PRODUCT_NAME}"
OutFile "${OUTFILE}"
RequestExecutionLevel user
InstallDir "$LOCALAPPDATA\Koushi"
InstallDirRegKey HKCU "Software\Koushi\Koushi" "InstallDir"
BrandingText "Koushi"
ShowInstDetails show
ShowUninstDetails show

!define MUI_ABORTWARNING
!define MUI_FINISHPAGE_RUN "$INSTDIR\koushi-desktop.exe"
!define MUI_FINISHPAGE_RUN_TEXT "Launch Koushi"
!ifdef ICON
  !define MUI_ICON "${ICON}"
  !define MUI_UNICON "${ICON}"
!endif
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

VIProductVersion "${VERSION_NUMERIC}"
VIAddVersionKey /LANG=${LANG_ENGLISH} "ProductName" "${PRODUCT_NAME}"
VIAddVersionKey /LANG=${LANG_ENGLISH} "ProductVersion" "${VERSION}"
VIAddVersionKey /LANG=${LANG_ENGLISH} "CompanyName" "Koushi contributors"
VIAddVersionKey /LANG=${LANG_ENGLISH} "FileDescription" "Koushi installer"
VIAddVersionKey /LANG=${LANG_ENGLISH} "FileVersion" "${VERSION}"
VIAddVersionKey /LANG=${LANG_ENGLISH} "LegalCopyright" "Copyright 2026 Koushi contributors"

Var RestartApp
Var AppArgs
Var IsUpdate
Var SwitchLine

Function .onInit
  StrCpy $RestartApp "0"
  StrCpy $AppArgs ""
  StrCpy $IsUpdate "0"

  ; Strip the installer's own path, then pad so that the switches below match
  ; whole whitespace-delimited tokens only.
  ${GetParameters} $R1
  StrCpy $SwitchLine " $R1 "

  ; The arguments after /ARGS go to the client. Take them out of the
  ; command line that is searched for installer switches below, so that an
  ; address containing /R or /P cannot be read as one.
  ${StrStr} $R0 $SwitchLine " /ARGS "
  StrCmp $R0 "" switches
    StrCpy $AppArgs $R0 "" 7
    ; Drop the trailing padding space, then spaces before the arguments.
    StrLen $R1 $AppArgs
    StrCmp $R1 0 trim_args
      IntOp $R1 $R1 - 1
      StrCpy $AppArgs $AppArgs $R1
    trim_args:
      StrCpy $R1 $AppArgs 1
      StrCmp $R1 " " 0 args_done
      StrCpy $AppArgs $AppArgs "" 1
      Goto trim_args
    args_done:
    ; What comes before /ARGS is what installer switches are read from.
    StrLen $R1 $SwitchLine
    StrLen $R2 $R0
    IntOp $R1 $R1 - $R2
    StrCpy $SwitchLine $SwitchLine $R1
    StrCpy $SwitchLine "$SwitchLine "
  switches:

  ${StrStr} $R0 $SwitchLine " /UPDATE "
  StrCmp $R0 "" no_update
    StrCpy $IsUpdate "1"
  no_update:

  ${StrStr} $R0 $SwitchLine " /R "
  StrCmp $R0 "" no_restart
    StrCpy $RestartApp "1"
  no_restart:

  ; An update never asks questions. The Tauri updater's default mode is
  ; passive (/P); both /S and /P install without wizard pages here.
  StrCmp $IsUpdate "1" 0 check_silent
    SetSilent silent
  check_silent:
  ${StrStr} $R0 $SwitchLine " /S "
  StrCmp $R0 "" check_passive
    SetSilent silent
  check_passive:
  ${StrStr} $R0 $SwitchLine " /P "
  StrCmp $R0 "" done_init
    SetSilent silent
  done_init:
FunctionEnd

Function RegisterSchemes
  WriteRegStr HKCU "Software\Classes\${SCHEME_MATRIX}" "" "URL:${PRODUCT_IDENTIFIER} protocol"
  WriteRegStr HKCU "Software\Classes\${SCHEME_MATRIX}" "URL Protocol" ""
  WriteRegStr HKCU "Software\Classes\${SCHEME_MATRIX}\DefaultIcon" "" "$INSTDIR\koushi-desktop.exe,0"
  WriteRegStr HKCU "Software\Classes\${SCHEME_MATRIX}\shell\open\command" "" '"$INSTDIR\koushi-desktop.exe" "%1"'

  WriteRegStr HKCU "Software\Classes\${SCHEME_DESKTOP}" "" "URL:${PRODUCT_IDENTIFIER} protocol"
  WriteRegStr HKCU "Software\Classes\${SCHEME_DESKTOP}" "URL Protocol" ""
  WriteRegStr HKCU "Software\Classes\${SCHEME_DESKTOP}\DefaultIcon" "" "$INSTDIR\koushi-desktop.exe,0"
  WriteRegStr HKCU "Software\Classes\${SCHEME_DESKTOP}\shell\open\command" "" '"$INSTDIR\koushi-desktop.exe" "%1"'
FunctionEnd

Function un.RemoveSchemes
  DeleteRegKey HKCU "Software\Classes\${SCHEME_MATRIX}"
  DeleteRegKey HKCU "Software\Classes\${SCHEME_DESKTOP}"
FunctionEnd

Section "Koushi" SecMain
  SectionIn RO
  SetOutPath "$INSTDIR"
  SetOverwrite on
  File /oname=koushi-desktop.exe "${BINARY}"
  File /oname=koushi-mcp.exe "${HELPERS}\koushi-mcp.exe"
  File /oname=koushi.exe "${HELPERS}\koushi.exe"

  WriteRegStr HKCU "Software\Koushi\Koushi" "InstallDir" "$INSTDIR"
  Call RegisterSchemes
  WriteUninstaller "$INSTDIR\uninstall.exe"

  CreateShortcut "$SMPROGRAMS\Koushi.lnk" "$INSTDIR\koushi-desktop.exe" "" "$INSTDIR\koushi-desktop.exe" 0
  CreateShortcut "$SMPROGRAMS\Uninstall Koushi.lnk" "$INSTDIR\uninstall.exe"
  CreateShortcut "$DESKTOP\Koushi.lnk" "$INSTDIR\koushi-desktop.exe" "" "$INSTDIR\koushi-desktop.exe" 0

  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayName" "${PRODUCT_NAME}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "Publisher" "Koushi contributors"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayIcon" "$INSTDIR\koushi-desktop.exe,0"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "${UNINSTALL_KEY}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoRepair" 1
SectionEnd

Function .onInstSuccess
  ; Tauri's updater passes /R with /ARGS. Interactive first installs use the
  ; finish page's Run checkbox instead.
  StrCmp $RestartApp "1" 0 done
    Exec '"$INSTDIR\koushi-desktop.exe" $AppArgs'
  done:
FunctionEnd

Section "Uninstall"
  Delete "$INSTDIR\koushi-desktop.exe"
  Delete "$INSTDIR\koushi-mcp.exe"
  Delete "$INSTDIR\koushi.exe"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\Koushi.lnk"
  Delete "$SMPROGRAMS\Uninstall Koushi.lnk"
  Delete "$DESKTOP\Koushi.lnk"
  Call un.RemoveSchemes
  DeleteRegKey HKCU "Software\Koushi\Koushi"
  DeleteRegKey HKCU "${UNINSTALL_KEY}"
SectionEnd
