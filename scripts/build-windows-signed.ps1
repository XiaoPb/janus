[CmdletBinding()]
param([Parameter(Mandatory)][ValidatePattern('^[0-9A-Fa-f]{40}$')][string] $Thumbprint)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$exe = Join-Path $root 'target/release/janus-ui.exe'
Push-Location -LiteralPath $root
try {
    cargo build --locked --release -p janus-ui --bin janus-ui
    if ($LASTEXITCODE -ne 0) { throw "Cargo build failed: $LASTEXITCODE" }
    & "$root/packaging/sign-windows.ps1" -Path $exe -Thumbprint $Thumbprint -Development
} finally { Pop-Location }
