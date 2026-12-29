# Builds Vitals.exe and the one-file installer, VitalsSetup.exe.
$env:Path += ";$env:USERPROFILE\.cargo\bin"
if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) { throw 'Rust is not installed. Get it from https://rustup.rs' }
# A short path, because Windows tools fail on very long ones.
$env:CARGO_TARGET_DIR = "$env:TEMP\vitals-build"
# Keeps your Windows user name out of the finished programs.
$trim = "target.x86_64-pc-windows-gnullvm.rustflags=['--remap-path-prefix=$env:USERPROFILE=~']"
$out = "$env:CARGO_TARGET_DIR\release"
Push-Location $PSScriptRoot
try {
    cargo build --release --config $trim
    if ($LASTEXITCODE) { throw 'Building Vitals failed.' }
    Copy-Item "$out\vitals.exe" .\Vitals.exe -Force
    $env:VITALS_EXE = "$out\vitals.exe"
    Set-Location installer
    cargo build --release --config $trim
    if ($LASTEXITCODE) { throw 'Building the installer failed.' }
    Copy-Item "$out\vitals-setup.exe" ..\VitalsSetup.exe -Force
} finally { Pop-Location }
