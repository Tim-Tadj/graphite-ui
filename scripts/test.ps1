<#
.SYNOPSIS
Runs fmt, clippy and nextest on the crates the diff against origin/main affects
(changed crates plus their workspace dependents). -Full runs the whole workspace.
See docs/testing.md.
#>
param([switch]$Full, [string]$Base = 'origin/main')
$ErrorActionPreference = 'Continue'
$root = Split-Path -Parent $PSScriptRoot
$features = @('--all-features')
$jobs = 10; $slots = 2
Set-Location $root
$clock = [Diagnostics.Stopwatch]::StartNew()

function Run($label, [scriptblock]$cmd) {
    Write-Host "==> $label"
    & $cmd 2>&1 | ForEach-Object { "$_" } | Tee-Object -Variable out | Out-Host
    $script:log += $out
    if ($LASTEXITCODE -ne 0) { Write-Host "FAILED: $label"; $script:failed = $true }
}

# Machine-wide build slots: a lock file held open is released when its process dies.
function Enter-BuildSlot {
    $dir = Join-Path $env:LOCALAPPDATA 'tstack'
    New-Item -ItemType Directory -Force $dir | Out-Null
    $announced = $false
    while ($true) {
        foreach ($i in 0..($slots - 1)) {
            try {
                return [IO.File]::Open("$dir\build-slot-$i.lock", 'OpenOrCreate', 'ReadWrite', 'None')
            } catch [IO.IOException] { }
        }
        if (-not $announced) { Write-Host "waiting for a build slot ($slots in use)"; $announced = $true }
        Start-Sleep -Seconds 2
    }
}

# Affected crates: owners of changed files, then reverse path-dependents (dev-deps included).
$changed = @(git diff --name-only "$Base...HEAD"; git diff --name-only HEAD; git ls-files -o --exclude-standard) |
    Where-Object { $_ } | Sort-Object -Unique
$meta = cargo metadata --no-deps --format-version 1 | ConvertFrom-Json
$pkgs = $meta.packages | ForEach-Object {
    [pscustomobject]@{ Name = $_.name; Dir = (Split-Path $_.manifest_path -Parent).Replace('\', '/').TrimEnd('/') + '/'; Deps = @($_.dependencies | Where-Object path | ForEach-Object name) }
}
$prefix = ($root.Replace('\', '/').TrimEnd('/')) + '/'
$full = [bool]$Full -or [bool]($changed | Where-Object { $_ -match '^(Cargo\.(toml|lock)|rust-toolchain\.toml|clippy\.toml|rustfmt\.toml|deny\.toml|\.cargo/.*|\.config/nextest\.toml|scripts/test\.ps1)$' })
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

# Environment for this process only.
$env:CARGO_BUILD_JOBS = $jobs
$env:CARGO_INCREMENTAL = '0'
if (Get-Command sccache -ErrorAction Ignore) { $env:RUSTC_WRAPPER = 'sccache' }
$lld = Join-Path (rustc --print sysroot) 'lib/rustlib/x86_64-pc-windows-msvc/bin/rust-lld.exe'
$linker = 'default'
if (Test-Path $lld) {
    $probe = Join-Path ([IO.Path]::GetTempPath()) "lld-probe-$PID"
    New-Item -ItemType Directory -Force $probe | Out-Null
    'fn main() {}' | Set-Content "$probe/p.rs"
    rustc -C linker=$lld -o "$probe/p.exe" "$probe/p.rs" 2>$null
    if ($LASTEXITCODE -eq 0) { $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER = $lld; $linker = 'rust-lld' }
    Remove-Item -Recurse -Force $probe -ErrorAction Ignore
}
Write-Host "linker: $linker; sccache: $([bool]$env:RUSTC_WRAPPER); jobs: $jobs"

$log = @(); $failed = $false
Run 'fmt' { cargo fmt --all -- --check }
$slot = Enter-BuildSlot
try {
    Run 'clippy' { cargo clippy --locked @scope @features --all-targets -- -D warnings }
    Run 'build tests' { cargo nextest run --locked @scope @features --lib --tests --no-run }
} finally { $slot.Dispose() }
# Each test is its own process; opening a GPU device in each stalls the driver past the timeout.
# Views under test draw on the CPU; tests that check the GPU open it themselves (group `gpu`).
# Restored after, so an app run later from this shell still picks the GPU.
$renderers = 'GRAPHITE_CANVAS_RASTERIZER', 'GRAPHITE_3D_RENDERER'
$saved = $renderers | ForEach-Object { [Environment]::GetEnvironmentVariable($_) }
$renderers | ForEach-Object { [Environment]::SetEnvironmentVariable($_, 'cpu') }
try {
    if (-not $failed) { Run 'nextest' { cargo nextest run --locked @scope @features --lib --tests --no-tests=pass } }
} finally { foreach ($i in 0..1) { [Environment]::SetEnvironmentVariable($renderers[$i], $saved[$i]) } }

$slow = @($log | Where-Object { $_ -match '\bSLOW\b' } | ForEach-Object { $_ -replace '\[> [\d.]+s\]', '[>2s]' } | Sort-Object -Unique)
$slow | ForEach-Object { Write-Host $_ }
if ($env:RUSTC_WRAPPER) { sccache --show-stats | Select-String '^Compile requests +\d|^Cache hits +\d|^Cache misses +\d|^Cache hits rate' | ForEach-Object { Write-Host $_ } }
Write-Host ("wall time: {0:n1} s; slow: {1}; {2}" -f $clock.Elapsed.TotalSeconds, $slow.Count, $(if ($failed) { 'FAILED' } else { 'ok' }))
exit [int]$failed
