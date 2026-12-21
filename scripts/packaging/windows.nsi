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

Page instfiles
UninstPage uninstConfirm
UninstPage instfiles

Section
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
