[CmdletBinding()]
param(
    [string]$AllowedSid,
    [string]$SourceExe,
    [switch]$Uninstall
)

$ErrorActionPreference = 'Stop'
$serviceName = 'AquaControlSensorBroker'
$installDirectory = Join-Path $env:ProgramFiles 'AquaControlStudio\SensorBroker'
$installedExe = Join-Path $installDirectory 'aio-lcd-sensor-broker.exe'
$stateDirectory = Join-Path $env:ProgramData 'AquaControlStudio\SensorBroker'
$stateFile = Join-Path $stateDirectory 'setup-status.txt'

function Write-SetupStatus([string]$Message) {
    New-Item -ItemType Directory -Path $stateDirectory -Force | Out-Null
    [IO.File]::WriteAllText($stateFile, $Message, [Text.UTF8Encoding]::new($false))
}

trap {
    $failure = $_.Exception.Message
    try { Write-SetupStatus "RPM broker setup failed: $failure" } catch {}
    Write-Host "RPM broker setup failed: $failure" -ForegroundColor Red
    exit 1
}

$identity = [Security.Principal.WindowsIdentity]::GetCurrent()
$principal = [Security.Principal.WindowsPrincipal]::new($identity)
if (-not $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    throw 'Run this setup through the Windows UAC prompt.'
}
Write-SetupStatus 'RPM broker setup started.'

if ($Uninstall) {
    $service = Get-Service -Name $serviceName -ErrorAction SilentlyContinue
    if ($service) {
        if ($service.Status -ne 'Stopped') {
            Stop-Service -Name $serviceName -Force -ErrorAction SilentlyContinue
        }
        & sc.exe delete $serviceName | Out-Null
        if ($LASTEXITCODE -ne 0) { throw "Could not remove service $serviceName (sc.exe exit $LASTEXITCODE)." }
        for ($attempt = 0; $attempt -lt 20 -and (Get-Service -Name $serviceName -ErrorAction SilentlyContinue); $attempt++) {
            Start-Sleep -Milliseconds 250
        }
    }
    if (Test-Path -LiteralPath $installDirectory) {
        $resolved = [IO.Path]::GetFullPath($installDirectory)
        $expected = [IO.Path]::GetFullPath((Join-Path $env:ProgramFiles 'AquaControlStudio\SensorBroker'))
        if ($resolved -ne $expected) { throw "Refusing to remove unexpected path: $resolved" }
        Remove-Item -LiteralPath $resolved -Recurse -Force
    }
    Write-SetupStatus 'RPM broker was uninstalled.'
    Write-Host 'AquaControl RPM reader removed.'
    exit 0
}

if ($AllowedSid -notmatch '^S-1-(?:\d+-)*\d+$') {
    throw 'The installer did not receive a valid requesting-user SID.'
}
if (-not (Test-Path -LiteralPath $SourceExe -PathType Leaf)) {
    throw "RPM broker executable not found: $SourceExe"
}

$service = Get-Service -Name $serviceName -ErrorAction SilentlyContinue
if ($service) {
    if ($service.Status -ne 'Stopped') {
        Stop-Service -Name $serviceName -Force -ErrorAction SilentlyContinue
    }
    & sc.exe delete $serviceName | Out-Null
    if ($LASTEXITCODE -ne 0) { throw "Could not replace service $serviceName (sc.exe exit $LASTEXITCODE)." }
    for ($attempt = 0; $attempt -lt 20 -and (Get-Service -Name $serviceName -ErrorAction SilentlyContinue); $attempt++) {
        Start-Sleep -Milliseconds 250
    }
}

New-Item -ItemType Directory -Path $installDirectory -Force | Out-Null
Copy-Item -LiteralPath $SourceExe -Destination $installedExe -Force
$binPath = '"{0}" --allowed-sid {1}' -f $installedExe, $AllowedSid
New-Service -Name $serviceName `
    -BinaryPathName $binPath `
    -DisplayName 'AquaControl Read-only RPM Broker' `
    -Description 'Returns numeric CPU cooler RPM only to the installing Windows user over a restricted named pipe.' `
    -StartupType Automatic | Out-Null
Start-Service -Name $serviceName
Write-SetupStatus 'RPM broker installed and started.'
Write-Host 'AquaControl RPM reader installed and started. The dashboard remains a standard-user process.'
