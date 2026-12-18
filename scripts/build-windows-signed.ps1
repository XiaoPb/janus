[CmdletBinding()]
param(
    [Parameter(Mandatory)][ValidatePattern('^[0-9A-Fa-f]{40}$')][string] $Thumbprint,
    [switch] $WithLua
)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$exe = Join-Path $root 'target/release/janus-ui.exe'
$worker = Join-Path $root 'target/release/janus-automation-lua.exe'
# A locally installed Worker must be kept in step with the host's IPC version.
$buildLua = $WithLua.IsPresent -or (Test-Path -LiteralPath $worker -PathType Leaf)
Push-Location -LiteralPath $root
try {
    cargo build --locked --release -p janus-ui --bin janus-ui
    if ($LASTEXITCODE -ne 0) { throw "Cargo build failed: $LASTEXITCODE" }
    if ($buildLua) {
        cargo build --locked --release -p janus-automation-lua --features worker --bin janus-automation-lua
        if ($LASTEXITCODE -ne 0) { throw "Lua Worker build failed: $LASTEXITCODE" }
        & "$PSScriptRoot/packaging/sign-windows.ps1" -Path $worker -Thumbprint $Thumbprint -Development
    }
    & "$PSScriptRoot/packaging/sign-windows.ps1" -Path $exe -Thumbprint $Thumbprint -Development
} finally { Pop-Location }
