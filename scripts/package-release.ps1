[CmdletBinding()]
param(
    [string]$Configuration = 'Release'
)

$ErrorActionPreference = 'Stop'
$projectRoot = Split-Path -Parent $PSScriptRoot
$cargoPath = Join-Path $env:USERPROFILE '.cargo\bin\cargo.exe'
if (-not (Test-Path -LiteralPath $cargoPath)) {
    $cmd = Get-Command cargo -ErrorAction SilentlyContinue
    if ($cmd) {
        $cargoPath = $cmd.Source
    } else {
        throw 'Rust Cargo was not found.'
    }
}

$dotnetPath = (Get-Command dotnet -ErrorAction Stop).Source
$releaseDirectory = Join-Path $projectRoot 'target\release'
$agentDirectory = Join-Path $releaseDirectory 'sensor-agent'
$brokerDirectory = Join-Path $releaseDirectory 'sensor-broker'

& $cargoPath build --manifest-path (Join-Path $projectRoot 'Cargo.toml') --release --bin AquaControlStudio
if ($LASTEXITCODE -ne 0) { throw 'Cargo release build failed.' }
foreach ($stale in @('aio-lcd-cli.exe', 'aio-lcd-rs.exe')) {
    $stalePath = Join-Path $releaseDirectory $stale
    if (Test-Path -LiteralPath $stalePath) { Remove-Item -LiteralPath $stalePath -Force }
}

& $dotnetPath publish (Join-Path $projectRoot 'sensor-agent\AquaControl.SensorAgent.csproj') `
    --configuration $Configuration `
    --runtime win-x64 `
    --self-contained true `
    --output $agentDirectory
if ($LASTEXITCODE -ne 0) { throw 'Local sensor bridge publish failed.' }

& $dotnetPath publish (Join-Path $projectRoot 'sensor-broker\AquaControl.SensorBroker.csproj') `
    --configuration $Configuration `
    --runtime win-x64 `
    --self-contained true `
    --output $brokerDirectory
if ($LASTEXITCODE -ne 0) { throw 'Privileged RPM broker publish failed.' }
Copy-Item -LiteralPath (Join-Path $projectRoot 'sensor-broker\install-broker.ps1') `
    -Destination (Join-Path $brokerDirectory 'install-broker.ps1') -Force

# Stage clean distributable folder & ZIP (without .pdb or third-party installers)
$distRoot = Join-Path $projectRoot 'dist'
$stageDir = Join-Path $distRoot 'AquaControlStudio-win-x64'
$zipPath = Join-Path $distRoot 'AquaControlStudio-win-x64.zip'

if (Test-Path -LiteralPath $stageDir) { Remove-Item -LiteralPath $stageDir -Recurse -Force }
if (Test-Path -LiteralPath $zipPath) { Remove-Item -LiteralPath $zipPath -Force }
New-Item -ItemType Directory -Path $stageDir -Force | Out-Null

Copy-Item -LiteralPath (Join-Path $releaseDirectory 'AquaControlStudio.exe') -Destination $stageDir -Force
Copy-Item -LiteralPath $agentDirectory -Destination (Join-Path $stageDir 'sensor-agent') -Recurse -Force
Copy-Item -LiteralPath $brokerDirectory -Destination (Join-Path $stageDir 'sensor-broker') -Recurse -Force
Get-ChildItem -Path $stageDir -Recurse -Filter '*.pdb' | Remove-Item -Force

foreach ($doc in @('LICENSE', 'THIRD_PARTY_NOTICES.md', 'README.md')) {
    $src = Join-Path $projectRoot $doc
    if (Test-Path -LiteralPath $src) {
        Copy-Item -LiteralPath $src -Destination $stageDir -Force
    }
}

Compress-Archive -Path (Join-Path $stageDir '*') -DestinationPath $zipPath -CompressionLevel Optimal

Write-Host "Release package ready in $releaseDirectory"
Write-Host "GitHub Release ZIP ready at $zipPath"
Write-Host 'The dashboard remains asInvoker. Optional third-party tools (PawnIO/HWiNFO/Afterburner) are not bundled.'
