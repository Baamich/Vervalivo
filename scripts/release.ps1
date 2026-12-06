# Release build for a GitHub release of Baamich/Vervalivo:
#   dist\Vervalivo-<version>.exe        the browser (self-update downloads this one)
#   dist\Vervalivo-Setup-<version>.exe  installer: setup stub + the browser appended
#   and a .sha256 and a .sig (release key signature) next to each.
# Run from the project folder: powershell -ExecutionPolicy Bypass -File scripts\release.ps1
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root
$version = (Select-String -Path Cargo.toml -Pattern '^version\s*=\s*"([^"]+)"').Matches[0].Groups[1].Value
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
# only this release in dist\: files of earlier versions are already on GitHub
Get-ChildItem $dist -File -Filter "Vervalivo-*" |
  Where-Object { $_.Name -notlike "*-$version.exe*" } |
  ForEach-Object { Remove-Item $_.FullName -Force; Write-Host "removed old $($_.Name)" }

function Write-Sha($file) {
  $hash = (Get-FileHash $file -Algorithm SHA256).Hash.ToLower()
  $name = Split-Path -Leaf $file
  Set-Content -Path "$file.sha256" -Value "$hash  $name" -Encoding ascii -NoNewline
  Write-Host "$name  $hash"
}

# signature with the release key (scripts\release-key.ps1) over "<kind> <version> <sha256>",
# so a signed file of one kind or version cannot pass for another; vervalivo.exe checks it
$keyName = "Vervalivo Release P256"
if (-not [System.Security.Cryptography.CngKey]::Exists($keyName)) { throw "no release key: run scripts\release-key.ps1" }
function Write-Sig($file, $kind) {
  $hash = (Get-FileHash $file -Algorithm SHA256).Hash.ToLower()
  $msg = [Text.Encoding]::UTF8.GetBytes("$kind $version $hash")
  $key = [System.Security.Cryptography.CngKey]::Open($keyName)
  $ecdsa = New-Object System.Security.Cryptography.ECDsaCng($key)
  $ecdsa.HashAlgorithm = [System.Security.Cryptography.CngAlgorithm]::Sha256
  $sig = $ecdsa.SignData($msg)
  $ecdsa.Dispose()
  $key.Dispose()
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

Write-Host "Upload all six files from dist\ to a GitHub release tagged v$version (notes: docs\CHANGELOG.md)."
