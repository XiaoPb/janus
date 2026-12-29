# Explicit Windows benchmark, run with pwsh from the workspace root.
[CmdletBinding()]
param([switch]$Smoke)
$ErrorActionPreference = 'Stop'
if (-not $IsWindows) { throw 'The process sampler currently targets Windows.' }
$root = (Resolve-Path "$PSScriptRoot/..").Path
$kind = if ($Smoke) { 'smoke' } else { '30min' }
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
$info.Arguments = 'test --locked -p janus-ui --features factory-engineering,fixture-driver --lib dual_dashboard_soak -- --ignored --nocapture --test-threads=1'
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
if ($process.ExitCode -ne 0 -or -not (Test-Path "$out/result.csv")) {
    Get-Content "$out/build.log" -Tail 30
    Get-Content "$out/test.log" -Tail 12
    throw "Soak failed or did not run. See $out"
}
Get-Content "$out/result.csv"
