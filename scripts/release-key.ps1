# Release signing key of Vervalivo: ECDSA P-256 in the Windows key store of this user
# (Microsoft Software Key Storage Provider), not exportable. The private key never lands in a
# file; release.ps1 signs with it by name. The public key goes to keys\release-p256.pub and is
# built into vervalivo.exe, which installs an update only with a valid signature.
# Run once from the project folder: powershell -ExecutionPolicy Bypass -File scripts\release-key.ps1
# If this Windows account or the computer is lost, so is the key: make a new one, add its
# public key next to the old one and ship a release with both by hand (installer).
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$name = "Vervalivo Release P256"
$alg = [System.Security.Cryptography.CngAlgorithm]::ECDsaP256
if ([System.Security.Cryptography.CngKey]::Exists($name)) {
  $key = [System.Security.Cryptography.CngKey]::Open($name)
  Write-Host "key '$name' already exists"
} else {
  $params = New-Object System.Security.Cryptography.CngKeyCreationParameters
  $params.ExportPolicy = [System.Security.Cryptography.CngExportPolicies]::None
  $params.KeyUsage = [System.Security.Cryptography.CngKeyUsages]::Signing
  $key = [System.Security.Cryptography.CngKey]::Create($alg, $name, $params)
  Write-Host "key '$name' created"
}
# BCRYPT_ECCPUBLIC_BLOB: magic (4), key length (4), X (32), Y (32)
$blob = $key.Export([System.Security.Cryptography.CngKeyBlobFormat]::EccPublicBlob)
$xy = $blob[8..($blob.Length - 1)]
$hex = -join ($xy | ForEach-Object { $_.ToString("x2") })
$dir = Join-Path $root "keys"
New-Item -ItemType Directory -Force $dir | Out-Null
$file = Join-Path $dir "release-p256.pub"
$lines = @()
if (Test-Path $file) { $lines = @(Get-Content $file | Where-Object { $_.Trim() -ne "" }) }
if ($lines -notcontains $hex) { $lines += $hex }
Set-Content -Path $file -Value ($lines -join "`n") -Encoding ascii -NoNewline
Write-Host "public key in keys\release-p256.pub: $hex"
