Unicode true
!include "MUI2.nsh"
!include "FileFunc.nsh"
RequestExecutionLevel user
Name "Janus"
OutFile "${OUTPUT}"
InstallDir "$LOCALAPPDATA\Programs\Janus"
Icon "${ICONFILE}"
UninstallIcon "${ICONFILE}"
VIProductVersion "${NUMERIC}.0"
VIAddVersionKey "ProductName" "Janus"
VIAddVersionKey "FileDescription" "Janus Setup"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "LegalCopyright" "XiaoPb"
!define KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\XiaoPb.Janus"
; Existing releases register DisplayIcon, which NSIS converts to its parent.
InstallDirRegKey HKCU "${KEY}" "DisplayIcon"
Var PreviousDir
Var OtherDir


; The data root may be the installation root. Treat these as user-owned once present.
!macro LuaExamples Action
  !insertmacro ${Action} "preview-ping.lua"
  !insertmacro ${Action} "preview-parameters.lua"
  !insertmacro ${Action} "preview-binary.lua"
  !insertmacro ${Action} "preview-encoding.lua"
  !insertmacro ${Action} "device-wait-any.lua"
  !insertmacro ${Action} "device-protocol-frame.lua"
  !insertmacro ${Action} "device-tcp-accept.lua"
!macroend
!macro InstallLuaSource Name
  File "${SOURCE}\scripts\lua\${Name}"
!macroend

!insertmacro MUI_PAGE_WELCOME
!define MUI_PAGE_CUSTOMFUNCTION_PRE DirectoryPre
!define MUI_PAGE_CUSTOMFUNCTION_LEAVE ValidateDirectory
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"
!insertmacro MUI_LANGUAGE "SimpChinese"
LangString InvalidDirectory ${LANG_ENGLISH} "Choose a writable, separate Janus folder. An existing installation must be updated in place."
LangString InvalidDirectory ${LANG_SIMPCHINESE} "请选择可写的独立 Janus 目录。已安装的版本必须在原目录升级。"

Function .onInit
  ; Keep silent setup non-interactive; choose the operating-system language.
  System::Call 'kernel32::GetUserDefaultUILanguage() i .r0'
  StrCmp $0 ${LANG_SIMPCHINESE} 0 readPrevious
  StrCpy $LANGUAGE ${LANG_SIMPCHINESE}
  readPrevious:
  ReadRegStr $0 HKCU "${KEY}" "DisplayIcon"
  StrCmp $0 "" readOther
  ${GetParent} "$0" $PreviousDir
  GetFullPathName $PreviousDir "$PreviousDir"
  readOther:
  SetRegView 64
  ReadRegStr $OtherDir HKCU "Software\XiaoPb\JanusMsi\Components" "InstallLocation"
  SetRegView 32
  StrCmp $OtherDir "" 0 normalizeOther
  StrCpy $OtherDir "$LOCALAPPDATA\Janus MSI"
  normalizeOther:
  GetFullPathName $OtherDir "$OtherDir"
FunctionEnd

Function DirectoryPre
  StrCmp $PreviousDir "" freshInstall
  StrCpy $INSTDIR $PreviousDir
  Abort ; An upgrade is deliberately not a relocation operation.
  freshInstall:
FunctionEnd

Function ValidateDirectory
  GetFullPathName $INSTDIR "$INSTDIR"
  ${GetRoot} "$INSTDIR" $0
  StrCmp $INSTDIR $0 invalid
  StrCmp $INSTDIR "$0\" invalid
  StrCmp $PreviousDir "" fresh
  StrCmp $INSTDIR $PreviousDir checkOther invalid
  fresh:
  IfFileExists "$INSTDIR\janus-ui.exe" invalid
  IfFileExists "$INSTDIR\janus-delivery-kind" invalid
  IfFileExists "$INSTDIR\Uninstall.exe" invalid
  checkOther:
  StrCmp $INSTDIR $OtherDir invalid
  Return
  invalid:
  SetErrorLevel 2
  IfSilent abortInvalid
  MessageBox MB_OK|MB_ICONSTOP "$(InvalidDirectory)"
  abortInvalid:
  Abort
FunctionEnd

Section
  Call ValidateDirectory
  ClearErrors
  CreateDirectory "$INSTDIR"
  IfErrors directoryFailure
  GetTempFileName $0 "$INSTDIR"
  IfErrors directoryFailure
  Delete "$0"
  IfErrors directoryFailure
  Goto directoryReady
  directoryFailure:
  SetErrorLevel 3
  IfSilent abortUnwritable
  MessageBox MB_OK|MB_ICONSTOP "$(InvalidDirectory)"
  abortUnwritable:
  Abort
  directoryReady:
  SetOutPath "$INSTDIR"
  File "${SOURCE}\janus-ui.exe"
  File "${SOURCE}\janus-delivery-kind"
!ifdef WITH_LUA
  File "${SOURCE}\janus-automation-lua.exe"
  File "${SOURCE}\Lua-LICENSE"
!else
  ; Remove the previous bundled worker when downgrading to a core-only build.
  Delete "$INSTDIR\janus-automation-lua.exe"
  Delete "$INSTDIR\Lua-LICENSE"
!endif
  File "${SOURCE}\LICENSE"
  File "${SOURCE}\Tabler-LICENSE"
  File "${SOURCE}\Lucide-LICENSE"
  File "${SOURCE}\Minisign-Verify-LICENSE"
  SetOutPath "$INSTDIR\scripts\lua"
  SetOverwrite off
  !insertmacro LuaExamples InstallLuaSource
  SetOverwrite lastused
  SetOutPath "$INSTDIR"
  WriteUninstaller "$INSTDIR\Uninstall.exe"
  CreateShortcut "$SMPROGRAMS\Janus.lnk" "$INSTDIR\janus-ui.exe"
  WriteRegStr HKCU "${KEY}" "DisplayName" "Janus"
  WriteRegStr HKCU "${KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${KEY}" "DisplayIcon" "$INSTDIR\janus-ui.exe"
  WriteRegStr HKCU "${KEY}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
SectionEnd

Section "Uninstall"
  Delete "$SMPROGRAMS\Janus.lnk"
  Delete "$INSTDIR\janus-ui.exe"
  Delete "$INSTDIR\janus-delivery-kind"
  Delete "$INSTDIR\janus-automation-lua.exe"
  Delete "$INSTDIR\Lua-LICENSE"
  Delete "$INSTDIR\LICENSE"
  Delete "$INSTDIR\Tabler-LICENSE"
  Delete "$INSTDIR\Lucide-LICENSE"
  Delete "$INSTDIR\Minisign-Verify-LICENSE"
  ; Preserve all Lua sources because this directory may be the user workspace.
  Delete "$INSTDIR\Uninstall.exe"
  DeleteRegKey HKCU "${KEY}"
  RMDir "$INSTDIR"
SectionEnd
