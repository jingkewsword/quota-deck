; Quota Deck 0.5.0/0.5.1 used a different display name. Tauri derives
; its NSIS keys from productName, NOT the stable bundle identifier.
!define QD_OLD "Quota Deck Rust Preview"
!define QD_UNINSTALL "Software\Microsoft\Windows\CurrentVersion\Uninstall\${QD_OLD}"
!define MUI_CUSTOMFUNCTION_GUIINIT QdRestoreUpgradeDir

Var QdLegacyDir

; Never invoke an old UninstallString. Only upgrade a matching per-user
; installation, and leave /D and the user's directory-page choice alone.
Function QdRestoreUpgradeDir
  StrCpy $QdLegacyDir ""
  ReadRegStr $0 HKCU "Software\github\${QD_OLD}" ""
  ${If} $0 == ""
    Return
  ${EndIf}
  ReadRegStr $1 HKCU "${QD_UNINSTALL}" "MainBinaryName"
  ReadRegStr $2 HKCU "${QD_UNINSTALL}" "InstallLocation"
  ReadRegStr $3 HKCU "${QD_UNINSTALL}" "UninstallString"
  ReadRegStr $4 HKCU "${QD_UNINSTALL}" "Publisher"
  ReadRegStr $5 HKCU "${QD_UNINSTALL}" "DisplayName"
  ${If} $1 != "quota-deck-tauri.exe"
  ${OrIf} $2 != '"$0"'
  ${OrIf} $3 != '"$0\uninstall.exe"'
  ${OrIf} $4 != "github"
  ${OrIf} $5 != "${QD_OLD}"
    Return
  ${EndIf}
  ; Ignore stale entries, non-local paths and redirected destinations.
  StrCpy $1 $0 2 1
  GetFullPathName $2 "$0"
  ${If} $1 != ":\"
  ${OrIf} $2 != $0
    Return
  ${EndIf}
  StrCpy $1 "$0\uninstall.exe"
  Call QdCheckPath
  StrCpy $1 "$0\quota-deck-tauri.exe"
  ${If} $2 != 1
    Return
  ${EndIf}
  Call QdCheckPath
  ${If} $2 != 1
    Return
  ${EndIf}
  StrCpy $QdLegacyDir $0
  ReadRegStr $1 HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Quota Deck" "DisplayName"
  ${If} $1 == ""
  ${AndIf} $INSTDIR == "$LOCALAPPDATA\Quota Deck"
    StrCpy $INSTDIR $QdLegacyDir
  ${EndIf}
FunctionEnd

Function QdCheckPath
  StrCpy $2 0
  ${Do}
    System::Call 'kernel32::GetFileAttributesW(w r1) i.r3'
    IntOp $3 $3 & 0x400
    ${If} $3 != 0
      Return
    ${EndIf}
    ${GetParent} "$1" $1
    StrLen $3 $1
  ${LoopWhile} $3 > 2
  StrCpy $2 1
FunctionEnd

!macro NSIS_HOOK_PREINSTALL
  ; Silent installs have no GUI callback. SetOutPath already ran in Tauri.
  ${If} ${Silent}
    StrCpy $R9 $INSTDIR
    Call QdRestoreUpgradeDir
    ${If} $CmdLineInstallDir != ""
      StrCpy $INSTDIR $R9
    ${EndIf}
    SetOutPath "$INSTDIR"
  ${EndIf}
!macroend

!macro QdMigrateShortcut folder
  !insertmacro IsShortcutTarget "${folder}\${QD_OLD}.lnk" "$INSTDIR\${MAINBINARYNAME}.exe"
  Pop $ShortcutTargetMatches
  ${If} $ShortcutTargetMatches = 1
    ${If} ${FileExists} "${folder}\${PRODUCTNAME}.lnk"
      !insertmacro IsShortcutTarget "${folder}\${PRODUCTNAME}.lnk" "$INSTDIR\${MAINBINARYNAME}.exe"
      Pop $ShortcutTargetMatches
      ${If} $ShortcutTargetMatches = 1
        Delete "${folder}\${QD_OLD}.lnk"
      ${EndIf}
    ${Else}
      Rename "${folder}\${QD_OLD}.lnk" "${folder}\${PRODUCTNAME}.lnk"
    ${EndIf}
  ${EndIf}
!macroend

!macro NSIS_HOOK_POSTINSTALL
  ReadRegStr $0 HKCU "${UNINSTKEY}" "InstallLocation"
  ReadRegStr $1 HKCU "${UNINSTKEY}" "DisplayVersion"
  ${If} $INSTDIR == $QdLegacyDir
  ${AndIf} $0 == '"$INSTDIR"'
  ${AndIf} $1 == "${VERSION}"
  ${AndIf} ${FileExists} "$INSTDIR\${MAINBINARYNAME}.exe"
  ${AndIf} ${FileExists} "$INSTDIR\uninstall.exe"
    !insertmacro QdMigrateShortcut "$SMPROGRAMS"
    !insertmacro QdMigrateShortcut "$DESKTOP"
    DeleteRegKey HKCU "${QD_UNINSTALL}"
    DeleteRegValue HKCU "Software\github\${QD_OLD}" ""
    DeleteRegKey /ifempty HKCU "Software\github\${QD_OLD}"
  ${EndIf}
!macroend
