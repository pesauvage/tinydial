; Tinydial's additions to Tauri's NSIS installer (SPEC §8, Windows).
;
; Tauri's uninstaller already removes the « launch at login » entry
; (HKCU\Software\Microsoft\Windows\CurrentVersion\Run\Tinydial). Like
; « Réinitialiser et quitter », Tinydial's uninstaller also always removes
; its data folder, %APPDATA%\Tinydial (config.toml, token.json, logs):
; decided on 30/11/2026. Not when the uninstaller runs for an update
; (/UPDATE), which keeps the settings.

!macro NSIS_HOOK_POSTUNINSTALL
  ${If} $UpdateMode <> 1
    SetShellVarContext current
    RmDir /r "$APPDATA\Tinydial"
  ${EndIf}
!macroend
