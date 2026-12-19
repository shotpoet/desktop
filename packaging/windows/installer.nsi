; ShotPoet 的 Windows 安装程序（NSIS）。按用户安装到 %LOCALAPPDATA%\Programs\ShotPoet，不需要管理员权限，登记 shotpoet:// 协议。
; 编译：makensis /DVERSION=<版本> /DSTAGE=<已备好的应用目录> /DOUTFILE=<输出路径> /DROOT=<仓库根目录> installer.nsi
; 静默参数：/S 静默安装；/UPDATE 表示应用内更新，配合 /PID=<应用进程号> 等该进程退出后覆盖安装，完成后重新启动应用；/D=<目录> 指定安装目录（须放在最后）。

Unicode true
!include "MUI2.nsh"
!include "FileFunc.nsh"
!include "LogicLib.nsh"

!define APP_NAME "ShotPoet"
!define APP_ID "ai.shotpoet.desktop"
!define UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP_ID}"

Name "${APP_NAME}"
OutFile "${OUTFILE}"
InstallDir "$LOCALAPPDATA\Programs\${APP_NAME}"
InstallDirRegKey HKCU "${UNINSTALL_KEY}" "InstallLocation"
RequestExecutionLevel user
SetCompressor /SOLID lzma
BrandingText "${APP_NAME} ${VERSION}"

VIProductVersion "${VERSION}.0"
VIAddVersionKey "ProductName" "${APP_NAME}"
VIAddVersionKey "FileDescription" "${APP_NAME} installer"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "CompanyName" "${APP_NAME}"

Icon "${ROOT}\packaging\icons\shotpoet.ico"
UninstallIcon "${ROOT}\packaging\icons\shotpoet.ico"
!define MUI_ICON "${ROOT}\packaging\icons\shotpoet.ico"
!define MUI_UNICON "${ROOT}\packaging\icons\shotpoet.ico"
!define MUI_FINISHPAGE_RUN "$INSTDIR\shotpoet.exe"

!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"
!insertmacro MUI_LANGUAGE "SimpChinese"

Var Updating

Function .onInit
  StrCpy $Updating "0"
  ${GetParameters} $R0
  ClearErrors
  ${GetOptions} $R0 "/UPDATE" $R1
  ${IfNot} ${Errors}
    StrCpy $Updating "1"
  ${EndIf}

  ; 应用内更新：等发起更新的进程退出（最多 30 秒），避免文件被占用
  ClearErrors
  ${GetOptions} $R0 "/PID=" $R2
  ${IfNot} ${Errors}
  ${AndIf} $R2 != ""
    System::Call 'kernel32::OpenProcess(i 0x100000, i 0, i $R2) p .r1'
    ${If} $1 != 0
      System::Call 'kernel32::WaitForSingleObject(p r1, i 30000)'
      System::Call 'kernel32::CloseHandle(p r1)'
    ${EndIf}
  ${EndIf}
FunctionEnd

Section "Install"
  SetOutPath "$INSTDIR"

  ; 清掉旧版本留下的库文件，避免残留与新版本混用
  Delete "$INSTDIR\*.dll"
  File /r "${STAGE}\*.*"
  WriteUninstaller "$INSTDIR\uninstall.exe"

  ; shotpoet:// 深链接协议
  WriteRegStr HKCU "Software\Classes\shotpoet" "" "URL:${APP_NAME}"
  WriteRegStr HKCU "Software\Classes\shotpoet" "URL Protocol" ""
  WriteRegStr HKCU "Software\Classes\shotpoet\DefaultIcon" "" "$INSTDIR\shotpoet.exe,0"
  WriteRegStr HKCU "Software\Classes\shotpoet\shell\open\command" "" '"$INSTDIR\shotpoet.exe" "%1"'

  ; 控制面板里的卸载项
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayName" "${APP_NAME}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "Publisher" "${APP_NAME}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayIcon" "$INSTDIR\shotpoet.exe"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoRepair" 1

  CreateShortCut "$SMPROGRAMS\${APP_NAME}.lnk" "$INSTDIR\shotpoet.exe"
  CreateShortCut "$DESKTOP\${APP_NAME}.lnk" "$INSTDIR\shotpoet.exe"

  ${If} $Updating == "1"
    Exec '"$INSTDIR\shotpoet.exe"'
  ${EndIf}
SectionEnd

Section "Uninstall"
  Delete "$SMPROGRAMS\${APP_NAME}.lnk"
  Delete "$DESKTOP\${APP_NAME}.lnk"
  DeleteRegKey HKCU "Software\Classes\shotpoet"
  DeleteRegKey HKCU "${UNINSTALL_KEY}"
  ; 用户数据在 %APPDATA%，卸载时保留
  RMDir /r "$INSTDIR"
SectionEnd
