#Requires -RunAsAdministrator
$ErrorActionPreference = 'Stop'

$taskName = 'LotusPulse CPU temperature'
$programFiles = [Environment]::GetFolderPath('ProgramFiles')
$installDir = Join-Path $programFiles 'LotusPulse'
$exe = Join-Path $installDir 'lotuspulse-cputemp.exe'
function Get-HelperSource([string]$ScriptDirectory) {
    $root = Split-Path -Parent $ScriptDirectory
    foreach ($relative in 'lotuspulse-cputemp.exe', 'target/release/lotuspulse-cputemp.exe') {
        $candidate = Join-Path $root $relative
        if (Test-Path -LiteralPath $candidate -PathType Leaf) {
            return $candidate
        }
    }
    throw "LotusPulse CPU temperature helper is missing from $root. Install LotusPulse or build the helper first."
}
$sdk = Join-Path $programFiles 'AMD/RyzenMasterMonitoringSDK/bin'
$driver = Join-Path $sdk 'AMDRyzenMasterDriver.sys'
$driverService = 'AMDRyzenMasterDriverV32'
$user = [Security.Principal.WindowsIdentity]::GetCurrent().Name

if (-not [Environment]::Is64BitProcess) { throw 'Use an elevated 64-bit PowerShell.' }
$build = Get-HelperSource $PSScriptRoot
foreach ($dll in 'Platform.dll', 'Device.dll') {
    $library = Get-Item -LiteralPath (Join-Path $sdk $dll)
    if ($library.VersionInfo.FileVersion -ne '3.1.1.5478') {
        throw "Install AMD Ryzen Master Monitoring SDK 3.1.1.5478. Unexpected version of $dll."
    }
}
if (-not (Test-Path -LiteralPath $driver -PathType Leaf)) { throw "Missing AMD SDK driver at $driver" }

# AMD's sample provisions this service when it is absent. Use the SDK's own
# driver in Program Files and preserve any existing AMD service registration.
$service = Get-Service -Name $driverService -ErrorAction SilentlyContinue
if (-not $service) {
    & "$env:SystemRoot/System32/sc.exe" create $driverService type= kernel start= auto binPath= $driver
    if ($LASTEXITCODE -ne 0) { throw "Could not register $driverService." }
    Write-Host "Registered the AMD SDK driver service $driverService."
}
if ((Get-Service -Name $driverService).Status -ne 'Running') {
    Start-Service -Name $driverService
    Write-Host "Started $driverService."
}

if (-not (Test-Path -LiteralPath $installDir)) {
    New-Item -Path $installDir -ItemType Directory | Out-Null
}
$item = Get-Item -LiteralPath $installDir -Force
if (-not $item.PSIsContainer -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
    throw "Expected a regular Program Files folder at $installDir."
}

$acl = [Security.AccessControl.DirectorySecurity]::new()
$acl.SetAccessRuleProtection($true, $false)
$admins = [Security.Principal.SecurityIdentifier]::new('S-1-5-32-544')
$acl.SetOwner($admins)
foreach ($entry in @(
    @{ Sid = 'S-1-5-18'; Rights = 'FullControl' }
    @{ Sid = 'S-1-5-32-544'; Rights = 'FullControl' }
    @{ Sid = 'S-1-5-32-545'; Rights = 'ReadAndExecute' }
)) {
    $sid = [Security.Principal.SecurityIdentifier]::new($entry.Sid)
    $rule = [Security.AccessControl.FileSystemAccessRule]::new(
        $sid, $entry.Rights, 'ContainerInherit,ObjectInherit', 'None', 'Allow')
    $acl.AddAccessRule($rule)
}
Set-Acl -LiteralPath $installDir -AclObject $acl

$task = Get-ScheduledTask -TaskName $taskName -TaskPath '\' -ErrorAction SilentlyContinue
if ($task -and $task.State -eq 'Running') {
    Stop-ScheduledTask -InputObject $task
    Write-Host "Stopped the previous $taskName task."
}
$staged = Join-Path $installDir ([guid]::NewGuid().ToString() + '.tmp')
try {
    Copy-Item -LiteralPath $build -Destination $staged
    Move-Item -LiteralPath $staged -Destination $exe -Force
} finally {
    if (Test-Path -LiteralPath $staged) { Remove-Item -LiteralPath $staged -Force }
}
Write-Host "Installed $exe."

$action = New-ScheduledTaskAction -Execute $exe -WorkingDirectory $installDir
$trigger = New-ScheduledTaskTrigger -AtLogOn -User $user
$principal = New-ScheduledTaskPrincipal -UserId $user -LogonType Interactive -RunLevel Highest
$settings = New-ScheduledTaskSettingsSet -Hidden -ExecutionTimeLimit ([TimeSpan]::Zero) `
    -RestartCount 3 -RestartInterval ([TimeSpan]::FromMinutes(1)) -MultipleInstances IgnoreNew `
    -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries
Register-ScheduledTask -TaskName $taskName -TaskPath '\' -Action $action -Trigger $trigger `
    -Principal $principal -Settings $settings -Force | Out-Null
Write-Host "Registered $taskName for $user at logon."
Start-ScheduledTask -TaskName $taskName -TaskPath '\'
Write-Host "Requested start of $taskName. The helper provisions the protected ProgramData\LotusPulse sample directory."
