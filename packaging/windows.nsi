; One script for both installers: windows.sh defines PART, and HOST or VIEWER
Unicode true
SetCompressor /SOLID lzma
!include MUI2.nsh
!include LogicLib.nsh
!include x64.nsh
!define MUI_ICON "${ROOT}/packaging/icon.ico"
!define MUI_UNICON "${ROOT}/packaging/icon.ico"
!define NAME "Slipstream ${PART}"
!define UNINST "Software\Microsoft\Windows\CurrentVersion\Uninstall\slip-${PART}"
Name "${NAME}"
!ifdef ARM64
  !define FROM "${ROOT}/dist/arm64"
  OutFile "${ROOT}/dist/slip-${PART}-${VERSION}-arm64-setup.exe"
!else
  !define FROM "${ROOT}/dist"
  OutFile "${ROOT}/dist/slip-${PART}-${VERSION}-setup.exe"
!endif
InstallDir "$PROGRAMFILES64\Slipstream\${PART}"
RequestExecutionLevel admin
!ifdef HOST
  !define LICENSE "${ROOT}/LICENSE-GPL"
!else
  !define LICENSE "${ROOT}/LICENSE-MIT"
!endif
!insertmacro MUI_PAGE_LICENSE "${LICENSE}"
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
!ifdef ARM64
  ${IfNot} ${IsNativeARM64}
    MessageBox MB_ICONSTOP "This installer is for Windows on Arm."
    Abort
  ${EndIf}
!endif
  SetRegView 64
FunctionEnd
Function un.onInit
  SetRegView 64
FunctionEnd

!ifdef HOST
; The options of the service that is installed already, such as another port. An update keeps them.
Var Options
!endif

Section "Slipstream ${PART}"
  SectionIn RO
  SetShellVarContext all
  SetOutPath "$INSTDIR"
!ifdef HOST
  ReadRegStr $0 HKLM "SYSTEM\CurrentControlSet\Services\Slipstream" "ImagePath"
  StrCpy $1 '"$INSTDIR\slip-host.exe" --service '
  StrLen $2 $1
  StrCpy $3 $0 $2
  ${If} $3 == $1
    StrCpy $Options $0 "" $2
  ${EndIf}
  ; An older version may be running.
  ${If} ${FileExists} "$INSTDIR\slip-host.exe"
    nsExec::Exec '"$INSTDIR\slip-host.exe" --remove-service'
    Pop $0
  ${EndIf}
!endif
  File "${FROM}/slip-${PART}.exe"
  File /oname=LICENSE.txt "${LICENSE}"
  WriteUninstaller "$INSTDIR\uninstall.exe"
  WriteRegStr HKLM "${UNINST}" "DisplayName" "${NAME}"
  WriteRegStr HKLM "${UNINST}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKLM "${UNINST}" "DisplayIcon" "$INSTDIR\slip-${PART}.exe"
  WriteRegStr HKLM "${UNINST}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegDWORD HKLM "${UNINST}" "NoModify" 1
  WriteRegDWORD HKLM "${UNINST}" "NoRepair" 1
!ifdef VIEWER
  CreateShortcut "$SMPROGRAMS\Slipstream.lnk" "$INSTDIR\slip-viewer.exe"
  ; Links like slip://myserver open the viewer.
  WriteRegStr HKLM "Software\Classes\slip" "" "URL:Slipstream"
  WriteRegStr HKLM "Software\Classes\slip" "URL Protocol" ""
  WriteRegStr HKLM "Software\Classes\slip\shell\open\command" "" '"$INSTDIR\slip-viewer.exe" "%1"'
  ; So do connection files.
  WriteRegStr HKLM "Software\Classes\.slipstream" "" "Slipstream.Connection"
  WriteRegStr HKLM "Software\Classes\Slipstream.Connection" "" "Slipstream connection"
  WriteRegStr HKLM "Software\Classes\Slipstream.Connection\DefaultIcon" "" "$INSTDIR\slip-viewer.exe,0"
  WriteRegStr HKLM "Software\Classes\Slipstream.Connection\shell\open\command" "" '"$INSTDIR\slip-viewer.exe" "%1"'
  ; SHCNE_ASSOCCHANGED: Explorer shows the icon at once.
  System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
!endif
!ifdef HOST
  nsExec::Exec 'netsh advfirewall firewall delete rule name="Slipstream host"'
  ; For the program rather than one port, because --port can change it.
  nsExec::Exec 'netsh advfirewall firewall add rule name="Slipstream host" dir=in action=allow protocol=UDP profile=private,domain program="$INSTDIR\slip-host.exe"'
!endif
SectionEnd

!ifdef HOST
; Windows treats new networks as public, those of VMs too. Its own Remote Desktop is reachable there as well.
Section "Reachable on public networks too"
  nsExec::Exec 'netsh advfirewall firewall set rule name="Slipstream host" new profile=any'
SectionEnd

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

Section "Service (starts with Windows, shows the login screen too)"
  nsExec::ExecToLog '"$INSTDIR\slip-host.exe" --install-service $Options'
  Pop $0
  ${If} $0 != 0
    MessageBox MB_ICONEXCLAMATION "The service was not installed. See the details for the reason." /SD IDOK
    SetErrorLevel 1
  ${EndIf}
SectionEnd
!endif

Section "Uninstall"
  SetShellVarContext all
!ifdef HOST
  nsExec::Exec '"$INSTDIR\slip-host.exe" --remove-service'
  nsExec::Exec '"$INSTDIR\slip-host.exe" --remove-display'
  nsExec::Exec 'netsh advfirewall firewall delete rule name="Slipstream host"'
  RMDir /r "$INSTDIR\display"
!endif
!ifdef VIEWER
  Delete "$SMPROGRAMS\Slipstream.lnk"
  DeleteRegKey HKLM "Software\Classes\slip"
  DeleteRegKey HKLM "Software\Classes\Slipstream.Connection"
  ReadRegStr $0 HKLM "Software\Classes\.slipstream" ""
  ${If} $0 == "Slipstream.Connection"
    DeleteRegKey HKLM "Software\Classes\.slipstream"
  ${EndIf}
  System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
!endif
  Delete "$INSTDIR\slip-${PART}.exe"
  Delete "$INSTDIR\LICENSE.txt"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  DeleteRegKey HKLM "${UNINST}"
SectionEnd
