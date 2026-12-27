# Release build for a GitHub release of Baamich/Vervalivo:
#   dist\Vervalivo-<version>.exe        the browser (self-update downloads this one)
#   dist\Vervalivo-Setup-<version>.exe  installer: setup stub + the browser appended
#   and a .sha256 and a .sig (release key signature) next to each.
# Run from the project folder: powershell -ExecutionPolicy Bypass -File scripts\release.ps1
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root
$version = (Select-String -Path Cargo.toml -Pattern '^version\s*=\s*"([^"]+)"').Matches[0].Groups[1].Value
# release key (scripts\release-key.ps1): checked before the long build; its public key must be
# among those built into vervalivo.exe, or the update would be refused
$releaseKey = Get-ChildItem Cert:\CurrentUser\My |
  Where-Object { $_.Subject -eq "CN=Vervalivo Release P256" -and $_.HasPrivateKey } |
  Sort-Object NotBefore -Descending | Select-Object -First 1
if (-not $releaseKey) { throw "no release key: run scripts\release-key.ps1 (or -Restore from your copy)" }
$pubBlob = ([System.Security.Cryptography.X509Certificates.ECDsaCertificateExtensions]::GetECDsaPublicKey($releaseKey)).Key.Export([System.Security.Cryptography.CngKeyBlobFormat]::EccPublicBlob)
$pubHex = -join ($pubBlob[8..($pubBlob.Length - 1)] | ForEach-Object { $_.ToString("x2") })
if (@(Get-Content (Join-Path $root "keys\release-p256.pub")) -notcontains $pubHex) { throw "release key is not in keys\release-p256.pub" }
# package built into the installer (scripts\package.ps1): signed by the certificate next to it
$packageCer = New-Object Security.Cryptography.X509Certificates.X509Certificate2((Join-Path $root "keys\package.cer"))
$packageSigner = (Get-AuthenticodeSignature (Join-Path $root "package\Vervalivo.msix")).SignerCertificate
if (-not $packageSigner -or $packageSigner.Thumbprint -ne $packageCer.Thumbprint) { throw "package\Vervalivo.msix is not signed by keys\package.cer: run scripts\package.ps1" }
cargo fmt --check
if ($LASTEXITCODE -ne 0) { throw "cargo fmt" }
cargo clippy --all-targets -- -D warnings
if ($LASTEXITCODE -ne 0) { throw "cargo clippy" }
cargo test
if ($LASTEXITCODE -ne 0) { throw "cargo test" }
cargo build --release --bins
if ($LASTEXITCODE -ne 0) { throw "cargo build" }
$dist = Join-Path $root "dist"
New-Item -ItemType Directory -Force $dist | Out-Null
# only this release in dist\: files of earlier versions are already on GitHub (the Linux and
# macOS archives of this version, Vervalivo-<version>-linux-*/-macos*, stay)
Get-ChildItem $dist -File -Filter "Vervalivo-*" |
  Where-Object { $_.Name -notlike "*-$version.exe*" -and $_.Name -notlike "Vervalivo-$version-*" } |
  ForEach-Object { Remove-Item $_.FullName -Force; Write-Host "removed old $($_.Name)" }

function Write-Sha($file) {
  $hash = (Get-FileHash $file -Algorithm SHA256).Hash.ToLower()
  $name = Split-Path -Leaf $file
  Set-Content -Path "$file.sha256" -Value "$hash  $name" -Encoding ascii -NoNewline
  Write-Host "$name  $hash"
}

# signature with the release key (scripts\release-key.ps1) over "<kind> <version> <sha256>",
# so a signed file of one kind or version cannot pass for another; vervalivo.exe checks it
function Write-Sig($file, $kind) {
  $hash = (Get-FileHash $file -Algorithm SHA256).Hash.ToLower()
  $msg = [Text.Encoding]::UTF8.GetBytes("$kind $version $hash")
  $ecdsa = [System.Security.Cryptography.X509Certificates.ECDsaCertificateExtensions]::GetECDsaPrivateKey($releaseKey)
  $sig = $ecdsa.SignData($msg, [System.Security.Cryptography.HashAlgorithmName]::SHA256)
  $ecdsa.Dispose()
  Set-Content -Path "$file.sig" -Value (-join ($sig | ForEach-Object { $_.ToString("x2") })) -Encoding ascii -NoNewline
  Write-Host "$(Split-Path -Leaf $file).sig"
}

$exe = Join-Path $dist "Vervalivo-$version.exe"
Copy-Item "target\release\vervalivo.exe" $exe -Force
Write-Sha $exe
Write-Sig $exe "vervalivo-update"

# installer: [stub][browser][browser length, 8 bytes LE][VRVLPAYL]
$stub = [IO.File]::ReadAllBytes((Join-Path $root "target\release\vervalivo-setup.exe"))
$payload = [IO.File]::ReadAllBytes($exe)
$len = [BitConverter]::GetBytes([UInt64]$payload.Length)
$magic = [Text.Encoding]::ASCII.GetBytes("VRVLPAYL")
$setup = Join-Path $dist "Vervalivo-Setup-$version.exe"
$out = [IO.File]::Create($setup)
try {
  $out.Write($stub, 0, $stub.Length)
  $out.Write($payload, 0, $payload.Length)
  $out.Write($len, 0, 8)
  $out.Write($magic, 0, 8)
} finally { $out.Close() }
Write-Sha $setup
Write-Sig $setup "vervalivo-setup"

# Defender's cloud model sometimes takes a new unsigned exe for a trojan (Bearfoos.*!ml): find out
# here, not from users. Scan only: nothing is removed, folder exclusions do not apply.
$mp = @("$env:ProgramData\Microsoft\Windows Defender\Platform\*\MpCmdRun.exe", "$env:ProgramFiles\Windows Defender\MpCmdRun.exe") |
  ForEach-Object { Get-Item $_ -ErrorAction SilentlyContinue } | Select-Object -First 1
$flagged = @()
foreach ($file in @($exe, $setup)) {
  $name = Split-Path -Leaf $file
  if (-not $mp) { Write-Warning "$name was NOT scanned: MpCmdRun.exe not found"; continue }
  $report = & $mp.FullName -Scan -ScanType 3 -File $file -DisableRemediation
  if ($LASTEXITCODE -eq 0) { Write-Host "$name  Defender: clean"; continue }
  $report | Write-Host
  $flagged += $name
}
if ($flagged) {
  throw "Defender did not pass: $($flagged -join ', '). Do not publish. Send the files as 'Software developer', 'Incorrectly detected' to https://www.microsoft.com/en-us/wdsi/filesubmission and run this script again after the answer."
}

Write-Host "Upload all six files from dist\ to a GitHub release tagged v$version (notes: docs\CHANGELOG.md)."
