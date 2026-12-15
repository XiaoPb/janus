param()

# cargo fmt --all also walks local path dependencies, including the original
# vendor tree. Format-check only members managed by Janus.
$ErrorActionPreference = 'Stop'
$manifest = Join-Path $PSScriptRoot '../Cargo.toml'
$metadata = & cargo metadata --manifest-path $manifest --no-deps --format-version 1 --locked --offline
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

$workspace = $metadata | ConvertFrom-Json
$fmtArgs = @('fmt', '--manifest-path', $manifest)
foreach ($package in $workspace.packages) {
    if ($package.id -in $workspace.workspace_members) {
        $fmtArgs += @('-p', $package.name)
    }
}
if ($fmtArgs.Count -eq 3) { throw 'No Janus workspace members found.' }

& cargo @fmtArgs -- --check
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
& (Join-Path $PSScriptRoot 'check-ui-tokens.ps1')
