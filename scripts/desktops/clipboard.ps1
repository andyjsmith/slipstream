# At the screen of the Windows machine: clipboard.ps1 text|image|files|get|animation
param($what)
Add-Type -AssemblyName System.Windows.Forms,System.Drawing
$out = "C:\bench\out.txt"; $sum = { param($p) (Get-FileHash -Algorithm MD5 -LiteralPath $p).Hash.ToLower() }
switch ($what) {
  "text" { Set-Clipboard "from Windows $([char]0xfc)" }
  "image" {
    $b = New-Object Drawing.Bitmap 1600, 900; $g = [Drawing.Graphics]::FromImage($b); $g.Clear([Drawing.Color]::FromArgb(255, 10, 200, 30))
    $g.FillRectangle([Drawing.Brushes]::Red, 0, 0, 100, 50); [Windows.Forms.Clipboard]::SetDataObject($b, $true)
  }
  "files" { Set-Clipboard -LiteralPath "C:\bench\c\a b.txt", "C:\bench\c\dir"; "C:\bench\c\a b.txt", "C:\bench\c\dir\big" | % { & $sum $_ } | Set-Content $out }
  "get" {
    $r = @("text: " + (Get-Clipboard -Raw)); $c = { param($p) "$($p.R),$($p.G),$($p.B)" }
    if ([Windows.Forms.Clipboard]::ContainsImage()) { $i = [Windows.Forms.Clipboard]::GetImage(); $r += "image: $($i.Width)x$($i.Height) $(& $c $i.GetPixel(5, 5)) $(& $c $i.GetPixel($i.Width - 5, $i.Height - 5))" }
    foreach ($f in [Windows.Forms.Clipboard]::GetFileDropList()) { Get-ChildItem -LiteralPath $f -Recurse -File | % { $r += "file: " + (& $sum $_.FullName) } }
    $r | Set-Content -Encoding utf8 $out
  }
  "animation" { Start-Process msedge "--user-data-dir=C:\bench\edge --no-first-run --kiosk file:///C:/bench/animation.html --edge-kiosk-type=fullscreen"; Start-Sleep 12 }
}
