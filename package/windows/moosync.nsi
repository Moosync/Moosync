!include "MUI2.nsh"
!include "FileFunc.nsh"

Name "Moosync"
OutFile "MoosyncSetup.exe"
InstallDir "$PROGRAMFILES64\Moosync"
RequestExecutionLevel admin

!define MUI_ABORTWARNING

; Pages
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_LANGUAGE "English"

Section "Install"
    SetOutPath $INSTDIR

    IfFileExists "$INSTDIR\Moosync.exe" 0 +10
    StrCpy $0 0
    retry_delete_loop:
        ClearErrors
        Delete "$INSTDIR\Moosync.exe"
        IfErrors 0 +5
        IntOp $0 $0 + 1
        IntCmp $0 40 +4 0 +4
        Sleep 250
        Goto retry_delete_loop

    ; The variable ${BINARY_PATH} is passed in from Bazel
    File "/oname=Moosync.exe" "${BINARY_PATH}"
    File "/oname=moosync_webview.dll" "${WEBVIEW_DLL_PATH}"
    File "/oname=WebView2Loader.dll" "${WEBVIEW2_LOADER_DLL_PATH}"
    
    ; Create Shortcuts
    CreateDirectory "$SMPROGRAMS\Moosync"
    CreateShortcut "$SMPROGRAMS\Moosync\Moosync.lnk" "$INSTDIR\Moosync.exe"
    
    ; Write Uninstaller
    WriteUninstaller "$INSTDIR\Uninstall.exe"
SectionEnd

Section "Uninstall"
    Delete "$INSTDIR\Moosync.exe"
    Delete "$INSTDIR\moosync_webview.dll"
    Delete "$INSTDIR\WebView2Loader.dll"
    Delete "$INSTDIR\Uninstall.exe"
    Delete "$SMPROGRAMS\Moosync\Moosync.lnk"
    RMDir "$SMPROGRAMS\Moosync"
    RMDir "$INSTDIR"
SectionEnd

Function .onInstSuccess
    ${GetParameters} $R0
    ClearErrors
    ${GetOptions} $R0 "/RELAUNCH" $R1
    IfErrors skip_relaunch
    Exec '"$WINDIR\explorer.exe" "$INSTDIR\Moosync.exe"'
    skip_relaunch:
FunctionEnd