# Explicit Windows benchmark, run with pwsh from the workspace root.
[CmdletBinding()]
param([switch]$Smoke,[switch]$Workspace,[switch]$Baseline,[switch]$FourLine,[switch]$Mixed,[switch]$Expanded,[switch]$Public,[switch]$Release)
$ErrorActionPreference = 'Stop'
if (-not $IsWindows) { throw 'The process sampler currently targets Windows.' }
$root = (Resolve-Path "$PSScriptRoot/..").Path
$kind = if ($Smoke) { 'smoke' } else { '30min' }
if ($Workspace) { $kind = "workspace-$kind" }
if (([int]$Workspace.IsPresent + [int]$Baseline.IsPresent + [int]$FourLine.IsPresent + [int]$Mixed.IsPresent + [int]$Expanded.IsPresent) -gt 1) {
    throw 'Select one workload.'
}
if ($Baseline) { $kind = "baseline-$kind" }
if ($FourLine) { $kind = "four-line-$kind" }
if ($Mixed) { $kind = "mixed-$kind" }
if ($Expanded) { $kind = "expanded-$kind" }
if ($Public) { $kind = "public-$kind" }
if ($Release) { $kind = "release-$kind" }
$out = Join-Path $root "target/factory-checks/dashboard-$kind-$(Get-Date -Format yyyyMMdd-HHmmss-fff)"
New-Item -ItemType Directory -Path $out | Out-Null
Write-Output $out
$exe = (Get-Command cargo -CommandType Application | Select-Object -First 1).Source
$info = [Diagnostics.ProcessStartInfo]::new($exe)
$info.WorkingDirectory = $root
$info.UseShellExecute = $false
$info.CreateNoWindow = $true
$info.RedirectStandardError = $true
$info.RedirectStandardOutput = $true
$info.Environment['TEMP'] = $out
$info.Environment['TMP'] = $out
$info.Environment['JANUS_DASHBOARD_SOAK_DIR'] = $out
$null = $info.Environment.Remove('JANUS_DASHBOARD_SOAK_SMOKE')
if ($Smoke) { $info.Environment['JANUS_DASHBOARD_SOAK_SMOKE'] = '1' }
$case = if ($Workspace) { 'workspace' } elseif ($Baseline) { 'baseline' } elseif ($FourLine) { 'four_line' } elseif ($Mixed) { 'mixed' } elseif ($Expanded) { 'expanded' } else { 'dashboard' }
$features = if ($Public) { '--features fixture-driver' } else { '--all-features' }
# The fixture is gated by debug_assertions, and GPUI records the visible
# selectors only under the same gate. Its inspector macros require parity.
$profile = if ($Release) {
    '--release --config profile.release.package.janus-ui.debug-assertions=true --config profile.release.package.gpui.debug-assertions=true --config profile.release.package.gpui-macros.debug-assertions=true'
} else { '' }
$info.Arguments = "test --locked $profile -j 2 -p janus-ui $features --lib dual_${case}_soak -- --ignored --nocapture --test-threads=1"
$process = [Diagnostics.Process]::Start($info)
$stdout = $process.StandardOutput.ReadToEndAsync()
$stderr = $process.StandardError.ReadToEndAsync()
$timer = [Diagnostics.Stopwatch]::StartNew()
$target = $null
"ms,cpu_ms,working_bytes,private_bytes" | Set-Content "$out/resources.csv"
while (-not $process.HasExited) {
    if (-not $target -and (Test-Path "$out/pid")) {
        $number = Get-Content "$out/pid" -First 1
        if ($number) { $target = Get-Process -Id ([int]$number) -ErrorAction SilentlyContinue }
    }
    if ($target -and -not $target.HasExited) {
        $target.Refresh()
        $cpu = [long]$target.TotalProcessorTime.TotalMilliseconds
        "$($timer.ElapsedMilliseconds),$cpu,$($target.WorkingSet64),$($target.PrivateMemorySize64)" | Add-Content "$out/resources.csv"
    }
    $null = $process.WaitForExit(1000)
}
$stdout.Result | Set-Content "$out/test.log"
$stderr.Result | Set-Content "$out/build.log"
$expectedTest = "::dual_${case}_soak ... ok"
if ($process.ExitCode -ne 0 -or -not (Test-Path "$out/result.csv") -or -not $stdout.Result.Contains($expectedTest)) {
    Get-Content "$out/build.log" -Tail 30
    Get-Content "$out/test.log" -Tail 12
    throw "Soak failed or did not run. See $out"
}
Get-Content "$out/result.csv"
