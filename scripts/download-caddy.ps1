param(
    [string]$Version = "",
    [string]$Platform = ""
)
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Push-Location $root
try {
    if (-not $Version) {
        $Version = (Get-Content -LiteralPath (Join-Path $PSScriptRoot 'caddy-release.json') -Raw | ConvertFrom-Json).version
    }
    & cargo xtask download-caddy $Version $Platform
    exit $LASTEXITCODE
} finally {
    Pop-Location
}
