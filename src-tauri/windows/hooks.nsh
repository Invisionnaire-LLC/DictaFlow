; Tauri's "Delete the application data" box only deletes the web view's folder. This also deletes
; what DictaFlow itself keeps: settings, history, recordings, log and speech model.
!macro NSIS_HOOK_POSTUNINSTALL
  ${If} $DeleteAppDataCheckboxState = 1
  ${AndIf} $UpdateMode <> 1
    SetShellVarContext current
    RMDir /r "$LOCALAPPDATA\DictaFlow" ; app_dir() in src/fs_util.rs
  ${EndIf}
!macroend
