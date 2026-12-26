# Builds the release archive and its checksum in dist\release.
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
Set-Location $root
$version = (Select-String Cargo.toml -Pattern '^version = "(.+)"').Matches[0].Groups[1].Value
# Rust writes source paths into panic messages. They are remapped so that the builder's
# account name and folders never ship.
$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { "$env:USERPROFILE\.cargo" }
$remap = "target.x86_64-pc-windows-msvc.rustflags=['--remap-path-prefix=$cargoHome=cargo', '--remap-path-prefix=$root=negah']"
cargo build --release --config $remap
if ($LASTEXITCODE -ne 0) { throw 'build failed' }
if (Select-String target\release\negah.exe -Pattern '--steptest' -SimpleMatch -Quiet) { throw 'test hooks in the release build' }
foreach ($bin in 'target\release\negah.exe', 'target\release\negah_thumbs.dll') {
    if (Select-String $bin -Pattern $env:USERPROFILE, $root -SimpleMatch -Quiet) { throw "local paths left in $bin" }
}

$out = 'dist\release'
$stage = "$out\stage"
Remove-Item $out -Recurse -Force -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $stage | Out-Null
Copy-Item target\release\negah.exe, target\release\negah_thumbs.dll, LICENSE, README.md, PRIVACY.md $stage
# The programs carry The Evilenor's signature and a time stamp, so that a changed file shows.
# The certificate lives in this Windows account and is never part of the repository. It is
# self-signed: it names the publisher, but Windows does not trust it on its own.
$signer = Get-ChildItem Cert:\CurrentUser\My -CodeSigningCert |
    Where-Object { $_.Subject -eq 'CN=The Evilenor' -and $_.HasPrivateKey -and $_.NotAfter -gt (Get-Date) } |
    Sort-Object NotAfter -Descending | Select-Object -First 1
if ($signer) {
    $signtool = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin\*\x64\signtool.exe" -ErrorAction SilentlyContinue |
        Sort-Object FullName | Select-Object -Last 1
    if (-not $signtool) { throw 'signtool.exe is missing: install the Windows SDK' }
    $binaries = "$stage\negah.exe", "$stage\negah_thumbs.dll"
    & $signtool.FullName sign /sha1 $signer.Thumbprint /fd SHA256 /tr http://timestamp.digicert.com /td SHA256 /d Negah /du https://github.com/Evilenor/Negah $binaries
    if ($LASTEXITCODE -ne 0) { throw 'code signing failed' }
    foreach ($bin in $binaries) {
        $seen = Get-AuthenticodeSignature $bin
        if ($seen.SignerCertificate.Thumbprint -ne $signer.Thumbprint -or -not $seen.TimeStamperCertificate -or $seen.Status -eq 'HashMismatch') {
            throw "bad signature on $bin"
        }
    }
} else { Write-Warning 'no code-signing certificate on this PC: the programs ship unsigned' }
python tools\licenses.py "$stage\THIRD-PARTY-LICENSES.txt"
if ($LASTEXITCODE -ne 0) { throw 'licence list failed' }
# A zip records the PC's wall clock. UTC digits keep its time zone out of the download.
$stamp = [datetime]::SpecifyKind([datetime]::UtcNow, 'Local')
Get-ChildItem $stage -File | ForEach-Object { $_.LastWriteTime = $stamp }
$zip = "$out\Negah-$version-windows-x64.zip"
Compress-Archive "$stage\*" $zip
Remove-Item $stage -Recurse -Force
$hash = (Get-FileHash $zip -Algorithm SHA256).Hash.ToLower()
"$hash  $(Split-Path $zip -Leaf)" | Set-Content "$out\SHA256SUMS.txt" -Encoding ascii
# The signature lets an installed Negah update itself. Without it, people download by hand.
if (Test-Path "$env:USERPROFILE\.negah\release-key") { & "$PSScriptRoot\sign.ps1" -Zip $zip -Version $version }
else { Write-Warning 'no signing key on this PC: this release cannot be installed from inside Negah' }
Get-ChildItem $out | Select-Object Name, Length
