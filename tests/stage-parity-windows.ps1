[CmdletBinding()]
param(
    [Parameter(Mandatory)][string[]] $Scene,
    [Parameter(Mandatory)][string] $Binary,
    [Parameter(Mandatory)][string] $EvidenceDirectory,
    [ValidateSet('zh-light','zh-dark','en-light','en-dark')][string] $Variant = 'zh-light',
    [ValidateSet('880x560','1024x720','1280x800')][string] $Size = '1024x720'
)
$ErrorActionPreference = 'Stop'
if ($Scene.Count -lt 1 -or $Scene.Count -gt 8) { throw 'Audit one to eight scenes per batch.' }
if (@($Scene | Sort-Object -Unique).Count -ne $Scene.Count) { throw 'Scene IDs must be unique.' }
$product = Resolve-Path -LiteralPath $Binary
if (-not (Test-Path -LiteralPath $product -PathType Leaf) -or [IO.Path]::GetFileName($product) -cne 'janus-ui.exe') {
    throw 'Use a compiled Janus GUI executable.'
}
$source = Join-Path $PSScriptRoot '..\crates\janus-ui\tests\fixtures\r54-scenes.json'
$catalog = (Get-Content -LiteralPath $source -Raw -Encoding utf8 | ConvertFrom-Json).scenes.id
$materials = @('settings-material-acrylic-legacy')
foreach ($name in 'solid','mica','mica-alt','acrylic','glass','transparent') {
    $materials += @("settings-material-$name","settings-material-$name-hc")
}
foreach ($s in $Scene) {
    if ($s -cin $materials) { continue }
    if ($s -cnotin ($catalog + @('home-compact','protocols-bound','plot-channel-dropdown','tools-record-sessions','plot-time-seconds','plot-na-recovery'))) { throw "Unknown audit scene: $s" }
}
$dir = New-Item -ItemType Directory -Path $EvidenceDirectory
if (Get-ChildItem -LiteralPath $dir.FullName -Force) { throw 'Use a fresh, empty evidence directory.' }
$env:JANUS_BACKEND = 'mock'
$env:JANUS_SMOKE_VARIANT = $Variant
$env:JANUS_SMOKE_SIZE = $Size
$results = @()
foreach ($s in $Scene) {
    $log = Join-Path $dir.FullName "$s.stderr.txt"
    $std = Join-Path $dir.FullName "$s.stdout.txt"
    $p = Start-Process -FilePath $product.Path -ArgumentList "--parity=$s" -PassThru -RedirectStandardOutput $std -RedirectStandardError $log
    $until = [DateTime]::UtcNow.AddSeconds(5)
    $material = $null
    $line = $null
    do {
        Start-Sleep -Milliseconds 110
        $p.Refresh()
        if (Test-Path -LiteralPath $log) {
            $line = @(Select-String -LiteralPath $log -SimpleMatch 'JANUS_PARITY ready=true') | Select-Object -First 1
            if ($s -cin $materials) {
                $material = Select-String -LiteralPath $log -SimpleMatch 'JANUS_MATERIAL ' | Select-Object -Last 1
                if (!$material) { $line = $null }
            }
        }
    } while (!$p.HasExited -and (!$p.MainWindowHandle -or !$line) -and [DateTime]::UtcNow -lt $until)
    $state = if ($p.HasExited) { 'exited' } elseif (!$p.MainWindowHandle -or !$line) { 'not-ready' } else { 'ready-to-capture' }
    $results += [PSCustomObject]@{
        scene = $s; processId = $p.Id; windowId = [long]$p.MainWindowHandle
        state = $state; metrics = $(if ($line) { $line.Line } else { $null })
        material = $(if ($material) { $material.Line } else { $null })
        captureKey = "$s-$Variant-$Size-$($p.Id)"
        screenshot = $null; disposition = 'not-reviewed'
    }
}
$index = [PSCustomObject]@{
    status = 'native capture pending'
    osVersion = [Environment]::OSVersion.Version.ToString()
    variant = $Variant
    requestedLogicalSize = $Size
    binary = $product.Path
    sha256 = (Get-FileHash -LiteralPath $product -Algorithm SHA256).Hash
    checkedUtc = [DateTime]::UtcNow.ToString('o')
    scenes = $results
}
$index | ConvertTo-Json -Depth 6 | Set-Content -LiteralPath (Join-Path $dir.FullName 'capture-index.json') -Encoding utf8
$results | Format-Table scene, processId, windowId, state
if ($results.state -contains 'not-ready' -or $results.state -contains 'exited') { exit 2 }
