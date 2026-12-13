<#
.SYNOPSIS
Runs fmt, clippy and nextest on the crates the diff against origin/main affects
(changed crates plus their workspace dependents). -Full runs the whole workspace;
-Filter passes a nextest filterset, such as 'test(=module::name)'.
-Check runs only fmt and clippy (no test build).
See docs/testing.md.
#>
param([switch]$Full, [string]$Base = 'origin/main', [string]$Filter = '', [switch]$Check)
$ErrorActionPreference = 'Continue'
$root = Split-Path -Parent $PSScriptRoot
$features = @('--all-features')
Set-Location $root
$clock = [Diagnostics.Stopwatch]::StartNew()
. "$PSScriptRoot/build-env.ps1"

function Run($label, [scriptblock]$cmd) {
    Write-Host "==> $label"
    & $cmd 2>&1 | ForEach-Object { "$_" } | Tee-Object -Variable out | Out-Host
    $script:log += $out
    if ($LASTEXITCODE -ne 0) { Write-Host "FAILED: $label"; $script:failed = $true }
}

# Affected crates: owners of changed files, then reverse path-dependents (dev-deps included).
$changed = @(Invoke-Git $root diff --name-only "$Base...HEAD"; Invoke-Git $root diff --name-only HEAD; Invoke-Git $root ls-files -o --exclude-standard) |
    Where-Object { $_ } | Sort-Object -Unique
$meta = cargo metadata --no-deps --format-version 1 | ConvertFrom-Json
$pkgs = $meta.packages | ForEach-Object {
    [pscustomobject]@{ Name = $_.name; Dir = (Split-Path $_.manifest_path -Parent).Replace('\', '/').TrimEnd('/') + '/'; Deps = @($_.dependencies | Where-Object path | ForEach-Object name) }
}
$prefix = ($root.Replace('\', '/').TrimEnd('/')) + '/'
$full = [bool]$Full -or [bool]($changed | Where-Object { $_ -match '^(Cargo\.(toml|lock)|rust-toolchain\.toml|clippy\.toml|rustfmt\.toml|deny\.toml|\.cargo/.*|\.config/nextest\.toml|scripts/(test|build-env)\.ps1)$' })
$set = @()
if (-not $full) {
    $set = @($changed | ForEach-Object { $f = $prefix + $_; $pkgs | Where-Object { $f.StartsWith($_.Dir) } | Sort-Object { $_.Dir.Length } -Descending | Select-Object -First 1 } | ForEach-Object Name | Sort-Object -Unique)
    do {
        $n = $set.Count
        $set = @($set + ($pkgs | Where-Object { $d = $_.Deps; $set | Where-Object { $d -contains $_ } } | ForEach-Object Name) | Sort-Object -Unique)
    } while ($set.Count -gt $n)
}

if (-not $full -and -not $set) {
    Write-Host "no crate affected ($($changed.Count) changed files): no cargo"
    if (Test-Path scripts/check-docs.ps1) { & "$root/scripts/check-docs.ps1"; exit $LASTEXITCODE }
    exit 0
}
$scope = @(if ($full) { "--workspace" } else { $set | ForEach-Object { "-p"; $_ } })
Write-Host ("scope: " + $(if ($full) { 'full workspace' } else { $set -join ' ' }))

$linker = Set-BuildEnv
Write-Host "linker: $linker; sccache: $([bool]$env:RUSTC_WRAPPER); jobs: $BuildJobs"
$filterArgs = @(if ($Filter) { '-E', $Filter })

$log = @(); $failed = $false
Run 'fmt' { cargo fmt --all -- --check }
$slot = Enter-BuildSlot
$target = Enter-TargetDir $root
$env:CARGO_TARGET_DIR = $target.Dir
Set-Location $target.Src
try {
    Run 'clippy' { cargo clippy --locked @scope @features --all-targets -- -D warnings }
    if ($Check) { if (-not $failed) { Complete-TargetDir $target } } else {
    Run 'build tests' { cargo nextest run --locked @scope @features --tests --no-run }
    if (-not $failed) { Complete-TargetDir $target }
    }
} finally { $slot.Dispose() }
# Each test is its own process; opening a GPU device in each stalls the driver past the timeout.
# Views under test draw on the CPU; tests that check the GPU open it themselves (group `gpu`).
# Restored after, so an app run later from this shell still picks the GPU.
$renderers = 'GRAPHITE_CANVAS_RASTERIZER', 'GRAPHITE_3D_RENDERER'
$saved = $renderers | ForEach-Object { [Environment]::GetEnvironmentVariable($_) }
$renderers | ForEach-Object { [Environment]::SetEnvironmentVariable($_, 'cpu') }
try {
    if (-not $failed -and -not $Check) { Run 'nextest' { cargo nextest run --locked @scope @features --tests --no-tests=pass @filterArgs } }
} finally {
    foreach ($i in 0..1) { [Environment]::SetEnvironmentVariable($renderers[$i], $saved[$i]) }
    Set-Location $root; $target.Lock.Dispose()
}

$slow = @($log | Where-Object { $_ -match '\bSLOW\b' } | ForEach-Object { $_ -replace '\[> [\d.]+s\]', '[>2s]' } | Sort-Object -Unique)
$slow | ForEach-Object { Write-Host $_ }
if ($env:RUSTC_WRAPPER) { sccache --show-stats | Select-String '^Compile requests +\d|^Cache hits +\d|^Cache misses +\d|^Cache hits rate' | ForEach-Object { Write-Host $_ } }
Write-Host ("wall time: {0:n1} s; slow: {1}; {2}" -f $clock.Elapsed.TotalSeconds, $slow.Count, $(if ($failed) { 'FAILED' } else { 'ok' }))
exit [int]$failed
