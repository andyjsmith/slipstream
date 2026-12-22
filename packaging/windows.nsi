; One script for both installers: windows.sh defines PART, and HOST or VIEWER
Unicode true
SetCompressor /SOLID lzma
!include MUI2.nsh
!include LogicLib.nsh
!include x64.nsh
!define NAME "Slipstream ${PART}"
!define UNINST "Software\Microsoft\Windows\CurrentVersion\Uninstall\slip-${PART}"
Name "${NAME}"
OutFile "${ROOT}/dist/slip-${PART}-${VERSION}-setup.exe"
InstallDir "$PROGRAMFILES64\Slipstream\${PART}"
RequestExecutionLevel admin
!insertmacro MUI_PAGE_LICENSE "${ROOT}/LICENSE"
!ifdef HOST
  !insertmacro MUI_PAGE_COMPONENTS
!endif
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

Function .onInit
  ${IfNot} ${RunningX64}
    MessageBox MB_ICONSTOP "Slipstream needs 64-bit Windows."
    Abort
  ${EndIf}
  SetRegView 64
FunctionEnd
Function un.onInit
  SetRegView 64
FunctionEnd

Section "Slipstream ${PART}"
  SectionIn RO
  SetShellVarContext all
  SetOutPath "$INSTDIR"
  File "${ROOT}/dist/slip-${PART}.exe"
  File /oname=LICENSE.txt "${ROOT}/LICENSE"
  WriteUninstaller "$INSTDIR\uninstall.exe"
  WriteRegStr HKLM "${UNINST}" "DisplayName" "${NAME}"
  WriteRegStr HKLM "${UNINST}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKLM "${UNINST}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegDWORD HKLM "${UNINST}" "NoModify" 1
  WriteRegDWORD HKLM "${UNINST}" "NoRepair" 1
!ifdef HOST
  ; Only on private and work networks.
  nsExec::Exec 'netsh advfirewall firewall delete rule name="Slipstream host"'
  nsExec::Exec 'netsh advfirewall firewall add rule name="Slipstream host" dir=in action=allow protocol=UDP localport=47800 profile=private,domain program="$INSTDIR\slip-host.exe"'
  CreateShortcut "$SMPROGRAMS\Slipstream host.lnk" "$INSTDIR\slip-host.exe"
!endif
SectionEnd

!ifdef HOST
Section "Virtual display (any screen size, much faster in VMs)"
  SetOutPath "$INSTDIR\display"
  File "${ROOT}/dist/display/*.*"
  SetOutPath "$INSTDIR"
  nsExec::ExecToLog '"$INSTDIR\slip-host.exe" --install-display "$INSTDIR\display"'
  Pop $0
  ${If} $0 != 0
    MessageBox MB_ICONEXCLAMATION "The virtual display was not installed. The host works without it, with the screen sizes Windows offers." /SD IDOK
  ${EndIf}
SectionEnd
!endif

Section "Uninstall"
  SetShellVarContext all
!ifdef HOST
  nsExec::Exec '"$INSTDIR\slip-host.exe" --remove-display'
  nsExec::Exec 'netsh advfirewall firewall delete rule name="Slipstream host"'
  Delete "$SMPROGRAMS\Slipstream host.lnk"
  RMDir /r "$INSTDIR\display"
!endif
  Delete "$INSTDIR\slip-${PART}.exe"
  Delete "$INSTDIR\LICENSE.txt"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  DeleteRegKey HKLM "${UNINST}"
SectionEnd
