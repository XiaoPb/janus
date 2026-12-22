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

; NSIS GetFullPathName also tries to find the target file and returns an
; empty string when it is absent. A new installation directory is intentionally
; absent. Use Win32's lexical absolute-path API first, then normalize existing
; 8.3 aliases. Return empty for invalid/oversized/relative paths or roots.
Function NormalizeDirectory
  Exch $0
  Push $1
  Push $2
  StrCpy $1 $0 2
  StrCmp $1 "\\" uncPath
  StrCpy $1 $0 1 1
  StrCmp $1 ":" 0 badPath
  StrCpy $1 $0 1 2
  StrCmp $1 "\" normalizePath badPath
  uncPath:
  StrCpy $1 $0 4
  StrCmp $1 "\\?\" badPath
  StrCmp $1 "\\.\" badPath
  normalizePath:
  System::Call 'kernel32::GetFullPathNameW(t r0, i ${NSIS_MAX_STRLEN}, t .r1, p 0) i .r2'
  IntCmp $2 0 badPath badPath checkFullLength
  checkFullLength:
  IntCmp $2 ${NSIS_MAX_STRLEN} badPath fullReady badPath
  fullReady:
  StrCpy $0 $1
  System::Call 'kernel32::GetLongPathNameW(t r0, t .r1, i ${NSIS_MAX_STRLEN}) i .r2'
  IntCmp $2 0 trimSlash trimSlash checkLongLength
  checkLongLength:
  IntCmp $2 ${NSIS_MAX_STRLEN} badPath longReady badPath
  longReady:
  StrCpy $0 $1
  trimSlash:
  StrCpy $1 $0 1 -1
  StrCmp $1 "\" 0 checkRoot
  StrCpy $0 $0 -1
  Goto trimSlash
  checkRoot:
  ${GetRoot} "$0" $1
  StrCmp $1 "" badPath
  StrCmp $0 $1 badPath
  Goto done
  badPath:
  StrCpy $0 ""
  done:
  Pop $2
  Pop $1
  Exch $0
FunctionEnd

Function .onInit
  ; Keep silent setup non-interactive; choose the operating-system language.
  System::Call 'kernel32::GetUserDefaultUILanguage() i .r0'
  StrCmp $0 ${LANG_SIMPCHINESE} 0 readPrevious
  StrCpy $LANGUAGE ${LANG_SIMPCHINESE}
  readPrevious:
  ReadRegStr $0 HKCU "${KEY}" "DisplayIcon"
  StrCmp $0 "" readOther
  ${GetParent} "$0" $PreviousDir
  Push $PreviousDir
  Call NormalizeDirectory
  Pop $PreviousDir
  StrCmp $PreviousDir "" invalidRegistration
  readOther:
  SetRegView 64
  ReadRegStr $OtherDir HKCU "Software\XiaoPb\JanusMsi\Components" "InstallLocation"
  SetRegView 32
  StrCmp $OtherDir "" 0 normalizeOther
  StrCpy $OtherDir "$LOCALAPPDATA\Janus MSI"
  normalizeOther:
  Push $OtherDir
  Call NormalizeDirectory
  Pop $OtherDir
  StrCmp $OtherDir "" invalidRegistration
  Return
  invalidRegistration:
  SetErrorLevel 4
  IfSilent abortRegistration
  MessageBox MB_OK|MB_ICONSTOP "$(InvalidDirectory)"
  abortRegistration:
  Abort
FunctionEnd

Function DirectoryPre
  StrCmp $PreviousDir "" freshInstall
  StrCpy $INSTDIR $PreviousDir
  Abort ; An upgrade is deliberately not a relocation operation.
  freshInstall:
FunctionEnd

Function ValidateDirectory
  Push $INSTDIR
  Call NormalizeDirectory
  Pop $INSTDIR
  StrCmp $INSTDIR "" invalidPath
  StrCmp $PreviousDir "" fresh
  StrCmp $INSTDIR $PreviousDir checkOther relocation
  fresh:
  IfFileExists "$INSTDIR\janus-ui.exe" collision
  IfFileExists "$INSTDIR\janus-delivery-kind" collision
  IfFileExists "$INSTDIR\Uninstall.exe" collision
  checkOther:
  StrCmp $INSTDIR $OtherDir collision
  Return
  invalidPath:
  SetErrorLevel 4
  Goto abortMessage
  collision:
  SetErrorLevel 5
  Goto abortMessage
  relocation:
  SetErrorLevel 2
  abortMessage:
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
