# P4 check on Windows with MinGW-w64 (decision U1). Run from the rSVsim folder:
#
#   powershell -ExecutionPolicy Bypass -File scripts\windows_check.ps1
#   powershell -ExecutionPolicy Bypass -File scripts\windows_check.ps1 -Msys D:\msys64
#
# Needs: MSYS2 with, in the "MSYS2 UCRT64" shell,
#   pacman -S --needed mingw-w64-ucrt-x86_64-gcc mingw-w64-ucrt-x86_64-verilator
# and Rust (rustup, or MSYS2's mingw-w64-ucrt-x86_64-rust).
#
# Uses a temporary .rsvsimrc path (never your real one). Writes everything to
# target\windows-check.log; send that file back.

param([string]$Msys = "C:\msys64")

$ErrorActionPreference = "Continue"
New-Item -ItemType Directory -Force target | Out-Null
$log = Join-Path (Get-Location) "target\windows-check.log"
Set-Content -Path $log -Value "rSVsim Windows check, $(Get-Date -Format s)"

$ucrt = Join-Path $Msys "ucrt64\bin"
if (-not (Test-Path $ucrt)) {
    Add-Content $log "MSYS2 UCRT64 not found at $ucrt (use -Msys <folder>)"
    Write-Host "MSYS2 UCRT64 not found at $ucrt (use -Msys <folder>)"
    exit 1
}
$env:PATH = "$ucrt;$env:PATH"
$env:RSVSIM_RC = Join-Path $env:TEMP "rsvsim-check-$PID.rsvsimrc"   # not created
$env:RSVSIM_REQUIRE_VERILATOR = "1"
$env:NO_COLOR = "1"

$results = @()
function Step([string]$name, [scriptblock]$cmd) {
    Write-Host "== $name"
    Add-Content $log "`n== $name"
    $out = & $cmd 2>&1 | ForEach-Object { "$_" }
    $code = $LASTEXITCODE
    Add-Content $log $out
    Add-Content $log "-- exit $code"
    $script:results += [pscustomobject]@{ Step = $name; Ok = ($code -eq 0) }
    if ($code -ne 0) { Write-Host "   FAILED (exit $code)" }
}

Step "g++ version"           { g++ --version }
Step "verilator_bin version" { verilator_bin --version }
Step "verilator root"        { verilator_bin --getenv VERILATOR_ROOT }
Step "cargo version"         { cargo --version; rustc -vV }
Step "build"                 { cargo build }
Step "rsvsim doctor"         { cargo run -q -p rsvsim-cli -- doctor }
Step "toolchain tests"       { cargo test -p rsvsim-toolchain }
Step "CLI tests"             { cargo test -p rsvsim-cli }
Step "runtime tests"         { cargo test -p rsvsim-verilator -p rsvsim-random }
Step "all tests"             { cargo test }
Push-Location examples\counter
Step "example: rsvsim run"   { ..\..\target\debug\rsvsim.exe run }
Step "example: clean"        { ..\..\target\debug\rsvsim.exe clean }
Pop-Location

Add-Content $log "`n== summary"
foreach ($r in $results) {
    $line = "{0,-24} {1}" -f $r.Step, $(if ($r.Ok) { "PASS" } else { "FAIL" })
    Add-Content $log $line
    Write-Host $line
}
Write-Host "`nlog: $log"
if ($results | Where-Object { -not $_.Ok }) { exit 1 }
