Unicode true
RequestExecutionLevel user
ManifestDPIAware true
SetCompressor /SOLID lzma
!include "MUI2.nsh"
!include "x64.nsh"
!include "LogicLib.nsh"
!define VERSION "1.6.0-beta.12"
!define APP "$LOCALAPPDATA\Programs\Veyra"
!define KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\Veyra"
Name "Veyra"
OutFile "veyra-1.6.0-beta.12-windows-x64-setup.exe"
InstallDir "${APP}"
BrandingText "Veyra by maltronic.dev"
VIProductVersion "1.6.0.12"
VIAddVersionKey "ProductName" "Veyra"
VIAddVersionKey "CompanyName" "maltronic.dev"
VIAddVersionKey "FileDescription" "Veyra Setup"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "LegalCopyright" "maltronic.dev"
!define MUI_ICON "veyra.ico"
!define MUI_UNICON "veyra.ico"
!define MUI_ABORTWARNING
!define MUI_WELCOMEPAGE_TEXT "$(Welcome)"
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_INSTFILES
!define MUI_FINISHPAGE_RUN "$INSTDIR\Veyra.exe"
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_UNPAGE_FINISH
!insertmacro MUI_LANGUAGE "English"
!insertmacro MUI_LANGUAGE "Russian"
LangString Welcome ${LANG_ENGLISH} "Install Veyra for your Windows account. Open it from the Start menu.$\r$\n$\r$\nIf Veyra is running, quit it from the tray first. Your keys and backups are kept separately."
LangString Welcome ${LANG_RUSSIAN} "Veyra установится для вашей учётной записи и появится в меню «Пуск».$\r$\n$\r$\nЕсли Veyra запущена, выйдите из неё через трей. Ключи и резервные копии хранятся отдельно."
LangString Busy ${LANG_ENGLISH} "Quit Veyra from the tray and wait for backups to finish. Check write access and retry."
LangString Busy ${LANG_RUSSIAN} "Выйдите из Veyra через трей и дождитесь завершения копирования. Проверьте права на запись и повторите попытку."
LangString Migration ${LANG_ENGLISH} "Veyra was installed but Windows could not update the existing task. Veyra will retry at startup."
LangString Migration ${LANG_RUSSIAN} "Veyra установлена, но Windows не удалось обновить задачу. Veyra повторит попытку при запуске."
LangString Task ${LANG_ENGLISH} "Could not safely remove the scheduled task. Disable scheduling in Veyra and try again."
LangString Task ${LANG_RUSSIAN} "Не удалось безопасно удалить задачу. Отключите расписание в Veyra и повторите попытку."
LangString Conflict ${LANG_ENGLISH} "The destination already contains a different installation. Move it first."
LangString Conflict ${LANG_RUSSIAN} "В папке уже есть другая установка. Сначала переместите её."

!macro StopWith text
  MessageBox MB_OK|MB_ICONSTOP "$(${text})" /SD IDOK
  SetErrorLevel 1
  Abort
!macroend

!macro CheckIdle
  IfFileExists "$INSTDIR\Veyra.exe" 0 idle
  System::Call 'kernel32::CreateFileW(w "$INSTDIR\Veyra.exe", i 0xC0000000, i 0, p 0, i 3, i 0, p 0) p.r0'
  ${If} $0 == -1
    !insertmacro StopWith Busy
  ${EndIf}
  System::Call 'kernel32::CloseHandle(p r0)'
  idle:
!macroend

Function .onInit
  ${IfNot} ${RunningX64}
    MessageBox MB_OK "Windows x64 required." /SD IDOK
    Abort
  ${EndIf}
FunctionEnd

Section
  SetShellVarContext current
  SetRegView 64
  StrCpy $INSTDIR "${APP}"
  ReadRegStr $0 HKCU "${KEY}" "InstallLocation"
  ${If} $0 != "$INSTDIR"
    ${If} ${FileExists} "$INSTDIR\Veyra.exe"
    ${OrIf} ${FileExists} "$INSTDIR\Uninstall.exe"
    ${OrIf} ${FileExists} "$SMPROGRAMS\Veyra.lnk"
      !insertmacro StopWith Conflict
    ${EndIf}
  ${EndIf}
  !insertmacro CheckIdle
  SetOutPath "$INSTDIR"
  InitPluginsDir
  File /oname=$PLUGINSDIR\Veyra.exe "Veyra.exe"
  ClearErrors
  System::Call 'kernel32::MoveFileExW(w "$PLUGINSDIR\Veyra.exe", w "$INSTDIR\Veyra.exe", i 11) i.r0'
  ${If} $0 == 0
    !insertmacro StopWith Busy
  ${EndIf}
  WriteUninstaller "$INSTDIR\Uninstall.exe"
  CreateShortcut "$SMPROGRAMS\Veyra.lnk" "$INSTDIR\Veyra.exe" "" "$INSTDIR\Uninstall.exe" 0
  WriteRegStr HKCU "${KEY}" "DisplayName" "Veyra"
  WriteRegStr HKCU "${KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${KEY}" "Publisher" "maltronic.dev"
  WriteRegStr HKCU "${KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${KEY}" "DisplayIcon" "$INSTDIR\Uninstall.exe,0"
  WriteRegStr HKCU "${KEY}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegStr HKCU "${KEY}" "QuietUninstallString" '"$INSTDIR\Uninstall.exe" /S'
  WriteRegDWORD HKCU "${KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${KEY}" "NoRepair" 1
  ${If} ${Errors}
    !insertmacro StopWith Busy
  ${EndIf}
  ClearErrors
  ExecWait '"$INSTDIR\Veyra.exe" --migrate-schedule' $0
  ${If} ${Errors}
  ${OrIf} $0 != 0
    !insertmacro StopWith Migration
  ${EndIf}
SectionEnd

Section "Uninstall"
  SetShellVarContext current
  SetRegView 64
  StrCpy $INSTDIR "${APP}"
  ReadRegStr $0 HKCU "${KEY}" "InstallLocation"
  ${If} $0 != "$INSTDIR"
    !insertmacro StopWith Conflict
  ${EndIf}
  !insertmacro CheckIdle
  StrCpy $1 "$LOCALAPPDATA\Veyra\.config\statusnik-backup"
  ${If} ${FileExists} "$1\task-id"
    ; Only remove the exact per-user action registered by this executable.
    nsExec::ExecToStack /TIMEOUT=30000 `"$SYSDIR\WindowsPowerShell\v1.0\powershell.exe" -NoLogo -NoProfile -NonInteractive -Command "$$ErrorActionPreference='Stop'; $$b=Join-Path ([Environment]::GetFolderPath('LocalApplicationData')) 'Veyra\.config\statusnik-backup'; $$id=[IO.File]::ReadAllText((Join-Path $$b 'task-id')); if ($$id -cnotmatch '\A\.tmp[a-zA-Z0-9]{24}\z'){exit 1}; $$n='Veyra-'+$$id.Substring(4); $$exe=Join-Path ([Environment]::GetFolderPath('LocalApplicationData')) 'Programs\Veyra\Veyra.exe'; $$s=New-Object -ComObject Schedule.Service; $$s.Connect(); $$f=$$s.GetFolder('\'); foreach ($$t in $$f.GetTasks(1)){if ($$t.Name -eq $$n){$$a=$$t.Definition.Actions.Item(1); if ($$a.Path -ne $$exe -or $$a.Arguments -ne '--background'){exit 0}; $$f.DeleteTask($$n,0)}}; $$p=Join-Path $$b 'enabled'; if ((Test-Path -LiteralPath $$p) -and [IO.File]::ReadAllText($$p) -eq ([char]34+$$exe+[char]34+' --background')){[IO.File]::Delete($$p)}"`
    Pop $0
    Pop $2
    ${If} $0 != 0
      !insertmacro StopWith Task
    ${EndIf}
  ${EndIf}
  ClearErrors
  Delete "$INSTDIR\Veyra.exe"
  Delete "$INSTDIR\Veyra.exe.veyra-previous"
  Delete "$SMPROGRAMS\Veyra.lnk"
  ${If} ${Errors}
    !insertmacro StopWith Busy
  ${EndIf}
  ReadRegStr $0 HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "Veyra"
  ${If} $0 == '"$INSTDIR\Veyra.exe" --tray'
    DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "Veyra"
  ${EndIf}
  DeleteRegKey HKCU "${KEY}"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"
SectionEnd
