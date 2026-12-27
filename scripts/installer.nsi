; Installs Inkeeper for the current user, without the rights of an administrator.
; Built by scripts\build.ps1, which gives VERSION, FROM (the folder with the programs) and OUT.
Unicode true
!include "MUI2.nsh"

!define ENTRY "Software\Microsoft\Windows\CurrentVersion\Uninstall\Inkeeper"

Name "Inkeeper"
OutFile "${OUT}"
InstallDir "$LOCALAPPDATA\Programs\Inkeeper"
InstallDirRegKey HKCU "${ENTRY}" "InstallLocation"
RequestExecutionLevel user
SetCompressor /SOLID lzma
ManifestDPIAware true

VIProductVersion "${VERSION}.0"
VIAddVersionKey "ProductName" "Inkeeper"
VIAddVersionKey "FileDescription" "Inkeeper Setup"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "LegalCopyright" "MIT license"

!define MUI_ICON "..\crates\inkeeper\inkeeper.ico"
!define MUI_UNICON "..\crates\inkeeper\inkeeper.ico"
!define MUI_FINISHPAGE_RUN "$INSTDIR\inkeeper.exe"
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"
!insertmacro MUI_LANGUAGE "Polish"

LangString RUNNING ${LANG_ENGLISH} "Inkeeper is still running, or an agent is using it. Close both and try again."
LangString RUNNING ${LANG_POLISH} "Inkeeper jest uruchomiony albo używa go agent. Zamknij jedno i drugie i spróbuj ponownie."

; Windows does not overwrite a running program, but lets it be renamed. So an update works while
; the window or an agent is open; they use the new version from their next start on.
!macro MakeRoom NAME
    ClearErrors
    Delete "$INSTDIR\${NAME}"
    ${If} ${Errors}
        System::Call "kernel32::GetTickCount()i.r0"
        Rename "$INSTDIR\${NAME}" "$INSTDIR\${NAME}.$0.old"
    ${EndIf}
!macroend

!macro Remove NAME
    ${Do}
        ClearErrors
        Delete "$INSTDIR\${NAME}"
        ${IfNot} ${Errors}
            ${ExitDo}
        ${EndIf}
        MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "$(RUNNING)" /SD IDCANCEL IDRETRY +2
        Abort
    ${Loop}
!macroend

Section
    SetOutPath "$INSTDIR"
    ; Left behind by earlier updates.
    Delete "$INSTDIR\*.old"
    !insertmacro MakeRoom "inkeeper.exe"
    !insertmacro MakeRoom "inkeeper-mcp.exe"
    File "${FROM}\inkeeper.exe"
    File "${FROM}\inkeeper-mcp.exe"
    File "..\LICENSE"
    WriteUninstaller "$INSTDIR\uninstall.exe"
    CreateShortcut "$SMPROGRAMS\Inkeeper.lnk" "$INSTDIR\inkeeper.exe"

    WriteRegStr HKCU "${ENTRY}" "DisplayName" "Inkeeper"
    WriteRegStr HKCU "${ENTRY}" "DisplayVersion" "${VERSION}"
    WriteRegStr HKCU "${ENTRY}" "Publisher" "Inkeeper"
    WriteRegStr HKCU "${ENTRY}" "DisplayIcon" "$INSTDIR\inkeeper.exe"
    WriteRegStr HKCU "${ENTRY}" "InstallLocation" "$INSTDIR"
    WriteRegStr HKCU "${ENTRY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
    WriteRegStr HKCU "${ENTRY}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
    WriteRegDWORD HKCU "${ENTRY}" "NoModify" 1
    WriteRegDWORD HKCU "${ENTRY}" "NoRepair" 1
    SectionGetSize 0 $0
    WriteRegDWORD HKCU "${ENTRY}" "EstimatedSize" $0
SectionEnd

; Servers and settings in %USERPROFILE%\.inkeeper stay for the next installation.
Section "Uninstall"
    ; An agent may still use the version from before the last update.
    !insertmacro Remove "*.old"
    !insertmacro Remove "inkeeper-mcp.exe"
    !insertmacro Remove "inkeeper.exe"
    Delete "$INSTDIR\LICENSE"
    Delete "$INSTDIR\uninstall.exe"
    ; Only when it is empty: the user may have chosen a folder with other things in it.
    RMDir "$INSTDIR"
    Delete "$SMPROGRAMS\Inkeeper.lnk"
    DeleteRegKey HKCU "${ENTRY}"
SectionEnd
