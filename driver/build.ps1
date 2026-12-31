# Builds and signs the virtual display driver. Needs Visual Studio's C++ tools and a Windows 10 SDK; Microsoft's driver
# kit is fetched as a package.
#   build.ps1 [-Out FOLDER] [-Work FOLDER]
# The certificate is made for this one build and its private key is thrown away afterward, so nothing else can ever
# be signed with what the installer asks Windows to trust.
param([string]$Out = "$PSScriptRoot\out", [string]$Work = "$env:TEMP\slip-driver")
$ErrorActionPreference = 'Stop'
$kit = '10.0.26100.6584'
New-Item -Force -ItemType Directory $Out, $Work | Out-Null
$wdk = "$Work\wdk-$kit"
if (-not (Test-Path "$wdk\c")) {
    $ProgressPreference = 'SilentlyContinue'
    Invoke-WebRequest -UseBasicParsing "https://api.nuget.org/v3-flatcontainer/microsoft.windows.wdk.x64/$kit/microsoft.windows.wdk.x64.$kit.nupkg" -OutFile "$wdk.zip"
    Expand-Archive -Force "$wdk.zip" $wdk
}
$inc = "$wdk\c\Include"; $lib = "$wdk\c\Lib"
$vs = & "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe" -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
# Visual Studio's own script for this fails where the environment is large, as on GitHub's servers.
$newest = { param($folder, $with) (Get-ChildItem -Directory $folder | Where-Object { Test-Path "$($_.FullName)\$with" } | Sort-Object { [version]$_.Name } | Select-Object -Last 1).Name }
$vc = "$vs\VC\Tools\MSVC\$(& $newest "$vs\VC\Tools\MSVC" 'bin\Hostx64\x64\cl.exe')"
$sdk = "${env:ProgramFiles(x86)}\Windows Kits\10"
$v = & $newest "$sdk\Include" 'um\d3d11.h'
$env:PATH = "$vc\bin\Hostx64\x64;$sdk\bin\$v\x64;$env:PATH"
$env:INCLUDE = "$vc\include;" + (('ucrt', 'shared', 'um', 'winrt' | ForEach-Object { "$sdk\Include\$v\$_" }) -join ';')
$env:LIB = "$vc\lib\x64;$sdk\Lib\$v\ucrt\x64;$sdk\Lib\$v\um\x64"
$cl = '/nologo', '/std:c++17', '/EHsc', '/O2', '/MT', '/W3', '/LD', '/DUNICODE', '/D_UNICODE', '/D_WIN32_WINNT=0x0A00',
    '/DUMDF_VERSION_MAJOR=2', '/DUMDF_VERSION_MINOR=25', '/DUMDF_USING_NTSTATUS', '/DWIN32_NO_STATUS_',
    '/DIDDCX_VERSION_MAJOR=1', '/DIDDCX_VERSION_MINOR=4', '/DIDDCX_MINIMUM_VERSION_REQUIRED=3',
    "/I$inc\wdf\umdf\2.25", "/I$inc\10.0.26100.0\um\iddcx\1.4", "/I$inc\10.0.26100.0\um", "/I$inc\10.0.26100.0\shared", "/I$inc\10.0.26100.0\km"
$link = '/link', '/OUT:slipdisplay.dll', "$lib\wdf\umdf\x64\2.25\WdfDriverStubUm.lib", "$lib\10.0.26100.0\um\x64\iddcx\1.4\iddcxstub.lib",
    'ntdll.lib', 'avrt.lib', 'd3d11.lib', 'dxgi.lib', 'dxguid.lib', 'OneCoreUAP.lib'
Copy-Item $PSScriptRoot\display.cpp, $PSScriptRoot\slipdisplay.inf $Work
Push-Location $Work
& cl.exe $cl display.cpp $link
Pop-Location
if ($LASTEXITCODE) { throw 'the driver did not compile' }
$pkg = "$Work\pkg"
Remove-Item -Recurse -Force $pkg -ErrorAction SilentlyContinue
New-Item -ItemType Directory $pkg | Out-Null
Copy-Item "$Work\slipdisplay.dll", "$Work\slipdisplay.inf" $pkg
# Windows only takes a changed driver if its version is higher.
$d = (Get-Date).ToUniversalTime()
# The date is the local one, because a date in the future is refused.
$ver = "$((Get-Date).ToString('MM/dd/yyyy', [cultureinfo]::InvariantCulture)),1.$($d.Year).$($d.DayOfYear).$([int][math]::Floor($d.TimeOfDay.TotalMinutes))"
(Get-Content "$pkg\slipdisplay.inf") -replace '^DriverVer.*', "DriverVer = $ver" | Set-Content "$pkg\slipdisplay.inf"
# It starts early, because Windows refuses it on a computer whose clock is behind otherwise.
$cert = New-SelfSignedCertificate -Type CodeSigningCert -Subject 'CN=Slipstream virtual display' -CertStoreLocation Cert:\CurrentUser\My -NotBefore (Get-Date).AddDays(-30) -NotAfter (Get-Date).AddYears(20) -KeyExportPolicy NonExportable
try {
    Set-AuthenticodeSignature "$pkg\slipdisplay.dll" $cert -HashAlgorithm SHA256 | Out-Null
    & "$wdk\c\bin\10.0.26100.0\x86\Inf2Cat.exe" "/driver:$pkg" /os:10_X64 /uselocaltime
    if ($LASTEXITCODE) { throw 'cannot make the catalog' }
    Set-AuthenticodeSignature "$pkg\slipdisplay.cat" $cert -HashAlgorithm SHA256 | Out-Null
    Export-Certificate -Cert $cert -FilePath "$pkg\slipdisplay.cer" | Out-Null
} finally {
    Remove-Item "Cert:\CurrentUser\My\$($cert.Thumbprint)" -DeleteKey
}
Copy-Item -Force "$pkg\*" $Out
Get-ChildItem $Out
