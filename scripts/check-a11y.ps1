<#
.SYNOPSIS
Opens every gallery page and overlay in a debug build with an accessibility
client attached, and fails if any of them panics, such as on a duplicate
accessibility node id. Windows only.

.DESCRIPTION
GPUI's test windows never switch the accessibility tree on, so unit tests
cannot see these panics. UI Automation reading the window switches it on here.
#>
param([int]$SettleSeconds = 3)
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'gallery-index.ps1')
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
$root = Split-Path -Parent $PSScriptRoot
Push-Location $root
try {
    cargo build --locked -p graphite-ui --example gallery --features gallery
    if ($LASTEXITCODE -ne 0) { throw 'The gallery did not build.' }
    $target = (cargo metadata --format-version 1 --no-deps | ConvertFrom-Json).target_directory
}
finally { Pop-Location }
$exe = Join-Path $target 'debug/examples/gallery.exe'
$gallery = Get-GalleryIndex
$runs = @($gallery.Pages | ForEach-Object { @{ GRAPHITE_UI_TAB = "$($_.Index)" } }) +
    @($gallery.Overlays | ForEach-Object { @{ GRAPHITE_UI_OPEN = $_.Name } })
$failed = @()
foreach ($environment in $runs) {
    $name = ($environment.Values | Select-Object -First 1)
    $start = New-Object System.Diagnostics.ProcessStartInfo $exe
    $start.UseShellExecute = $false
    $start.RedirectStandardError = $true
    $start.EnvironmentVariables['GRAPHITE_UI_BACKGROUND'] = '1'
    foreach ($key in $environment.Keys) { $start.EnvironmentVariables[$key] = $environment[$key] }
    $process = [System.Diagnostics.Process]::Start($start)
    $errors = $process.StandardError.ReadToEndAsync()
    try {
        while ($process.MainWindowHandle -eq [IntPtr]::Zero -and -not $process.HasExited) {
            Start-Sleep -Milliseconds 100
            $process.Refresh()
        }
        foreach ($pass in 1..2) {
            if ($process.HasExited) { break }
            Start-Sleep -Seconds $SettleSeconds
            try {
                $window = [System.Windows.Automation.AutomationElement]::FromHandle($process.MainWindowHandle)
                $all = [System.Windows.Automation.Condition]::TrueCondition
                $null = $window.FindAll([System.Windows.Automation.TreeScope]::Descendants, $all)
            }
            catch { }
        }
        Start-Sleep -Seconds 1
    }
    finally {
        if (-not $process.HasExited) { $process.Kill() }
        $process.WaitForExit()
    }
    $panic = ($errors.Result -split "`n") | Where-Object { $_ -match 'panicked|Duplicate' }
    if ($panic) { $failed += "$name`: $($panic -join ' ')" } else { "ok $name" }
    $process.Dispose()
}
if ($failed) { $failed; throw "$($failed.Count) gallery view(s) panicked with accessibility on" }
