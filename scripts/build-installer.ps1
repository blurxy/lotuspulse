[CmdletBinding()]
param(
    [string]$Iscc,
    [switch]$SkipBuild
)

$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot
if (-not $Iscc) {
    $portable = Join-Path $repo 'tools/InnoSetup/ISCC.exe'
    if (Test-Path -LiteralPath $portable) {
        $Iscc = $portable
    } else {
        $Iscc = (Get-Command ISCC.exe -ErrorAction SilentlyContinue).Source
    }
}
if (-not $Iscc) {
    throw 'Install Inno Setup 6.7 or newer, or point -Iscc at its ISCC.exe.'
}
$version = [regex]::Match(
    (Get-Content -LiteralPath (Join-Path $repo 'Cargo.toml') -Raw),
    '(?m)^version\s*=\s*"([^"]+)"'
).Groups[1].Value
if ($version -notmatch '^\d+\.\d+\.\d+([+-][0-9A-Za-z.+-]+)?$') {
    throw 'Could not read the workspace version from Cargo.toml.'
}

Push-Location $repo
try {
    if (-not $SkipBuild) {
        if ($env:VSCMD_ARG_TGT_ARCH -ne 'x64') {
            throw 'Run from an x64 Visual Studio developer shell.'
        }
        $sdk = $env:RYZEN_MONITORING_INCLUDE
        if (-not $sdk) {
            $sdk = Join-Path $env:ProgramFiles 'AMD/RyzenMasterMonitoringSDK/include'
        }
        if (-not (Test-Path -LiteralPath (Join-Path $sdk 'ICPUEx.h'))) {
            throw 'Set RYZEN_MONITORING_INCLUDE to the AMD Monitoring SDK headers to build the optional helper.'
        }
        cargo build --workspace --release --locked -j 4
        if ($LASTEXITCODE -ne 0) { throw "Cargo exited with code $LASTEXITCODE." }
    }

    $payload = @(
        'target/release/lotuspulse.exe'
        'target/release/lotuspulse-mcp.exe'
        'target/release/lotuspulse-cputemp.exe'
        'installer/lotuspulse.ico'
        'LICENSE.md'
        'THIRD_PARTY_NOTICES.md'
        'scripts/install-cputemp-task.ps1'
        'scripts/uninstall-cputemp-task.ps1'
    )
    $size = (Get-Item -LiteralPath $payload | Measure-Object -Property Length -Sum).Sum
    $estimate = [math]::Ceiling($size / 1KB)
    & $Iscc "/DAppVersion=$version" "/DEstimatedKiB=$estimate" 'installer/LotusPulse.iss'
    if ($LASTEXITCODE -ne 0) { throw "Inno Setup exited with code $LASTEXITCODE." }
    Get-Item -LiteralPath "dist/LotusPulse-Setup-$version.exe"
} finally {
    Pop-Location
}
