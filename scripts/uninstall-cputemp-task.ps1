#Requires -RunAsAdministrator
$ErrorActionPreference = 'Stop'

$taskName = 'LotusPulse CPU temperature'
$installDir = Join-Path ([Environment]::GetFolderPath('ProgramFiles')) 'LotusPulse'
$exe = Join-Path $installDir 'lotuspulse-cputemp.exe'
if (-not [Environment]::Is64BitProcess) { throw 'Use an elevated 64-bit PowerShell.' }

$task = Get-ScheduledTask -TaskName $taskName -TaskPath '\' -ErrorAction SilentlyContinue
if ($task) {
    if ($task.State -eq 'Running') {
        Stop-ScheduledTask -InputObject $task
        Write-Host "Stopped $taskName."
    }
}

# Use the current package or build so cleanup uses the same directory check as publishing.
$root = Split-Path -Parent $PSScriptRoot
$cleanupHelper = @('lotuspulse-cputemp.exe', 'target/release/lotuspulse-cputemp.exe') |
    ForEach-Object { Join-Path $root $_ } |
    Where-Object { Test-Path -LiteralPath $_ -PathType Leaf } |
    Select-Object -First 1
if (-not $cleanupHelper) { throw 'The current LotusPulse CPU temperature helper is missing.' }
$cleanup = Start-Process -FilePath $cleanupHelper -ArgumentList '--remove-data' -Wait -PassThru
if ($cleanup.ExitCode -ne 0) { throw 'Could not remove the shared CPU temperature sample.' }

if ($task) {
    Unregister-ScheduledTask -InputObject $task -Confirm:$false
    Write-Host "Unregistered $taskName."
} else {
    Write-Host "$taskName is already unregistered."
}

if (Test-Path -LiteralPath $installDir) {
    $item = Get-Item -LiteralPath $installDir -Force
    if (-not $item.PSIsContainer -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw "Expected a regular Program Files folder at $installDir."
    }
    if (Test-Path -LiteralPath $exe -PathType Leaf) {
        Remove-Item -LiteralPath $exe -Force
        Write-Host "Removed $exe."
    }
    if (-not (Get-ChildItem -LiteralPath $installDir -Force)) {
        [IO.Directory]::Delete($installDir)
        Write-Host "Removed $installDir."
    } else {
        Write-Host "Kept $installDir because it contains other files."
    }
} else {
    Write-Host "$installDir is already absent."
}
