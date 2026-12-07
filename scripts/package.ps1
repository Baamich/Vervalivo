# Package with external location for Vervalivo (package\AppxManifest.xml): only the manifest and
# icons, vervalivo.exe stays in the install folder. With it Windows (Task Manager) sees the browser
# and all its WebView2 processes as one app. The installer registers it (vervalivo-setup.rs).
#
#   powershell -ExecutionPolicy Bypass -File scripts\package.ps1
#
# Makes package\Vervalivo.msix (built into the installer) and keys\package.cer (its public
# certificate: the installer adds it to TrustedPeople of the computer, one UAC prompt).
# Signed by the package key "CN=Vervalivo Package" (ECDSA P-256, code signing) in the store of this
# Windows user; the script creates it once. It is not the release key: that one has no code
# signing usage, and keeping them apart means one leaked key does not give the other's power.
# Copy of the package key: scripts\release-key.ps1 -Backup -Subject "CN=Vervalivo Package" -Out <file.pfx>
# Run again after changing package\AppxManifest.xml (raise its Version) or the icon.
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$subject = "CN=Vervalivo Package"
$kits = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin\10.*\x64\makeappx.exe" |
  Sort-Object FullName -Descending | Select-Object -First 1
if (-not $kits) { throw "Windows SDK not found (makeappx.exe)" }
$bin = Split-Path -Parent $kits.FullName

$cert = Get-ChildItem Cert:\CurrentUser\My |
  Where-Object { $_.Subject -eq $subject -and $_.HasPrivateKey } |
  Sort-Object NotBefore -Descending | Select-Object -First 1
if (-not $cert) {
  $cert = New-SelfSignedCertificate -Subject $subject -FriendlyName "Vervalivo package signing" `
    -Type CodeSigningCert -KeyAlgorithm ECDSA_nistP256 -KeyExportPolicy Exportable `
    -Provider "Microsoft Software Key Storage Provider" -CertStoreLocation Cert:\CurrentUser\My `
    -NotAfter (Get-Date).AddYears(50)
  Write-Host "package key created: $($cert.Thumbprint)"
  Write-Host "make a copy: scripts\release-key.ps1 -Backup -Subject `"$subject`" -Out <file.pfx>"
}
$cer = Join-Path $root "keys\package.cer"
[IO.File]::WriteAllBytes($cer, $cert.RawData)
Write-Host "public certificate: $cer ($($cert.Thumbprint))"

$stage = Join-Path ([IO.Path]::GetTempPath()) "vervalivo-package"
if (Test-Path $stage) { Remove-Item $stage -Recurse -Force }
$pkg = Join-Path $stage "pkg"
$assets = Join-Path $pkg "Assets"
New-Item -ItemType Directory -Force $assets | Out-Null
Copy-Item (Join-Path $root "package\AppxManifest.xml") $pkg

# icons from icons\vervalivo.ico: the biggest image, scaled to each size. The 256 px image is
# stored as PNG inside the .ico, and Icon.ToBitmap of .NET Framework cannot read that: read it here
Add-Type -AssemblyName System.Drawing
$ico = [IO.File]::ReadAllBytes((Join-Path $root "icons\vervalivo.ico"))
$best = $null
for ($i = 0; $i -lt [BitConverter]::ToUInt16($ico, 4); $i++) {
  $e = 6 + 16 * $i
  $w = if ($ico[$e] -eq 0) { 256 } else { $ico[$e] }
  if (-not $best -or $w -gt $best.W) {
    $best = @{ W = $w; Size = [BitConverter]::ToInt32($ico, $e + 8); At = [BitConverter]::ToInt32($ico, $e + 12) }
  }
}
$bytes = New-Object byte[] $best.Size
[Array]::Copy($ico, $best.At, $bytes, 0, $best.Size)
if ($bytes[0] -eq 0x89 -and $bytes[1] -eq 0x50) {
  $source = [System.Drawing.Image]::FromStream((New-Object IO.MemoryStream(, $bytes)))
} else {
  $icon = New-Object System.Drawing.Icon((Join-Path $root "icons\vervalivo.ico"), $best.W, $best.W)
  $source = $icon.ToBitmap()
  $icon.Dispose()
}
function Save-Png($name, $size) {
  $bmp = New-Object System.Drawing.Bitmap($size, $size)
  $g = [System.Drawing.Graphics]::FromImage($bmp)
  $g.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
  $g.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::HighQuality
  $g.DrawImage($source, 0, 0, $size, $size)
  $g.Dispose()
  $bmp.Save((Join-Path $assets $name), [System.Drawing.Imaging.ImageFormat]::Png)
  $bmp.Dispose()
}
Save-Png "Square44x44Logo.scale-100.png" 44
Save-Png "Square44x44Logo.scale-200.png" 88
foreach ($s in 16, 24, 32, 48, 256) {
  Save-Png "Square44x44Logo.targetsize-$s.png" $s
  # without a plate behind it, as on the taskbar and in Task Manager
  Save-Png "Square44x44Logo.targetsize-${s}_altform-unplated.png" $s
}
Save-Png "Square150x150Logo.scale-100.png" 150
Save-Png "StoreLogo.scale-100.png" 50
$source.Dispose()

# resources.pri: lets Windows pick Square44x44Logo.targetsize-32.png for "Assets\Square44x44Logo.png"
$priconfig = Join-Path $stage "priconfig.xml"
& "$bin\makepri.exe" createconfig /cf $priconfig /dq en-US /pv 10.0.0 /o | Out-Null
if ($LASTEXITCODE -ne 0) { throw "makepri createconfig" }
& "$bin\makepri.exe" new /pr $pkg /cf $priconfig /mn (Join-Path $pkg "AppxManifest.xml") /of (Join-Path $pkg "resources.pri") /o | Out-Null
if ($LASTEXITCODE -ne 0) { throw "makepri new" }

$msix = Join-Path $root "package\Vervalivo.msix"
# /nv: vervalivo.exe is not inside, it is in the external location
& "$bin\makeappx.exe" pack /o /nv /d $pkg /p $msix | Out-Null
if ($LASTEXITCODE -ne 0) { throw "makeappx pack" }
& "$bin\signtool.exe" sign /q /fd SHA256 /sha1 $cert.Thumbprint /s My $msix
if ($LASTEXITCODE -ne 0) { throw "signtool sign" }
Remove-Item $stage -Recurse -Force
Write-Host "package: $msix ($((Get-Item $msix).Length) bytes)"
