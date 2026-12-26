# Regenerates docs/media: README screenshots and the animated demo, from the real program
# showing generated artwork. Needs Python (Pillow, NumPy) and FFmpeg.
# Builds with the test hooks, so rebuild without them before releasing.
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
$media = Join-Path $root 'docs\media'
$art = 'C:\Users\Public\Pictures\Negah Demo'
$work = Join-Path $env:TEMP 'negah-media'
$key = 'HKCU:\Software\Negah'

cargo build --release --features testhooks --manifest-path "$root\Cargo.toml"
if ($LASTEXITCODE -ne 0) { throw 'build failed' }
$exe = Join-Path $root 'target\release\negah.exe'

Remove-Item $art, $work -Recurse -Force -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $media, $work | Out-Null
python "$PSScriptRoot\make_demo_art.py" $art
# The info panel shows the file's date: a fixed one says nothing about this PC's clock.
Get-ChildItem $art -File | ForEach-Object { $_.LastWriteTime = [datetime]'2026-01-01T12:00:00' }

function Run([string[]]$a) {
    $line = ($a | ForEach-Object { '"' + $_ + '"' }) -join ' '
    $p = Start-Process $exe -ArgumentList $line -PassThru
    $null = $p.Handle
    if (-not $p.WaitForExit(120000)) { $p.Kill(); throw "timeout: $line" }
}

function Shot($name, $ui, $file) {
    # The program expects --ui right after the output path.
    $a = @('--shot', "$work\$name.png")
    if ($ui) { $a += '--ui', $ui }
    Run ($a + '--size', '1280x800', "$art\$file")
}

# The person's own settings are put back afterwards.
$names = 'Theme', 'Style', 'Accent', 'Corners', 'Filmstrip'
$saved = Get-ItemProperty $key -ErrorAction SilentlyContinue
function Set-Look($name, $value) {
    if (-not (Test-Path $key)) { New-Item $key -Force | Out-Null }
    Set-ItemProperty $key $name $value -Type DWord
}
try {
    Remove-ItemProperty $key -Name 'Style', 'Accent', 'Corners' -ErrorAction SilentlyContinue
    Set-Look Filmstrip 1
    Set-Look Theme 2
    Shot 'main' 'film' 'Alpine dusk.jpg'
    Shot 'info' 'info' 'Misty forest.jpg'
    Shot 'edit' 'filter' 'Desert dunes.jpg'
    Shot 'crop' 'crop' 'Ocean sunset.jpg'
    Shot 'private' 'private-menu' 'Ocean sunset.jpg'
    Shot 'about' 'about' 'Alpine dusk.jpg'
    Run @('--demo', $art, "$work\demo")
    Set-Look Theme 1
    Shot 'light' 'film' 'Desert dunes.jpg'
}
finally {
    foreach ($n in $names) {
        if ($null -ne $saved.$n) { Set-Look $n $saved.$n }
        else { Remove-ItemProperty $key -Name $n -ErrorAction SilentlyContinue }
    }
    Remove-Item $art -Recurse -Force -ErrorAction SilentlyContinue
}

Get-ChildItem "$work\*.png" | ForEach-Object {
    ffmpeg -v error -y -i $_.FullName -c:v libwebp -q:v 92 (Join-Path $media "$($_.BaseName).webp")
}
ffmpeg -v error -y -f concat -safe 0 -i "$work\demo\list.txt" -vf 'scale=1000:-2:flags=lanczos' -fps_mode vfr -c:v libwebp_anim -q:v 78 -loop 0 "$media\demo.webp"
python "$PSScriptRoot\make_showcase.py"
if ($LASTEXITCODE -ne 0) { throw 'showcase failed' }

Get-ChildItem $media | Select-Object Name, @{n = 'KB'; e = { [int]($_.Length / 1KB) } }
