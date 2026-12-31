; One script for both installers: windows.sh defines PART, and HOST or VIEWER
Unicode true
SetCompressor /SOLID lzma
!include MUI2.nsh
!include LogicLib.nsh
!include Sections.nsh
!include x64.nsh
!include FileFunc.nsh
!include StrFunc.nsh
!ifdef HOST
  ${StrLoc}
!endif
!define MUI_ICON "${ROOT}/packaging/icon.ico"
!define MUI_UNICON "${ROOT}/packaging/icon.ico"
!define NAME "Slipstream ${PART}"
!define UNINST "Software\Microsoft\Windows\CurrentVersion\Uninstall\slip-${PART}"
Name "${NAME}"
!ifdef ARM64
  !define FROM "${ROOT}/dist/arm64"
  !define USBIPD "usbipd-arm64.msi"
  OutFile "${ROOT}/dist/slip-${PART}-${VERSION}-arm64-setup.exe"
!else
  !define FROM "${ROOT}/dist"
  !define USBIPD "usbipd-x64.msi"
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
!insertmacro MUI_PAGE_COMPONENTS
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
  Call CheckUsb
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
    ; Its processes take a moment to end. Until then the file is locked, and a silent installation would keep the old one.
    StrCpy $0 0
    ${Do}
      ClearErrors
      Delete "$INSTDIR\slip-host.exe"
      ${IfNot} ${Errors}
        ${ExitDo}
      ${EndIf}
      Sleep 250
      IntOp $0 $0 + 1
    ${LoopUntil} $0 > 40
    ${If} ${FileExists} "$INSTDIR\slip-host.exe"
      Delete "$INSTDIR\slip-host.old"
      Rename "$INSTDIR\slip-host.exe" "$INSTDIR\slip-host.old"
      Delete /REBOOTOK "$INSTDIR\slip-host.old"
    ${EndIf}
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
Section "Allow on public networks" PUBLIC
  nsExec::Exec 'netsh advfirewall firewall set rule name="Slipstream host" new profile=any'
SectionEnd

Section "Virtual display" DISPLAY
  SetOutPath "$INSTDIR\display"
  File "${ROOT}/dist/display/*.*"
  SetOutPath "$INSTDIR"
  nsExec::ExecToLog '"$INSTDIR\slip-host.exe" --install-display "$INSTDIR\display"'
  Pop $0
  ${If} $0 != 0
    MessageBox MB_ICONEXCLAMATION "The virtual display was not installed. The host works without it, with the screen sizes Windows offers." /SD IDOK
  ${EndIf}
SectionEnd

; The drivers of usbip-win2, by its own installer, which stays in charge of updating and removing them. Without a check mark at
; first, because it restarts USB 3 hubs. /USB asks for it in silent installations.
Section /o "USB, microphone, and camera" USB
  IfFileExists "$PROGRAMFILES64\USBip\usbip.exe" there
  SetOutPath "$PLUGINSDIR"
  File "${ROOT}/dist/usbip/usbip-setup.exe"
  DetailPrint "Installing usbip-win2. USB devices may stop for a moment."
  ExecWait '"$PLUGINSDIR\usbip-setup.exe" /VERYSILENT /SUPPRESSMSGBOXES /NORESTART /COMPONENTS=main,client' $0
  SetOutPath "$INSTDIR"
  ${If} $0 != 0
    MessageBox MB_ICONEXCLAMATION "usbip-win2 was not installed (code $0). The host works without it, but has no USB, microphone, and camera passthrough." /SD IDOK
    Goto done
  ${EndIf}
there:
  ; The option that lets viewers attach USB devices, unless it is there already
  ${StrLoc} $0 "$Options " '--usb' ">"
  ${If} $0 == ""
    StrCpy $Options '$Options "--usb"'
  ${EndIf}
done:
SectionEnd

Section "Start with Windows" SERVICE
  nsExec::ExecToLog '"$INSTDIR\slip-host.exe" --install-service $Options'
  Pop $0
  ${If} $0 != 0
    MessageBox MB_ICONEXCLAMATION "The service was not installed. See the details for the reason." /SD IDOK
    SetErrorLevel 1
  ${EndIf}
SectionEnd
!endif

!ifdef VIEWER
; The service of usbipd-win, by its own installer, which stays in charge of updating and removing it.
Section /o "USB passthrough" USB
  ReadRegStr $0 HKLM "SOFTWARE\usbipd-win" "APPLICATIONFOLDER"
  ${If} $0 == ""
    SetOutPath "$PLUGINSDIR"
    File "${ROOT}/dist/usbip/${USBIPD}"
    DetailPrint "Installing usbipd-win"
    ExecWait '"$SYSDIR\msiexec.exe" /i "$PLUGINSDIR\${USBIPD}" /qn /norestart' $0
    SetOutPath "$INSTDIR"
    ${If} $0 == 0
    ${OrIf} $0 == 3010
      ; It lets the local network in without a password. The viewer connects from this computer only.
      nsExec::Exec 'netsh advfirewall firewall set rule name="usbipd" new enable=no'
      Pop $0
    ${Else}
      MessageBox MB_ICONEXCLAMATION "usbipd-win was not installed (code $0). The viewer works without it, but cannot share USB devices." /SD IDOK
    ${EndIf}
  ${EndIf}
SectionEnd
!endif

!insertmacro MUI_FUNCTION_DESCRIPTION_BEGIN
!ifdef VIEWER
  !insertmacro MUI_DESCRIPTION_TEXT ${USB} "Lets you use this computer's USB devices on the remote desktop. Installs the open source program usbipd-win."
!else
  !insertmacro MUI_DESCRIPTION_TEXT ${PUBLIC} "Windows treats new networks as public, including those of VMs. Clear this if the computer uses real public networks."
  !insertmacro MUI_DESCRIPTION_TEXT ${DISPLAY} "A display driver for any resolution and up to four screens. Much faster in VMs."
  !insertmacro MUI_DESCRIPTION_TEXT ${USB} "Lets this computer use the USB devices, the microphone, and the camera of the viewer. Installs the open source driver usbip-win2. USB devices here may stop for a few seconds meanwhile."
  !insertmacro MUI_DESCRIPTION_TEXT ${SERVICE} "Installs a service that shares the login screen and the desktop of whoever is logged in. Without it, the host runs only when you start it."
!endif
!insertmacro MUI_FUNCTION_DESCRIPTION_END

Function CheckUsb
  ${GetParameters} $0
  ClearErrors
  ${GetOptions} $0 "/USB" $1
  ${IfNot} ${Errors}
    !insertmacro SelectSection ${USB}
  ${EndIf}
FunctionEnd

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
