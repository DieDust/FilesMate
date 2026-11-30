Unicode True
RequestExecutionLevel user
SetCompressor /SOLID lzma
SetCompressorDictSize 32

!include "MUI2.nsh"
!include "x64.nsh"

!define PRODUCT "FilesMate Native Launcher Preview"
!define KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\FilesMateNativeLauncherPreview"
!define MARKER ".filesmate-native-launcher-preview"
!define MARKER_VALUE "FilesMateNativeLauncherPreview-v1"
!define SHORTCUT "FilesMate Native Launcher Preview.lnk"

Name "${PRODUCT}"
OutFile "${OUTPUT}"
InstallDir "$LOCALAPPDATA\Programs\FilesMateNativeLauncherPreview"
InstallDirRegKey HKCU "${KEY}" "InstallLocation"
BrandingText "FilesMate ${RELEASE_NAME}"
VIProductVersion "0.1.0.1"
VIAddVersionKey /LANG=2052 "ProductName" "${PRODUCT}"
VIAddVersionKey /LANG=2052 "FileDescription" "FilesMate 启动器预览版安装程序"
VIAddVersionKey /LANG=2052 "FileVersion" "${RELEASE_NAME}"
VIAddVersionKey /LANG=2052 "LegalCopyright" "FilesMate"

Var PreviewArgs

!define MUI_ICON "${APP_ICON}"
!define MUI_UNICON "${APP_ICON}"
!define MUI_ABORTWARNING
!define MUI_DIRECTORYPAGE_TEXT_TOP "$(PreviewDirectoryNote)"
!define MUI_PAGE_CUSTOMFUNCTION_LEAVE CheckTarget
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!define MUI_FINISHPAGE_RUN
!define MUI_FINISHPAGE_RUN_FUNCTION LaunchPreview
!define MUI_FINISHPAGE_RUN_TEXT "$(RunPreview)"
!define MUI_FINISHPAGE_TEXT "$(PreviewReady)"
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "SimpChinese"
!insertmacro MUI_LANGUAGE "English"

LangString PreviewDirectoryNote ${LANG_SIMPCHINESE} "选择启动器预览版的安装目录。预览版使用独立的设置和样本索引。"
LangString PreviewDirectoryNote ${LANG_ENGLISH} "Choose where to install the launcher preview. It uses a separate profile and sample index."
LangString RunPreview ${LANG_SIMPCHINESE} "打开 FilesMate 启动器预览版"
LangString RunPreview ${LANG_ENGLISH} "Open FilesMate Native Launcher Preview"
LangString PreviewReady ${LANG_SIMPCHINESE} "安装完成。启动后按 Ctrl+Alt+F11，搜索“现场路线”即可试用。"
LangString PreviewReady ${LANG_ENGLISH} "Setup is complete. Open the preview and press Ctrl+Alt+F11 to search the sample files."
LangString WrongDirectory ${LANG_SIMPCHINESE} "请选择空目录或已有的 FilesMate 启动器预览版安装目录。"
LangString WrongDirectory ${LANG_ENGLISH} "Choose an empty folder or the existing FilesMate Native Launcher Preview installation folder."
LangString ClosePreview ${LANG_SIMPCHINESE} "请退出 FilesMate 启动器预览版和它的索引进程，再重试。"
LangString ClosePreview ${LANG_ENGLISH} "Exit the FilesMate launcher preview and its index process, then try again."
LangString IndexFailure ${LANG_SIMPCHINESE} "无法建立预览版的样本索引。请查看安装详情。"
LangString IndexFailure ${LANG_ENGLISH} "Setup could not build the sample index. See the installation details."
LangString InstallFailure ${LANG_SIMPCHINESE} "无法写入安装文件或注册预览版。请检查安装目录。"
LangString InstallFailure ${LANG_ENGLISH} "Setup could not write the installation files or register the preview. Check the installation folder."

Function .onInit
  SetShellVarContext current
  ${IfNot} ${RunningX64}
    MessageBox MB_OK|MB_ICONSTOP "This preview requires 64-bit Windows." /SD IDOK
    SetErrorLevel 2
    Abort
  ${EndIf}
FunctionEnd

Function CheckTarget
  ; NSIS GetFullPathName requires an existing path. A fresh destination
  ; still needs to be normalized before the ownership and directory checks.
  System::Call 'kernel32::GetFullPathNameW(w "$INSTDIR", i 1024, w .r0, p 0) i.r1'
  IntCmpU $1 0 rejected
  IntCmpU $1 1024 rejected 0 rejected
  StrCpy $INSTDIR "$0"
  ReadRegStr $0 HKCU "${KEY}" "InstallLocation"
  StrCmp $0 "" inspect
  StrCmp $0 $INSTDIR inspect rejected
  inspect:
    System::Call 'kernel32::GetFileAttributesW(w "$INSTDIR") i.r2 ?e'
    Pop $3
    IntCmp $2 -1 unavailable
    IntOp $2 $2 & 0x10
    IntCmp $2 0 rejected
    IfFileExists "$INSTDIR\${MARKER}" owned contents
  unavailable:
    IntCmp $3 2 ready
    IntCmp $3 3 ready rejected rejected
  owned:
    ClearErrors
    FileOpen $0 "$INSTDIR\${MARKER}" r
    IfErrors rejected
    FileRead $0 $1
    FileClose $0
    StrCmpS $1 "${MARKER_VALUE}" ready rejected
  contents:
    ClearErrors
    FindFirst $0 $1 "$INSTDIR\*"
    IfErrors ready
  next_entry:
    StrCmp $1 "" close_ready
    StrCmp $1 "." advance
    StrCmp $1 ".." advance
    FindClose $0
    Goto rejected
  advance:
    ClearErrors
    FindNext $0 $1
    IfErrors close_ready next_entry
  close_ready:
    FindClose $0
  ready:
    Return
  rejected:
    MessageBox MB_OK|MB_ICONSTOP "$(WrongDirectory)" /SD IDOK
    SetErrorLevel 2
    Abort
FunctionEnd

!macro DefineCheckUnlocked NAME
Function ${NAME}
  Pop $1
  IfFileExists "$1" 0 unlocked
  System::Call 'kernel32::CreateFileW(w r1, i 0x40000000, i 7, p 0, i 3, i 0x80, p 0) p.r0'
  StrCmp $0 -1 locked
  System::Call 'kernel32::CloseHandle(p r0)'
  unlocked:
    Return
  locked:
    MessageBox MB_OK|MB_ICONSTOP "$(ClosePreview)" /SD IDOK
    SetErrorLevel 2
    Abort
FunctionEnd
!macroend

!insertmacro DefineCheckUnlocked CheckUnlocked
!insertmacro DefineCheckUnlocked un.CheckUnlocked

Section "${PRODUCT}"
  Call CheckTarget
  Push "$INSTDIR\filesmate-rust.exe"
  Call CheckUnlocked
  Push "$INSTDIR\filesmate-native-index.exe"
  Call CheckUnlocked
  SetOutPath "$INSTDIR"
  ClearErrors
  FileOpen $0 "$INSTDIR\${MARKER}" w
  IfErrors install_failed
  FileWrite $0 "${MARKER_VALUE}"
  FileClose $0
  IfErrors install_failed

  !include "${PAYLOAD_INSTALL}"
  IfErrors install_failed
  ClearErrors
  SetOutPath "$INSTDIR\PreviewSettings"
  SetOverwrite off
  File /oname=settings.json "${SETTINGS_SEED}"
  SetOverwrite on
  IfErrors install_failed
  SetOutPath "$INSTDIR"
  Call BuildSampleIndex

  StrCpy $PreviewArgs '--native-search-snapshot "$INSTDIR\SampleIndex" --settings-dir "$INSTDIR\PreviewSettings" --data-dir "$INSTDIR\PreviewData" --open "$INSTDIR\SampleFiles"'
  ClearErrors
  WriteUninstaller "$INSTDIR\Uninstall.exe"
  CreateShortCut "$SMPROGRAMS\${SHORTCUT}" "$INSTDIR\filesmate-rust.exe" "$PreviewArgs"
  IfErrors install_failed
  WriteRegStr HKCU "${KEY}" "DisplayName" "${PRODUCT}"
  WriteRegStr HKCU "${KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${KEY}" "DisplayIcon" "$INSTDIR\filesmate-rust.exe"
  WriteRegStr HKCU "${KEY}" "DisplayVersion" "${RELEASE_NAME}"
  WriteRegStr HKCU "${KEY}" "Publisher" "FilesMate"
  WriteRegStr HKCU "${KEY}" "UninstallString" '$\"$INSTDIR\Uninstall.exe$\"'
  WriteRegStr HKCU "${KEY}" "QuietUninstallString" '$\"$INSTDIR\Uninstall.exe$\" /S'
  WriteRegDWORD HKCU "${KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${KEY}" "NoRepair" 1
  WriteRegDWORD HKCU "${KEY}" "EstimatedSize" ${PAYLOAD_KIB}
  IfErrors install_failed
  Goto installed
  install_failed:
    MessageBox MB_OK|MB_ICONSTOP "$(InstallFailure)" /SD IDOK
    SetErrorLevel 1
    Abort
  installed:
SectionEnd

Function BuildSampleIndex
  IfFileExists "$INSTDIR\SampleIndex\filenames.sqlite" check existing_empty
  check:
    nsExec::ExecToStack '"$INSTDIR\filesmate-native-index.exe" info "$INSTDIR\SampleIndex"'
    Pop $0
    Pop $1
    StrCmp $0 "0" ready
    Delete "$INSTDIR\SampleIndex\filenames.sqlite"
    Delete "$INSTDIR\SampleIndex\filenames.sqlite-wal"
    Delete "$INSTDIR\SampleIndex\filenames.sqlite-shm"
  existing_empty:
    RMDir "$INSTDIR\SampleIndex"
    nsExec::ExecToStack '"$INSTDIR\filesmate-native-index.exe" build-directory "$INSTDIR\SampleFiles" "$INSTDIR\SampleIndex"'
    Pop $0
    Pop $1
    DetailPrint "$1"
    StrCmp $0 "0" ready
    MessageBox MB_OK|MB_ICONSTOP "$(IndexFailure)" /SD IDOK
    SetErrorLevel 1
    Abort
  ready:
FunctionEnd

Function LaunchPreview
  SetOutPath "$INSTDIR"
  Exec '"$INSTDIR\filesmate-rust.exe" $PreviewArgs'
FunctionEnd

Section "Uninstall"
  SetShellVarContext current
  ClearErrors
  FileOpen $0 "$INSTDIR\${MARKER}" r
  IfErrors unsafe_target
  FileRead $0 $1
  FileClose $0
  StrCmpS $1 "${MARKER_VALUE}" owned unsafe_target
  unsafe_target:
    SetErrorLevel 2
    Abort
  owned:
  Push "$INSTDIR\filesmate-rust.exe"
  Call un.CheckUnlocked
  Push "$INSTDIR\filesmate-native-index.exe"
  Call un.CheckUnlocked
  !include "${PAYLOAD_UNINSTALL}"
  Delete "$INSTDIR\SampleIndex\filenames.sqlite"
  Delete "$INSTDIR\SampleIndex\filenames.sqlite-wal"
  Delete "$INSTDIR\SampleIndex\filenames.sqlite-shm"
  RMDir "$INSTDIR\SampleIndex"
  Delete "$INSTDIR\Uninstall.exe"
  ReadRegStr $0 HKCU "${KEY}" "InstallLocation"
  StrCmp $0 $INSTDIR 0 done
  Delete "$SMPROGRAMS\${SHORTCUT}"
  DeleteRegKey HKCU "${KEY}"
  done:
SectionEnd
