; Hooks of Tauri's NSIS installer (tauri.conf.json: bundle.windows.nsis.installerHooks), shared by every noirapi
; desktop app; build/scripts/build.sh copies it to the app's build/windows/.
;
; The installer copies its own files but never removes those an older version left in the install folder, e.g. php\
; DLLs the new PHP no longer has. So php\ is cleared before the new files are copied, and on uninstall. Only where
; this app is already installed (its exe, MAINBINARYNAME, is there): a folder chosen for a first install may hold
; someone else's php\. The app's data is elsewhere (%LOCALAPPDATA%\<identifier>) and is never touched.
;
; Adapted from an earlier app's desktop/src-tauri/windows/hooks.nsh (2026-11-27), without its app\ and web\ folders
; (layouts of its own older versions).

!macro NOIRAPI_REMOVE_OLD_FILES
  ${If} $INSTDIR != ""
  ${AndIf} ${FileExists} "$INSTDIR\${MAINBINARYNAME}.exe"
    ; Tauri runs this hook before its own check: ask to close a running app first (its php.exe holds the DLLs)
    !insertmacro CheckIfAppIsRunning "$INSTDIR\${MAINBINARYNAME}.exe" "${PRODUCTNAME}"
    RMDir /r "$INSTDIR\php"
  ${EndIf}
!macroend

!macro NSIS_HOOK_PREINSTALL
  !insertmacro NOIRAPI_REMOVE_OLD_FILES
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  !insertmacro NOIRAPI_REMOVE_OLD_FILES
!macroend
