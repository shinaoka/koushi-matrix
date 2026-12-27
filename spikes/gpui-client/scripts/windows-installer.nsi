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
${UnStrStr}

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
Var IsSilent
Var SwitchLine
Var KoushiStopFailed

; Strips surrounding quote marks from $R0, in place. Tauri writes some
; registry paths with quote marks inside the value.
Function StripQuotes
  StrCpy $R2 $R0 1
  StrCmp $R2 '"' 0 strip_quotes_end
    StrCpy $R0 $R0 "" 1
  strip_quotes_end:
  StrLen $R2 $R0
  StrCmp $R2 0 strip_quotes_done
    IntOp $R2 $R2 - 1
    StrCpy $R3 $R0 1 $R2
    StrCmp $R3 '"' 0 strip_quotes_done
      StrCpy $R0 $R0 -1
  strip_quotes_done:
FunctionEnd

; Finds the folder of an existing installation from the uninstall entry, as
; Tauri's installer does. Tauri writes the uninstall key, not our old
; `Software\Koushi\Koushi\InstallDir` value.
Function ReadExistingInstallDir
  StrCpy $R0 ""
  ReadRegStr $R0 HKCU "${UNINSTALL_KEY}" "InstallLocation"
  StrCmp $R0 "" read_uninstall_string
    Call StripQuotes
    StrCmp $R0 "" read_uninstall_string
    Goto install_dir_done
  read_uninstall_string:
    ReadRegStr $R1 HKCU "${UNINSTALL_KEY}" "UninstallString"
    StrCmp $R1 "" install_dir_done
    StrCpy $R0 $R1
    Call StripQuotes
    ${GetParent} $R0 $R0
  install_dir_done:
FunctionEnd

Function .onInit
  StrCpy $RestartApp "0"
  StrCpy $AppArgs ""
  StrCpy $IsUpdate "0"
  StrCpy $IsSilent "0"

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
    StrCpy $IsSilent "1"
    SetSilent silent
  check_silent:
  ${StrStr} $R0 $SwitchLine " /S "
  StrCmp $R0 "" check_passive
    StrCpy $IsSilent "1"
    SetSilent silent
  check_passive:
  ${StrStr} $R0 $SwitchLine " /P "
  StrCmp $R0 "" dir
    StrCpy $IsSilent "1"
    SetSilent silent
  dir:

  ; NSIS reads /D= from anywhere on the command line, even from /ARGS. For
  ; /UPDATE, and when an existing installation is known, take the folder from
  ; its uninstall entry instead of the command line.
  Call ReadExistingInstallDir
  StrCmp $IsUpdate "1" 0 check_existing_dir
    StrCmp $R0 "" 0 set_existing_dir
      StrCpy $INSTDIR "$LOCALAPPDATA\Koushi"
      Goto dir_done
    set_existing_dir:
      StrCpy $INSTDIR $R0
      Goto dir_done
  check_existing_dir:
    StrCmp $R0 "" dir_done
      StrCpy $INSTDIR $R0
  dir_done:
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

; Whether one image is running: $R0 is the image name, $R1 becomes "1" or "0".
!macro DefineKoushiProcessFunctions prefix
Function ${prefix}ProcessRunning
  StrCpy $R1 "0"
  ReadEnvStr $R5 USERNAME
  nsExec::ExecToStack '$SYSDIR\tasklist.exe /FI "IMAGENAME eq $R0" /FI "USERNAME eq $R5" /FO CSV /NH'
  Pop $R2
  Pop $R3
!if "${prefix}" == ""
  ${StrStr} $R2 $R3 '"$R0"'
!else
  ${UnStrStr} $R2 $R3 '"$R0"'
!endif
  StrCmp $R2 "" process_not_running
    StrCpy $R1 "1"
  process_not_running:
FunctionEnd

; Whether any of the installed programs is running, in $R1.
Function ${prefix}AnyKoushiRunning
  StrCpy $R1 "0"
  StrCpy $R0 "koushi-desktop.exe"
  Call ${prefix}ProcessRunning
  StrCmp $R1 "1" any_running
  StrCpy $R0 "koushi-mcp.exe"
  Call ${prefix}ProcessRunning
  StrCmp $R1 "1" any_running
  StrCpy $R0 "koushi.exe"
  Call ${prefix}ProcessRunning
  any_running:
FunctionEnd

; Asks the running programs to close cleanly before anything is replaced.
Function ${prefix}AskKoushiToQuit
  ; A current native client answers --quit and closes its stores. Only send
  ; it when the desktop client is running: an older client that does not
  ; know --quit would start normally and stay.
  StrCpy $R0 "koushi-desktop.exe"
  Call ${prefix}ProcessRunning
  StrCmp $R1 "1" 0 ask_close
    IfFileExists "$INSTDIR\koushi-desktop.exe" 0 ask_close
      Exec '"$INSTDIR\koushi-desktop.exe" --quit'
      ; Wait at most about 5 seconds for it to close its stores.
      StrCpy $R4 "0"
      wait_quit:
        StrCpy $R0 "koushi-desktop.exe"
        Call ${prefix}ProcessRunning
        StrCmp $R1 "0" ask_close
        IntOp $R4 $R4 + 1
        StrCmp $R4 10 ask_close
        Sleep 500
        Goto wait_quit
  ask_close:
  ; Older clients get the ordinary close request (WM_CLOSE), never /F yet.
  ReadEnvStr $R5 USERNAME
  nsExec::ExecToStack '$SYSDIR\taskkill.exe /IM koushi-desktop.exe /FI "USERNAME eq $R5"'
  Pop $R0
  Pop $R1
  nsExec::ExecToStack '$SYSDIR\taskkill.exe /IM koushi-mcp.exe /FI "USERNAME eq $R5"'
  Pop $R0
  Pop $R1
  nsExec::ExecToStack '$SYSDIR\taskkill.exe /IM koushi.exe /FI "USERNAME eq $R5"'
  Pop $R0
  Pop $R1
FunctionEnd

; Stops Koushi before the first File or Delete. Ends it only as a last resort:
; the stores are encrypted and should close themselves.
Function ${prefix}StopRunningKoushi
  StrCpy $KoushiStopFailed "0"
  Call ${prefix}AnyKoushiRunning
  StrCmp $R1 "0" stopped

  Call ${prefix}AskKoushiToQuit

  ; Wait up to about 10 seconds for a clean exit.
  StrCpy $R4 "0"
  wait_clean:
    Call ${prefix}AnyKoushiRunning
    StrCmp $R1 "0" stopped
    IntOp $R4 $R4 + 1
    StrCmp $R4 20 force
    Sleep 500
    Goto wait_clean

  force:
  ; Last resort: terminate the processes that did not close. No /T: Koushi
  ; may have started the user's browser, which must stay.
  ReadEnvStr $R5 USERNAME
  nsExec::ExecToStack '$SYSDIR\taskkill.exe /F /IM koushi-desktop.exe /FI "USERNAME eq $R5"'
  Pop $R0
  Pop $R1
  nsExec::ExecToStack '$SYSDIR\taskkill.exe /F /IM koushi-mcp.exe /FI "USERNAME eq $R5"'
  Pop $R0
  Pop $R1
  nsExec::ExecToStack '$SYSDIR\taskkill.exe /F /IM koushi.exe /FI "USERNAME eq $R5"'
  Pop $R0
  Pop $R1
  StrCpy $R4 "0"
  wait_forced:
    Call ${prefix}AnyKoushiRunning
    StrCmp $R1 "0" stopped
    IntOp $R4 $R4 + 1
    StrCmp $R4 10 force_failed
    Sleep 500
    Goto wait_forced

  force_failed:
    StrCpy $KoushiStopFailed "1"
  stopped:
FunctionEnd
!macroend

!insertmacro DefineKoushiProcessFunctions ""
!insertmacro DefineKoushiProcessFunctions "un."

Section "Koushi" SecMain
  SectionIn RO
  SetOutPath "$INSTDIR"
  SetOverwrite on

  Call StopRunningKoushi
  StrCmp $KoushiStopFailed "1" 0 processes_stopped
    SetErrorLevel 1
    Abort
  processes_stopped:

  ClearErrors
  File /oname=koushi-desktop.exe "${BINARY}"
  IfErrors install_failed
  ClearErrors
  File /oname=koushi-mcp.exe "${HELPERS}\koushi-mcp.exe"
  IfErrors install_failed
  ClearErrors
  File /oname=koushi.exe "${HELPERS}\koushi.exe"
  IfErrors install_failed
  Goto installed

  install_failed:
    SetErrorLevel 1
    Abort

  installed:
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
  ; Tauri's updater passes /R with /ARGS in silent mode. Interactive installs
  ; use the finish page's Run checkbox instead, so /R does not launch twice.
  StrCmp $IsSilent "1" 0 done
  StrCmp $RestartApp "1" 0 done
    Exec '"$INSTDIR\koushi-desktop.exe" $AppArgs'
  done:
FunctionEnd

Section "Uninstall"
  Call un.StopRunningKoushi
  StrCmp $KoushiStopFailed "1" 0 processes_stopped
    SetErrorLevel 1
    Abort
  processes_stopped:

  ClearErrors
  Delete "$INSTDIR\koushi-desktop.exe"
  Delete "$INSTDIR\koushi-mcp.exe"
  Delete "$INSTDIR\koushi.exe"
  IfErrors uninstall_failed
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\Koushi.lnk"
  Delete "$SMPROGRAMS\Uninstall Koushi.lnk"
  Delete "$DESKTOP\Koushi.lnk"
  Call un.RemoveSchemes
  DeleteRegKey HKCU "Software\Koushi\Koushi"
  DeleteRegKey HKCU "${UNINSTALL_KEY}"
  Goto uninstalled

  uninstall_failed:
    SetErrorLevel 1
    Abort

  uninstalled:
SectionEnd
