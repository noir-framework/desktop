; Hooks of Tauri's NSIS installer (tauri.conf.json: bundle.windows.nsis.installerHooks), shared by every noirapi
; desktop app; build/scripts/build.sh copies it to the app's build/windows/ and points Tauri at it.
;
; 1. Microsoft Edge WebView2 (NOIRAPI_WEBVIEW2): the window needs it. The installer looks for it in the registry and,
;    when it is missing, downloads Microsoft's setup (the Evergreen Bootstrapper) and runs it, for this user only, so
;    no admin rights are needed. Every install and update does this check; with WebView2 there it is one registry read.
;    build.sh sets Tauri's own WebView2 step to "skip" (webviewInstallMode), because that step:
;    - downloads with the NSISdl plugin, which on a Linux build host is Debian's: plain sockets, no HTTPS, while
;      Microsoft's link is https; Windows' own downloader (urlmon, through the System plugin) handles HTTPS;
;    - takes a version of 0.0.0.0 for installed: it is what the registry keeps after WebView2 was removed.
;    If WebView2 cannot be installed (no internet), the person may retry, or cancel the installation.
;
; 2. Old files (NOIRAPI_REMOVE_OLD_FILES): the installer copies its own files but never removes those an older version
;    left in the install folder, e.g. php\ DLLs the new PHP no longer has. So php\ is moved away before the new files
;    are copied (5.), and removed on uninstall. Only where this app is already installed (its exe, MAINBINARYNAME, is there): a folder
;    chosen for a first install may hold someone else's php\. The app's data is elsewhere (%LOCALAPPDATA%\<identifier>)
;    and is never touched. php8ts.dll next to the exe (an earlier layout) is removed too: the shell refuses a DLL in the
;    install folder that is not part of its build (noirapi.dll, the shell's own, is; the installer replaces it).
;
; 3. Long paths in the app data (NOIRAPI_REMOVE_APP_DATA): OPcache's file cache (temp\opcache) names its files after the
;    full path of each script inside app.phar, so they run past Windows' 260 characters. Tauri's uninstaller removes
;    the app data (when "delete the application data" is ticked) with RmDir /r, which stops at that limit and leaves
;    the tree behind. So after it, the folder is removed again with rd and the \\?\ prefix, which has no such limit.
;
; 4. A remembered install folder in the temp folder (NOIRAPI_INSTALL_DIR): Tauri's installer installs where the last
;    install of the same productName went (the registry, HKCU\Software\<publisher>\<productName>), unless /D= says
;    otherwise. A scripted test install with /D=%TEMP%\... left that behind, and the next plain install (silent, too)
;    went into the temp folder, where cleaning tools delete it. So when the folder is the remembered one, lies in the
;    temp folder and no /D= was given, it is the per-user default again (%LOCALAPPDATA%\<productName>). A /D= under the
;    temp folder, or one picked on the directory page that differs from the remembered one, is kept.
;
; 5. An install that breaks off (NOIRAPI_KEEP_OLD, NoirapiPutBack): the files an update replaces (the exe, noirapi.dll,
;    app.phar, php\) are first moved to "<install folder>.old", next to it. One that cannot be moved (another program
;    holds it) stops the installation before anything new is there; a disk that fills up stops it halfway. Either way
;    they are moved back, and an update the app started (/UPDATE) starts the old version again. After a good install the
;    folder is deleted. Only a PC that is switched off in the middle keeps mixed files: the installer, run again, mends
;    that. Skipping a file ("Ignore" in the installer's own question) is off: the app would refuse to start.
;
; An app with installer hooks of its own copies this file and adds to it: Tauri takes one hooks file.

!include LogicLib.nsh
AllowSkipFiles off

; "1" while the old files are in "$INSTDIR.old"; the exe's file name (Tauri defines it after this file)
Var NoirapiKept
Var NoirapiExe

; WebView2's id in the registry (Microsoft's, the same everywhere); a test may define another one first
!ifndef NOIRAPI_WEBVIEW2_GUID
  !define NOIRAPI_WEBVIEW2_GUID "{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}"
!endif
!define NOIRAPI_WEBVIEW2_SETUP "https://go.microsoft.com/fwlink/p/?LinkId=2124703"

; WebView2's version into $R0 ("" when it is not installed): for all users (64-bit Windows keeps it under WOW6432Node),
; else for this user. 0.0.0.0 is what an uninstall leaves behind.
!macro NOIRAPI_WEBVIEW2_VERSION
  ReadRegStr $R0 HKLM "SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\${NOIRAPI_WEBVIEW2_GUID}" "pv"
  ${If} $R0 == ""
  ${OrIf} $R0 == "0.0.0.0"
    ReadRegStr $R0 HKLM "SOFTWARE\Microsoft\EdgeUpdate\Clients\${NOIRAPI_WEBVIEW2_GUID}" "pv"
  ${EndIf}
  ${If} $R0 == ""
  ${OrIf} $R0 == "0.0.0.0"
    ReadRegStr $R0 HKCU "SOFTWARE\Microsoft\EdgeUpdate\Clients\${NOIRAPI_WEBVIEW2_GUID}" "pv"
  ${EndIf}
  ${If} $R0 == "0.0.0.0"
    StrCpy $R0 ""
  ${EndIf}
!macroend

!macro NOIRAPI_WEBVIEW2
  Push $0
  Push $1
  Push $R0
  !insertmacro NOIRAPI_WEBVIEW2_VERSION
  ${If} $R0 == ""
    noirapi_webview2_retry:
    DetailPrint "Downloading Microsoft Edge WebView2..."
    ; into the installer's own folder (a random name, only for this run), not $TEMP under a name every program knows:
    ; another one could put its own exe there between the download and the start
    InitPluginsDir
    ; Windows' own downloader: HTTPS and the PC's proxy settings; "0" = downloaded
    System::Call 'urlmon::URLDownloadToFileW(p 0, w "${NOIRAPI_WEBVIEW2_SETUP}", w "$PLUGINSDIR\MicrosoftEdgeWebview2Setup.exe", i 0, p 0) i .r0'
    ${If} $0 == "0"
      DetailPrint "Installing Microsoft Edge WebView2..."
      ExecWait '"$PLUGINSDIR\MicrosoftEdgeWebview2Setup.exe" /silent /install' $1
      Delete "$PLUGINSDIR\MicrosoftEdgeWebview2Setup.exe"
      DetailPrint "Microsoft Edge WebView2 setup finished: $1"
    ${Else}
      DetailPrint "Microsoft Edge WebView2 could not be downloaded: $0"
    ${EndIf}
    ; installed is what the registry says now, whatever the setup's exit code
    !insertmacro NOIRAPI_WEBVIEW2_VERSION
    ${If} $R0 == ""
      MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "${PRODUCTNAME} needs Microsoft Edge WebView2, and it could not be installed.$\r$\n$\r$\nCheck the internet connection, then choose Retry. Cancel stops the installation." /SD IDCANCEL IDRETRY noirapi_webview2_retry
      Abort "Microsoft Edge WebView2 could not be installed."
    ${EndIf}
  ${EndIf}
  DetailPrint "Microsoft Edge WebView2 $R0"
  Pop $R0
  Pop $1
  Pop $0
!macroend

!macro NOIRAPI_REMOVE_OLD_FILES
  ${If} $INSTDIR != ""
  ${AndIf} ${FileExists} "$INSTDIR\${MAINBINARYNAME}.exe"
    ; Tauri runs this hook before its own check: ask to close a running app first (it holds noirapi.dll and php\)
    !insertmacro CheckIfAppIsRunning "$INSTDIR\${MAINBINARYNAME}.exe" "${PRODUCTNAME}"
    RMDir /r "$INSTDIR\php"
    Delete "$INSTDIR\php8ts.dll"
  ${EndIf}
!macroend

!macro NOIRAPI_PUT_BACK_ONE name exists
  ${If} ${FileExists} "$INSTDIR.old\${exists}"
    RMDir /r "$INSTDIR\${name}"
    Delete "$INSTDIR\${name}"
    Rename "$INSTDIR.old\${name}" "$INSTDIR\${name}"
  ${EndIf}
!macroend

; The old version again, after an install that broke off. May be called twice.
Function NoirapiPutBack
  ${If} $NoirapiKept == "1"
    !insertmacro NOIRAPI_PUT_BACK_ONE "php" "php\*.*"
    !insertmacro NOIRAPI_PUT_BACK_ONE "app.phar" "app.phar"
    !insertmacro NOIRAPI_PUT_BACK_ONE "noirapi.dll" "noirapi.dll"
    !insertmacro NOIRAPI_PUT_BACK_ONE "$NoirapiExe" "$NoirapiExe"
    RMDir "$INSTDIR.old"
    StrCpy $NoirapiKept "back"
  ${EndIf}
FunctionEnd

Function .onInstFailed
  Call NoirapiPutBack
  ; an update the app asked for closed it: it comes back as it was
  ${If} $NoirapiKept == "back"
    ${GetParameters} $0
    ClearErrors
    ${GetOptions} $0 "/UPDATE" $1
    ${IfNot} ${Errors}
      Exec '"$INSTDIR\$NoirapiExe"'
    ${EndIf}
  ${EndIf}
FunctionEnd

; What an earlier install left in "$INSTDIR.old": only the names this file puts there
!macro NOIRAPI_DROP_KEPT
  RMDir /r "$INSTDIR.old\php"
  Delete "$INSTDIR.old\app.phar"
  Delete "$INSTDIR.old\noirapi.dll"
  Delete "$INSTDIR.old\${MAINBINARYNAME}.exe"
  RMDir "$INSTDIR.old"
!macroend

!macro NOIRAPI_KEEP_ONE name exists
  ${If} ${FileExists} "$INSTDIR\${exists}"
    StrCpy $0 0
    ${Do}
      ClearErrors
      Rename "$INSTDIR\${name}" "$INSTDIR.old\${name}"
      ${IfNot} ${Errors}
        ${ExitDo}
      ${EndIf}
      ; the app has just ended, or a virus scanner reads the file: up to 5 s
      IntOp $0 $0 + 1
      ${If} $0 >= 10
        Call NoirapiPutBack
        DetailPrint "$INSTDIR\${name} is in use."
        MessageBox MB_OK|MB_ICONEXCLAMATION "${PRODUCTNAME} was not installed: another program uses $INSTDIR\${name}.$\r$\n$\r$\nNothing was changed. Close that program and try again." /SD IDOK
        Abort "$INSTDIR\${name} is in use."
      ${EndIf}
      Sleep 500
    ${Loop}
  ${EndIf}
!macroend

; The files of the installed version out of the way, to be put back if the install breaks off
!macro NOIRAPI_KEEP_OLD
  StrCpy $NoirapiExe "${MAINBINARYNAME}.exe"
  ${If} $INSTDIR != ""
  ${AndIf} ${FileExists} "$INSTDIR\${MAINBINARYNAME}.exe"
    ; Tauri runs this hook before its own check: ask to close a running app first (it holds noirapi.dll and php\)
    !insertmacro CheckIfAppIsRunning "$INSTDIR\${MAINBINARYNAME}.exe" "${PRODUCTNAME}"
    Push $0
    !insertmacro NOIRAPI_DROP_KEPT
    CreateDirectory "$INSTDIR.old"
    StrCpy $NoirapiKept "1"
    !insertmacro NOIRAPI_KEEP_ONE "${MAINBINARYNAME}.exe" "${MAINBINARYNAME}.exe"
    !insertmacro NOIRAPI_KEEP_ONE "noirapi.dll" "noirapi.dll"
    !insertmacro NOIRAPI_KEEP_ONE "app.phar" "app.phar"
    !insertmacro NOIRAPI_KEEP_ONE "php" "php\*.*"
    Delete "$INSTDIR\php8ts.dll"
    Pop $0
  ${EndIf}
!macroend

; Runs at the start of the Install section (after Tauri's SetOutPath $INSTDIR, before any file is copied).
!macro NOIRAPI_INSTALL_DIR
  !if "${INSTALLMODE}" == "currentUser"
  Push $0
  Push $1
  Push $2
  ; /D= is the caller's choice. NSIS cuts it from $CMDLINE, so read the process's own command line.
  System::Call 'kernel32::GetCommandLineW() w .r0'
  ClearErrors
  ${GetOptionsS} $0 "/D=" $1
  ${If} ${Errors}
    ReadRegStr $2 SHCTX "${MANUPRODUCTKEY}" ""
    ${If} $2 != ""
    ${AndIf} $2 == $INSTDIR
      ; the temp folder by its long name ($TEMP may be an 8.3 one), then: is $INSTDIR inside it?
      System::Call 'kernel32::GetLongPathNameW(w "$TEMP", w .r1, i ${NSIS_MAX_STRLEN}) i .r0'
      ${If} $0 = 0
        StrCpy $1 $TEMP
      ${EndIf}
      StrLen $0 $1
      StrCpy $2 $INSTDIR $0
      ${If} $2 == $1 ; StrCmp: case-insensitive, as Windows paths are
        StrCpy $2 $INSTDIR 1 $0
        ${If} $2 == "\"
        ${OrIf} $2 == ""
          DetailPrint "The last install folder was in the temp folder ($INSTDIR): installing in $LOCALAPPDATA\${PRODUCTNAME}"
          StrCpy $2 $INSTDIR
          StrCpy $INSTDIR "$LOCALAPPDATA\${PRODUCTNAME}"
          SetOutPath $INSTDIR
          RMDir $2 ; only if empty: Tauri's SetOutPath made it (and it could not go while it was the output folder)
        ${EndIf}
      ${EndIf}
    ${EndIf}
  ${EndIf}
  Pop $2
  Pop $1
  Pop $0
  !endif
!macroend

!macro NSIS_HOOK_PREINSTALL
  !insertmacro NOIRAPI_INSTALL_DIR
  !insertmacro NOIRAPI_WEBVIEW2
  !insertmacro NOIRAPI_KEEP_OLD
!macroend

!macro NSIS_HOOK_POSTINSTALL
  ${If} $NoirapiKept == "1"
    StrCpy $NoirapiKept ""
    !insertmacro NOIRAPI_DROP_KEPT
  ${EndIf}
!macroend

; After Tauri's own removal of the app data, on the same condition (the box ticked, not an update): what RmDir /r
; could not reach (paths over 260 characters) goes with rd and the \\?\ prefix.
!macro NOIRAPI_REMOVE_APP_DATA
  ${If} $DeleteAppDataCheckboxState = 1
  ${AndIf} $UpdateMode <> 1
  ${AndIf} ${FileExists} "$LOCALAPPDATA\${BUNDLEID}\*.*"
    nsExec::Exec '"$SYSDIR\cmd.exe" /c rd /s /q "\\?\$LOCALAPPDATA\${BUNDLEID}"'
    Pop $0
  ${EndIf}
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  !insertmacro NOIRAPI_REMOVE_OLD_FILES
  !insertmacro NOIRAPI_DROP_KEPT
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  !insertmacro NOIRAPI_REMOVE_APP_DATA
!macroend
