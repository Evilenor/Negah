# Signs a release archive so that Negah can install it from inside the app. The private
# key is a file in this Windows account and is never part of the repository. Back it up
# and never share it: whoever has it can sign an update.
#   tools\sign.ps1 -Init                         once: makes the key and assets\update-key.pub
#   tools\sign.ps1 -Zip <file> -Version <x.y.z>  writes <file>.sig
param([string]$Zip, [string]$Version, [switch]$Init)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
$keyFile = Join-Path $env:USERPROFILE '.negah\release-key'
$pinned = Join-Path $root 'assets\update-key.pub'
$cng = [System.Security.Cryptography.CngKey]
$private = [System.Security.Cryptography.CngKeyBlobFormat]::EccPrivateBlob

if (-not (Test-Path $keyFile)) {
    if (-not $Init) { throw "no signing key at $keyFile" }
    if (Test-Path $pinned) { throw 'Negah already trusts a key: restore that one instead of making another' }
    $settings = New-Object System.Security.Cryptography.CngKeyCreationParameters
    $settings.ExportPolicy = [System.Security.Cryptography.CngExportPolicies]::AllowPlaintextExport
    $new = $cng::Create([System.Security.Cryptography.CngAlgorithm]::ECDsaP256, [NullString]::Value, $settings)
    New-Item -ItemType Directory -Force (Split-Path $keyFile) | Out-Null
    [IO.File]::WriteAllBytes($keyFile, $new.Export($private))
}
$key = $cng::Import([IO.File]::ReadAllBytes($keyFile), $private)
$public = $key.Export([System.Security.Cryptography.CngKeyBlobFormat]::EccPublicBlob)
if ($Init -and -not (Test-Path $pinned)) { [IO.File]::WriteAllBytes($pinned, $public) }
if ([Convert]::ToBase64String($public) -ne [Convert]::ToBase64String([IO.File]::ReadAllBytes($pinned))) {
    throw 'this key is not the one built into Negah'
}

if ($Zip) {
    if (-not $Version) { throw 'which version?' }
    $Zip = (Resolve-Path $Zip).Path
    $hash = (Get-FileHash $Zip -Algorithm SHA256).Hash.ToLower()
    $message = [Text.Encoding]::ASCII.GetBytes("Negah $Version`n$hash`n")
    $ecdsa = New-Object System.Security.Cryptography.ECDsaCng($key)
    $ecdsa.HashAlgorithm = [System.Security.Cryptography.CngAlgorithm]::Sha256
    $signature = $ecdsa.SignData($message)
    if ($signature.Length -ne 64 -or -not $ecdsa.VerifyData($message, $signature)) { throw 'signing failed' }
    [IO.File]::WriteAllBytes("$Zip.sig", $signature)
}
