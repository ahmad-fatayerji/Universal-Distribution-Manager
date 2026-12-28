; Per-user installer for UDM. Built by build.ps1, which passes:
;   /DVERSION=x.y.z  /DSTAGE=<folder with the program files>  /DOUTFILE=<setup.exe>
;
; It needs no administrator rights, never touches folders registered in the app,
; and keeps the app's data on uninstall unless the user asks otherwise.

Unicode true
!include "MUI2.nsh"
!include "LogicLib.nsh"

!ifndef VERSION
  !error "VERSION must be defined; use build.ps1"
!endif
!ifndef STAGE
  !error "STAGE must be defined; use build.ps1"
!endif
!ifndef OUTFILE
  !error "OUTFILE must be defined; use build.ps1"
!endif

!define UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\UDM"
!define RUN_KEY "Software\Microsoft\Windows\CurrentVersion\Run"

Name "UDM"
OutFile "${OUTFILE}"
RequestExecutionLevel user
InstallDir "$LOCALAPPDATA\Programs\UDM"
InstallDirRegKey HKCU "${UNINSTALL_KEY}" "InstallLocation"
SetCompressor /SOLID lzma

!insertmacro MUI_PAGE_COMPONENTS
!define MUI_PAGE_CUSTOMFUNCTION_LEAVE CheckFolder
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!define MUI_FINISHPAGE_RUN "$INSTDIR\udm.exe"
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

; The folder is emptied by name on uninstall and swapped file by file by the
; updater, so it must be a new or empty folder, or an earlier installation.
Function CheckFolder
  IfFileExists "$INSTDIR\udm.exe" done
  FindFirst $0 $1 "$INSTDIR\*"
  ${DoWhile} $1 != ""
    ${If} $1 != "."
    ${AndIf} $1 != ".."
      FindClose $0
      MessageBox MB_ICONEXCLAMATION "Choose an empty folder for UDM."
      Abort
    ${EndIf}
    FindNext $0 $1
  ${Loop}
  FindClose $0
done:
FunctionEnd

; A running program cannot be replaced or removed.
!macro RequireClosed
  ${Do}
    ClearErrors
    ${IfNot} ${FileExists} "$INSTDIR\udm.exe"
      ${ExitDo}
    ${EndIf}
    FileOpen $0 "$INSTDIR\udm.exe" a
    ${IfNot} ${Errors}
      FileClose $0
      ${ExitDo}
    ${EndIf}
    MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "Close UDM to continue." /SD IDCANCEL IDRETRY +2
    Abort
  ${Loop}
!macroend

Section "UDM" SecProgram
  SectionIn RO
  !insertmacro RequireClosed
  ; These files replace whatever a self-update left unfinished. Without its
  ; journal the app does not try to restore the version from before that.
  Delete "$INSTDIR.update\journal.json"
  SetOutPath "$INSTDIR"
  File "${STAGE}\udm.exe"
  File "${STAGE}\udm-cli.exe"
  File "${STAGE}\udm-updater.exe"
  WriteUninstaller "$INSTDIR\uninstall.exe"

  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayName" "UDM"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayIcon" "$INSTDIR\udm.exe"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoRepair" 1
SectionEnd

Section "Start menu shortcut" SecStartMenu
  CreateShortcut "$SMPROGRAMS\UDM.lnk" "$INSTDIR\udm.exe"
SectionEnd

Section /o "Desktop shortcut" SecDesktop
  CreateShortcut "$DESKTOP\UDM.lnk" "$INSTDIR\udm.exe"
SectionEnd

Section /o "Start when I sign in" SecStartup
  WriteRegStr HKCU "${RUN_KEY}" "UDM" '"$INSTDIR\udm.exe" --background'
SectionEnd

; Opening such a file only shows it in the app; nothing is applied without
; confirmation there.
!macro Associate EXTENSION PROGID DESCRIPTION
  WriteRegStr HKCU "Software\Classes\${PROGID}" "" "${DESCRIPTION}"
  WriteRegStr HKCU "Software\Classes\${PROGID}\DefaultIcon" "" "$INSTDIR\udm.exe,0"
  WriteRegStr HKCU "Software\Classes\${PROGID}\shell\open\command" "" '"$INSTDIR\udm.exe" "%1"'
  WriteRegStr HKCU "Software\Classes\${EXTENSION}" "" "${PROGID}"
!macroend

!macro Unassociate EXTENSION PROGID
  ReadRegStr $0 HKCU "Software\Classes\${EXTENSION}" ""
  ${If} $0 == "${PROGID}"
    DeleteRegValue HKCU "Software\Classes\${EXTENSION}" ""
    DeleteRegKey /ifempty HKCU "Software\Classes\${EXTENSION}"
  ${EndIf}
  DeleteRegKey HKCU "Software\Classes\${PROGID}"
!macroend

!macro RefreshAssociations
  System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
!macroend

Section "Open UDM files with UDM" SecFiles
  !insertmacro Associate ".udmpatch" "UDM.Patch" "UDM update file"
  !insertmacro Associate ".udmlist" "UDM.FileList" "UDM file list"
  !insertmacro Associate ".udmaddon" "UDM.Addon" "UDM add-on"
  !insertmacro RefreshAssociations
SectionEnd

Section "Uninstall"
  !insertmacro RequireClosed
  ; Only what was installed, by name: never a recursive delete of $INSTDIR.
  Delete "$INSTDIR\udm.exe"
  Delete "$INSTDIR\udm-cli.exe"
  Delete "$INSTDIR\udm-updater.exe"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  ; The updater's own working folder beside the program.
  RMDir /r "$INSTDIR.update"

  Delete "$SMPROGRAMS\UDM.lnk"
  Delete "$DESKTOP\UDM.lnk"
  DeleteRegValue HKCU "${RUN_KEY}" "UDM"
  !insertmacro Unassociate ".udmpatch" "UDM.Patch"
  !insertmacro Unassociate ".udmlist" "UDM.FileList"
  !insertmacro Unassociate ".udmaddon" "UDM.Addon"
  !insertmacro RefreshAssociations
  DeleteRegKey HKCU "${UNINSTALL_KEY}"

  ; Kept unless the user says otherwise; a silent uninstall keeps it. Folders
  ; added to the app, and the files in them, are never touched either way.
  MessageBox MB_YESNO|MB_ICONQUESTION|MB_DEFBUTTON2 \
    "Also delete UDM's own data: your library list, settings, stored add-ons and kept versions?$\n$\nYour folders are not affected, and neither is a folder of your own that you chose for kept versions." \
    /SD IDNO IDNO keep
  RMDir /r "$APPDATA\UDM"
  RMDir /r "$LOCALAPPDATA\UDM"
keep:
SectionEnd
