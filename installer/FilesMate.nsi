Unicode True
RequestExecutionLevel user
SetCompressor /SOLID lzma
SetCompressorDictSize 64
ShowInstDetails nevershow

!include "MUI2.nsh"
!include "LogicLib.nsh"
!include "FileFunc.nsh"
!include "nsDialogs.nsh"

Name "FilesMate"
Caption "$(FM_Caption)"
OutFile "${OUTPUT}"
BrandingText "FilesMate ${RELEASE_NAME}"
VIProductVersion "${FILE_VERSION}"
VIAddVersionKey /LANG=2052 "ProductName" "FilesMate"
VIAddVersionKey /LANG=2052 "FileDescription" "FilesMate 安装程序"
VIAddVersionKey /LANG=2052 "FileVersion" "${RELEASE_NAME}"
VIAddVersionKey /LANG=2052 "LegalCopyright" "FilesMate"

Var Worker
Var Result
Var ExitCode
Var UpdateArgs
Var DirectoryNote
Var Upgrade

!define MUI_ICON "${APP_ICON}"
!ifdef RUST_UNINSTALL_WORKER
!define MUI_UNICON "${APP_ICON}"
!endif
!define MUI_ABORTWARNING
!define MUI_DIRECTORYPAGE_TEXT_TOP "$DirectoryNote"
!define MUI_PAGE_CUSTOMFUNCTION_LEAVE InspectDirectory
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!define MUI_FINISHPAGE_RUN
!define MUI_FINISHPAGE_RUN_NOTCHECKED
!define MUI_FINISHPAGE_RUN_TEXT "$(FM_Launch)"
!define MUI_FINISHPAGE_RUN_FUNCTION LaunchInstalled
!define MUI_FINISHPAGE_TEXT "$(FM_Finished)"
!insertmacro MUI_PAGE_FINISH
!ifdef RUST_UNINSTALL_WORKER
Var PurgeCheck
Var PurgeConfirmed
UninstPage custom un.ConfirmRemoval un.CheckRemoval
!insertmacro MUI_UNPAGE_INSTFILES
!endif
!insertmacro MUI_LANGUAGE "English"
!insertmacro MUI_LANGUAGE "SimpChinese"
!insertmacro MUI_LANGUAGE "TradChinese"
!insertmacro MUI_LANGUAGE "Japanese"

!include "Languages.nsh"

Function .onInit
  SetShellVarContext current
  InitPluginsDir
  SetOutPath "$PLUGINSDIR"
  File /oname=FilesMate.Setup.Worker.exe "${WORKER}"
  StrCpy $Worker "$PLUGINSDIR\FilesMate.Setup.Worker.exe"
  StrCpy $Result "$PLUGINSDIR\status.ini"

!ifdef RUST_UNINSTALL_WORKER
  ClearErrors
  WriteUninstaller "$PLUGINSDIR\FilesMate.Uninstall.exe"
  IfErrors 0 +4
  Call ReportFailure
  SetErrorLevel 1
  Abort
!endif

  ${GetParameters} $0
  StrCpy $1 $0 18
  StrCmp $1 "--filesmate-update" 0 manual
  StrCpy $UpdateArgs $0
  SetSilent silent
  Return

  manual:
    Call InspectInstallations
FunctionEnd

Function InspectInstallations
  Delete "$Result"
  ClearErrors
  ExecWait '"$Worker" discover' $ExitCode
  IfErrors failed
  StrCmp $ExitCode 0 0 failed
  StrCmp $INSTDIR "" 0 keep_path
  ReadINIStr $INSTDIR "$Result" "result" "path"
  keep_path:
    ReadINIStr $0 "$Result" "result" "count"
    StrCpy $DirectoryNote "$(FM_ChooseFolder)"
    StrCmp $0 0 done
    StrCpy $DirectoryNote "$(FM_UpdateFolder)"
    StrCmp $0 1 done
    ReadINIStr $1 "$Result" "result" "choices"
    StrCpy $DirectoryNote "$(FM_ChooseInstallation)$\r$\n$1"
  done:
    Return
  failed:
    Call ReportFailure
    SetErrorLevel 1
    Abort
FunctionEnd

Function InspectDirectory
  Delete "$Result"
  ClearErrors
  ExecWait '"$Worker" inspect "$INSTDIR\."' $ExitCode
  IfErrors failed
  StrCmp $ExitCode 0 0 failed
  ReadINIStr $INSTDIR "$Result" "result" "path"
  ReadINIStr $Upgrade "$Result" "result" "upgrade"
  Return
  failed:
    Call ReportFailure
    IfSilent 0 +2
    SetErrorLevel 1
    Abort
FunctionEnd

Section "FilesMate"
  StrCmp $UpdateArgs "" 0 extract
  Call InspectDirectory
  StrCmp $Upgrade "1" 0 extract
  SetDetailsPrint textonly
  prepare:
  DetailPrint "$(FM_ClosingFilesMate)"
  SetDetailsPrint none
  Delete "$Result"
  ClearErrors
  ExecWait '"$Worker" prepare "$INSTDIR\."' $ExitCode
  IfErrors failed
  StrCmp $ExitCode 0 extract
  ReadINIStr $1 "$Result" "result" "busy_pid"
  StrCmp $1 "" failed
  IfSilent failed
  MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "$(FM_BackgroundBusy)" IDRETRY prepare
  Goto cancelled
  extract:
    SetDetailsPrint textonly
    DetailPrint "$(FM_Extracting)"
    SetDetailsPrint none
    ClearErrors
    SetOutPath "$PLUGINSDIR\payload"
    SetOverwrite on
    File /r "${PAYLOAD}\*"
    IfErrors failed
    SetOutPath "$PLUGINSDIR"
    Delete "$Result"
    SetDetailsPrint textonly
    DetailPrint "$(FM_Installing)"
    SetDetailsPrint none
    ClearErrors
    StrCmp $UpdateArgs "" 0 updater
    ExecWait '"$Worker" install "$INSTDIR\."' $ExitCode
    Goto checked
  updater:
    ExecWait '"$Worker" in-app "$EXEPATH" $UpdateArgs' $ExitCode
  checked:
    IfErrors failed
    StrCmp $ExitCode 0 done
    StrCmp $ExitCode 2 cancelled
  failed:
    SetDetailsPrint textonly
    Call ReportFailure
    SetErrorLevel 1
    Abort
  cancelled:
    SetErrorLevel 2
    Abort
  done:
    SetErrorLevel 0
SectionEnd

Function LaunchInstalled
  SetOutPath "$PLUGINSDIR"
  Delete "$Result"
  ClearErrors
  ExecWait '"$Worker" launch "$INSTDIR\."' $ExitCode
  IfErrors failed
  StrCmp $ExitCode 0 done
  failed:
    Call ReportFailure
  done:
FunctionEnd

Function ReportFailure
  ReadINIStr $1 "$Result" "result" "association_error"
  ${If} $1 == "1"
    StrCpy $0 "$(FM_RepairAttention)"
    Goto display
  ${EndIf}
  ReadINIStr $1 "$Result" "result" "profile_error"
  ${If} $1 == "1"
    ReadINIStr $1 "$Result" "result" "profile_path"
    ${If} $1 == ""
      StrCpy $0 "$(FM_ProfileError)"
    ${Else}
      StrCpy $0 "$(FM_ProfileConflict)"
    ${EndIf}
    Goto display
  ${EndIf}
  ReadINIStr $1 "$Result" "result" "busy_pid"
  StrCmp $1 "" +3
  StrCpy $0 "$(FM_BackgroundBusy)"
  Goto display
  ReadINIStr $0 "$Result" "result" "message"
  StrCmp $0 "" 0 display
  StrCpy $0 "$(FM_Failed)"
  display:
    DetailPrint "$0"
    IfSilent +2
    MessageBox MB_OK|MB_ICONSTOP "$0"
FunctionEnd

!ifdef RUST_UNINSTALL_WORKER
Function un.ConfirmRemoval
  !insertmacro MUI_HEADER_TEXT "$(FM_RemoveTitle)" "$(FM_RemoveIntro)"
  StrCpy $PurgeConfirmed 0
  nsDialogs::Create 1018
  Pop $0
  ${If} $0 == error
    Abort
  ${EndIf}
  ${NSD_CreateLabel} 0 1u 100% 14u "$(FM_RemoveLocation)"
  Pop $0
  ${NSD_CreateText} 0 15u 100% 14u "$INSTDIR"
  Pop $0
  SendMessage $0 ${EM_SETREADONLY} 1 0
  ${NSD_CreateLabel} 0 38u 100% 27u "$(FM_RemoveShell)"
  Pop $0
  ${NSD_CreateCheckbox} 0 72u 100% 16u "$(FM_RemoveProfile)"
  Pop $PurgeCheck
  ${NSD_Uncheck} $PurgeCheck
  ${NSD_CreateLabel} 10u 93u 96% 40u "$(FM_RemoveExplain)"
  Pop $0
  nsDialogs::Show
FunctionEnd

Function un.CheckRemoval
  StrCpy $PurgeConfirmed 0
  ${NSD_GetState} $PurgeCheck $0
  ${If} $0 == ${BST_CHECKED}
    MessageBox MB_YESNO|MB_DEFBUTTON2|MB_ICONEXCLAMATION "$(FM_RemoveWarning)" IDYES confirmed
    ${NSD_Uncheck} $PurgeCheck
    Abort
    confirmed:
    StrCpy $PurgeConfirmed 1
  ${EndIf}
FunctionEnd

Section "Uninstall"
  SetShellVarContext current
  InitPluginsDir
  SetOutPath "$PLUGINSDIR"
  File /oname=FilesMate.Uninstall.Worker.exe "${RUST_UNINSTALL_WORKER}"
  StrCpy $2 "uninstall"
  IfSilent keep_profile
  StrCmp $PurgeConfirmed "1" 0 keep_profile
  StrCpy $2 "uninstall-with-profile"
  keep_profile:
  ClearErrors
  ExecWait '"$PLUGINSDIR\FilesMate.Uninstall.Worker.exe" $2 "$INSTDIR\." "${PRODUCT_ID}"' $ExitCode
  IfErrors failed
  StrCmp $ExitCode 0 done
  failed:
    ReadINIStr $1 "$PLUGINSDIR\status.ini" "result" "association_error"
    ${If} $1 == "1"
      StrCpy $0 "$(FM_RestoreBlocked)"
      Goto uninstall_display
    ${EndIf}
    ReadINIStr $1 "$PLUGINSDIR\status.ini" "result" "cleanup_error"
    ${If} $1 == "1"
      StrCpy $0 "$(FM_RemoveIncomplete)"
      Goto uninstall_display
    ${EndIf}
    ReadINIStr $1 "$PLUGINSDIR\status.ini" "result" "busy_pid"
    StrCmp $1 "" +3
    StrCpy $0 "$(FM_BackgroundBusy)"
    Goto uninstall_display
    ReadINIStr $0 "$PLUGINSDIR\status.ini" "result" "message"
    StrCmp $0 "" 0 +2
    StrCpy $0 "$(FM_UninstallFailed)"
    uninstall_display:
    DetailPrint "$0"
    IfSilent +2
    MessageBox MB_OK|MB_ICONSTOP "$0"
    SetErrorLevel 1
    Abort
  done:
    SetErrorLevel 0
SectionEnd
!endif
