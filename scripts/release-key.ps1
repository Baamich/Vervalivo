# Release signing key of Vervalivo: ECDSA P-256 in a self-signed certificate in the store of this
# Windows user (Cert:\CurrentUser\My). vervalivo.exe has the public key built in
# (keys\release-p256.pub) and installs an update only with a valid signature (release.ps1 signs).
#
#   powershell -ExecutionPolicy Bypass -File scripts\release-key.ps1            create the key (once)
#   powershell -ExecutionPolicy Bypass -File scripts\release-key.ps1 -Backup    save a copy: a .pfx
#       file locked with a password you type; keep the file anywhere, the password elsewhere
#   powershell -ExecutionPolicy Bypass -File scripts\release-key.ps1 -Restore <file.pfx>
#       after reinstalling Windows: put the key back from that copy
#
# Whoever has both the .pfx and its password can sign "updates" that every Vervalivo installs.
param(
  [switch]$Backup,
  [string]$Restore = "",
  [string]$Out = "",
  [string]$Subject = "CN=Vervalivo Release P256",
  [string]$PubFile = ""
)
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
if ($PubFile -eq "") { $PubFile = Join-Path $root "keys\release-p256.pub" }

function Find-Key {
  Get-ChildItem Cert:\CurrentUser\My |
    Where-Object { $_.Subject -eq $Subject -and $_.HasPrivateKey } |
    Sort-Object NotBefore -Descending | Select-Object -First 1
}

function Public-Hex($cert) {
  $ecdsa = [System.Security.Cryptography.X509Certificates.ECDsaCertificateExtensions]::GetECDsaPublicKey($cert)
  # BCRYPT_ECCPUBLIC_BLOB: magic (4), key length (4), X (32), Y (32)
  $blob = $ecdsa.Key.Export([System.Security.Cryptography.CngKeyBlobFormat]::EccPublicBlob)
  -join ($blob[8..($blob.Length - 1)] | ForEach-Object { $_.ToString("x2") })
}

function Read-Password([string]$prompt, [switch]$Twice) {
  $a = Read-Host $prompt -AsSecureString
  if ($Twice) {
    $b = Read-Host "Same password again" -AsSecureString
    $pa = [Runtime.InteropServices.Marshal]::PtrToStringBSTR([Runtime.InteropServices.Marshal]::SecureStringToBSTR($a))
    $pb = [Runtime.InteropServices.Marshal]::PtrToStringBSTR([Runtime.InteropServices.Marshal]::SecureStringToBSTR($b))
    if ($pa -ne $pb) { throw "passwords differ" }
    if ($pa.Length -lt 12) { throw "use at least 12 characters" }
  }
  $a
}

if ($Restore -ne "") {
  $pw = Read-Password "Password of $Restore"
  $cert = Import-PfxCertificate -FilePath $Restore -CertStoreLocation Cert:\CurrentUser\My -Password $pw -Exportable
  Write-Host "restored: $($cert.Subject), public key $(Public-Hex $cert)"
  $known = @()
  if (Test-Path $PubFile) { $known = @(Get-Content $PubFile) }
  if ($known -notcontains (Public-Hex $cert)) { Write-Warning "this key is not in $PubFile" }
  return
}

$cert = Find-Key
if ($Backup) {
  if (-not $cert) { throw "no release key here: run this script without -Backup first" }
  if ($Out -eq "") { $Out = Join-Path ([Environment]::GetFolderPath("Desktop")) "vervalivo-release-key.pfx" }
  $pw = Read-Password "Password for the copy (12+ characters, keep it apart from the file)" -Twice
  Export-PfxCertificate -Cert $cert -FilePath $Out -Password $pw -CryptoAlgorithmOption AES256_SHA256 | Out-Null
  Write-Host "copy of the release key: $Out"
  return
}

if ($cert) {
  Write-Host "release key already exists: $($cert.Thumbprint)"
} else {
  $cert = New-SelfSignedCertificate -Subject $Subject -FriendlyName "Vervalivo release signing" `
    -KeyAlgorithm ECDSA_nistP256 -KeyExportPolicy Exportable -KeyUsage DigitalSignature `
    -Provider "Microsoft Software Key Storage Provider" -CertStoreLocation Cert:\CurrentUser\My `
    -NotAfter (Get-Date).AddYears(50)
  Write-Host "release key created: $($cert.Thumbprint)"
}
$hex = Public-Hex $cert
New-Item -ItemType Directory -Force (Split-Path -Parent $PubFile) | Out-Null
$lines = @()
if (Test-Path $PubFile) { $lines = @(Get-Content $PubFile | Where-Object { $_.Trim() -ne "" }) }
if ($lines -notcontains $hex) { $lines += $hex }
Set-Content -Path $PubFile -Value ($lines -join "`n") -Encoding ascii -NoNewline
Write-Host "public key in $PubFile`: $hex"
# fingerprint (SHA-256 of the 64 key bytes): publish it somewhere else than GitHub too
$raw = [byte[]](-split ($hex -replace '..', '0x$& '))
$fp = -join ([Security.Cryptography.SHA256]::Create().ComputeHash($raw) | ForEach-Object { $_.ToString("X2") })
Write-Host "fingerprint: $($fp -replace '(.{4})(?!$)', '$1 ')"
Write-Host "now make a copy: scripts\release-key.ps1 -Backup"
