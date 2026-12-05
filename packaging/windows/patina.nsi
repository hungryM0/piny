Unicode true
RequestExecutionLevel user
SetCompressor /SOLID lzma
!include "MUI2.nsh"
!include "LogicLib.nsh"

!define INSTALLATION_ID "Ceceliaee.Patina"
!define INSTALL_KEY "Software\${INSTALLATION_ID}"
!define UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${INSTALLATION_ID}"
!define RUN_KEY "Software\Microsoft\Windows\CurrentVersion\Run"

Name "Patina"
OutFile "${OUTPUT_FILE}"
InstallDir "$LOCALAPPDATA\Programs\Patina"
InstallDirRegKey HKCU "${INSTALL_KEY}" "InstallLocation"
VIProductVersion "${RESOURCE_VERSION}"
VIAddVersionKey /LANG=2052 "ProductName" "Patina"
VIAddVersionKey /LANG=2052 "CompanyName" "Ceceliaee"
VIAddVersionKey /LANG=2052 "FileDescription" "Patina 安装程序"
VIAddVersionKey /LANG=2052 "FileVersion" "${APP_VERSION}"
VIAddVersionKey /LANG=2052 "LegalCopyright" "Ceceliaee"
Icon "..\..\apps\patina\assets\icons\icon.ico"
UninstallIcon "..\..\apps\patina\assets\icons\icon.ico"

!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "SimpChinese"

!macro Init
  SetRegView 64
  SetShellVarContext current
  System::Call 'kernel32::CreateMutexW(p 0, i 0, w "Local\${INSTALLATION_ID}.Setup") p.r1 ?e'
  Pop $2
  ${If} $1 == 0
  ${OrIf} $2 == 183
    SetErrorLevel 1
    Abort "Patina 安装或卸载正在进行。"
  ${EndIf}
!macroend

Function .onInit
  !insertmacro Init
FunctionEnd

Function un.onInit
  !insertmacro Init
FunctionEnd

!macro StopRecorder IMAGE
  ClearErrors
  ExecWait '"${IMAGE}" --stop' $0
  ${If} ${Errors}
  ${OrIf} $0 != 0
    SetErrorLevel 1
    Abort "无法停止 Patina。请先结束录制，再重试。"
  ${EndIf}
!macroend

Section "Patina"
  ReadRegStr $3 HKCU "${INSTALL_KEY}" "InstallLocation"
  ${If} $3 != ""
  ${AndIf} $3 != $INSTDIR
    SetErrorLevel 1
    Abort "请使用现有安装目录，或卸载后再更改安装目录。"
  ${EndIf}
  IfFileExists "$INSTDIR\.patina-previous.exe" 0 stage
  IfFileExists "$INSTDIR\patina.exe" reject_previous 0
  Rename "$INSTDIR\.patina-previous.exe" "$INSTDIR\patina.exe"
  IfErrors reject_previous
  Goto stage
  reject_previous:
    SetErrorLevel 1
    Abort "安装目录存在待处理的旧程序文件。"
  stage:
  SetOutPath "$INSTDIR"
  ClearErrors
  File /oname=.patina-staged.exe "${APP_BINARY}"
  IfErrors failed
  !insertmacro StopRecorder "$INSTDIR\.patina-staged.exe"
  IfFileExists "$INSTDIR\patina.exe" 0 publish
  Rename "$INSTDIR\patina.exe" "$INSTDIR\.patina-previous.exe"
  IfErrors failed
  publish:
  Rename "$INSTDIR\.patina-staged.exe" "$INSTDIR\patina.exe"
  IfErrors restore
  WriteUninstaller "$INSTDIR\uninstall.exe"
  IfErrors rollback

  WriteRegStr HKCU "${INSTALL_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayName" "Patina"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayVersion" "${APP_VERSION}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "Publisher" "Ceceliaee"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "${RUN_KEY}" "${INSTALLATION_ID}" '"$INSTDIR\patina.exe"'
  CreateShortcut "$SMPROGRAMS\Patina.lnk" "$INSTDIR\patina.exe"
  Delete "$INSTDIR\.patina-previous.exe"
  Goto done

  rollback:
  Delete "$INSTDIR\patina.exe"
  restore:
  IfFileExists "$INSTDIR\.patina-previous.exe" 0 failed
  Rename "$INSTDIR\.patina-previous.exe" "$INSTDIR\patina.exe"
  failed:
  Delete "$INSTDIR\.patina-staged.exe"
  SetErrorLevel 1
  Abort "无法写入 Patina 安装文件。"
  done:
SectionEnd

Function .onInstSuccess
  Exec '"$INSTDIR\patina.exe"'
FunctionEnd

Section "Uninstall"
  IfFileExists "$INSTDIR\patina.exe" 0 remove
  !insertmacro StopRecorder "$INSTDIR\patina.exe"
  Delete "$INSTDIR\patina.exe"
  ${If} ${Errors}
    SetErrorLevel 1
    Abort "无法移除 Patina 程序文件。"
  ${EndIf}
  remove:
  DeleteRegValue HKCU "${RUN_KEY}" "${INSTALLATION_ID}"
  DeleteRegKey HKCU "${UNINSTALL_KEY}"
  DeleteRegKey HKCU "${INSTALL_KEY}"
  Delete "$SMPROGRAMS\Patina.lnk"
  Delete "$INSTDIR\.patina-staged.exe"
  Delete "$INSTDIR\.patina-previous.exe"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
SectionEnd
