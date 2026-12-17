Unicode true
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

; Install and remove only these shipped source examples, never the user workspace.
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
  File "${SOURCE}\examples\lua\${Name}"
!macroend
!macro RemoveLuaSource Name
  Delete "$INSTDIR\examples\lua\${Name}"
!macroend

Page instfiles
UninstPage uninstConfirm
UninstPage instfiles

Section
  SetOutPath "$INSTDIR"
  File "${SOURCE}\janus-ui.exe"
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
  SetOutPath "$INSTDIR\examples\lua"
  !insertmacro LuaExamples InstallLuaSource
  SetOutPath "$INSTDIR"
  WriteUninstaller "$INSTDIR\Uninstall.exe"
  CreateShortcut "$SMPROGRAMS\Janus.lnk" "$INSTDIR\janus-ui.exe"
  WriteRegStr HKCU "${KEY}" "DisplayName" "Janus"
  WriteRegStr HKCU "${KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${KEY}" "DisplayIcon" "$INSTDIR\janus-ui.exe"
  WriteRegStr HKCU "${KEY}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
SectionEnd

Section "Uninstall"
  Delete "$SMPROGRAMS\Janus.lnk"
  Delete "$INSTDIR\janus-ui.exe"
  Delete "$INSTDIR\janus-automation-lua.exe"
  Delete "$INSTDIR\Lua-LICENSE"
  Delete "$INSTDIR\LICENSE"
  Delete "$INSTDIR\Tabler-LICENSE"
  !insertmacro LuaExamples RemoveLuaSource
  RMDir "$INSTDIR\examples\lua"
  RMDir "$INSTDIR\examples"
  Delete "$INSTDIR\Uninstall.exe"
  DeleteRegKey HKCU "${KEY}"
  RMDir "$INSTDIR"
SectionEnd
