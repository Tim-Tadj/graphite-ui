<#
.SYNOPSIS
Build slots, environment and warm shared target dirs for test.ps1 and the capture scripts.
Dot-source it. See docs/testing.md.
#>
$BuildSlots = 3; $BuildJobs = 7

# Environment for this process only. Returns the linker in use.
function Set-BuildEnv {
    $env:CARGO_BUILD_JOBS = $BuildJobs
    $env:CARGO_INCREMENTAL = '0'
    if (Get-Command sccache -ErrorAction Ignore) { $env:RUSTC_WRAPPER = 'sccache' }
    $lld = Join-Path (rustc --print sysroot) 'lib/rustlib/x86_64-pc-windows-msvc/bin/rust-lld.exe'
    if (-not (Test-Path $lld)) { return 'default' }
    $probe = Join-Path ([IO.Path]::GetTempPath()) "lld-probe-$PID"
    New-Item -ItemType Directory -Force $probe | Out-Null
    'fn main() {}' | Set-Content "$probe/p.rs"
    rustc -C linker=$lld -o "$probe/p.exe" "$probe/p.rs" 2>$null
    $ok = $LASTEXITCODE -eq 0
    Remove-Item -Recurse -Force $probe -ErrorAction Ignore
    if (-not $ok) { return 'default' }
    $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER = $lld
    'rust-lld'
}

# Machine-wide build slots: a lock file held open is released when its process dies.
function Enter-BuildSlot {
    $dir = Join-Path $env:LOCALAPPDATA 'tstack'
    New-Item -ItemType Directory -Force $dir | Out-Null
    $announced = $false
    while ($true) {
        foreach ($i in 0..($BuildSlots - 1)) {
            try { return [IO.File]::Open("$dir\build-slot-$i.lock", 'OpenOrCreate', 'ReadWrite', 'None') } catch [IO.IOException] { }
        }
        if (-not $announced) { Write-Host "waiting for a build slot ($BuildSlots in use)"; $announced = $true }
        Start-Sleep -Seconds 2
    }
}

# git in a worktree on exFAT (no ownership) without changing global config.
function Invoke-Git([string]$Root) { git -C $Root -c "safe.directory=$($Root.Replace('\', '/'))" @args }

# Git blob id of every tracked and untracked file, by repo-relative path.
function Get-SourceState([string]$Root) {
    $encoding = [Console]::OutputEncoding
    [Console]::OutputEncoding = New-Object Text.UTF8Encoding $false
    try {
        $state = @{}
        foreach ($entry in ((Invoke-Git $Root ls-files -s -z) -join '') -split "`0") {
            if ($entry) { $meta, $path = $entry -split "`t", 2; $state[$path] = ($meta -split ' ')[1] }
        }
        $dirty = @(((Invoke-Git $Root diff --name-only -z) + (Invoke-Git $Root ls-files -o --exclude-standard -z)) -join '' -split "`0" | Where-Object { $_ })
        $present = @($dirty | Where-Object { Test-Path -LiteralPath (Join-Path $Root $_) -PathType Leaf })
        $dirty | Where-Object { $present -notcontains $_ } | ForEach-Object { $state.Remove($_) }
        if ($present) {
            for ($i = 0; $i -lt $present.Count; $i += 100) {
                $chunk = @($present[$i..([Math]::Min($i + 99, $present.Count - 1))])
                $ids = @(Invoke-Git $Root hash-object -- @chunk)
                for ($j = 0; $j -lt $chunk.Count; $j++) { $state[$chunk[$j]] = $ids[$j] }
            }
        }
        $state
    } finally { [Console]::OutputEncoding = $encoding }
}

# A warm target dir shared by every worktree of this repo, held until the lock is disposed.
# Builds run from a junction to the worktree, so paths, CARGO_MANIFEST_DIR and fingerprints
# match across worktrees. Cargo trusts mtimes, so a file whose content differs from any build
# that may still be in the dir is touched. The dir last used by this worktree is preferred.
function Enter-TargetDir([string]$Root) {
    $Root = [IO.Path]::GetFullPath($Root).TrimEnd('\', '/')
    if (-not (Test-Path -LiteralPath "$Root\Cargo.toml" -PathType Leaf)) { throw "not a cargo worktree: $Root" }
    $common = Invoke-Git $Root rev-parse --path-format=absolute --git-common-dir
    $base = Join-Path $env:LOCALAPPDATA "tstack\target\$(Split-Path -Leaf (Split-Path -Parent $common))"
    New-Item -ItemType Directory -Force $base | Out-Null
    $announced = $false; $lock = $null
    while (-not $lock) {
        $order = 0..$BuildSlots | Sort-Object `
            { $j = Get-Item -LiteralPath "$base\src-$_" -ErrorAction Ignore; -not ($j -and @($j.Target)[0] -eq $Root) },
            { -not (Test-Path "$base\dir-$_\tstack-sources.txt") },
            { (Get-Item "$base\dir-$_\tstack-sources.txt" -ErrorAction Ignore).LastWriteTimeUtc }
        foreach ($i in $order) {
            try { $lock = [IO.File]::Open("$base\dir-$i.lock", 'OpenOrCreate', 'ReadWrite', 'None'); break } catch [IO.IOException] { }
        }
        if (-not $lock) {
            if (-not $announced) { Write-Host 'waiting for a shared target dir'; $announced = $true }
            Start-Sleep -Seconds 2
        }
    }
    $dir = "$base\dir-$i"; $src = "$base\src-$i"; $file = "$dir\tstack-sources.txt"
    $junction = Get-Item -LiteralPath $src -ErrorAction Ignore
    if (-not ($junction -and @($junction.Target)[0] -eq $Root)) {
        if ($junction) { cmd /c rmdir "$src" | Out-Null }
        cmd /c mklink /J "$src" "$Root" | Out-Null
        if (-not (Test-Path -LiteralPath "$src\Cargo.toml")) { throw "could not link $src to $Root" }
    }
    New-Item -ItemType Directory -Force $dir | Out-Null
    $now = Get-SourceState $Root
    $lines = @(if (Test-Path $file) { [IO.File]::ReadAllLines($file) })
    $touched = @{}
    foreach ($line in $lines) {
        $id, $path = $line -split ' ', 2
        if ($now.ContainsKey($path) -and $now[$path] -ne $id -and -not $touched[$path]) {
            try { [IO.File]::SetLastWriteTimeUtc((Join-Path $Root $path), [DateTime]::UtcNow) } catch { Write-Warning "could not touch $path" }
            $touched[$path] = $true
        }
    }
    $current = [string[]]@($now.GetEnumerator() | ForEach-Object { "$($_.Value) $($_.Key)" })
    [IO.File]::WriteAllLines($file, [string[]]@($lines + $current | Sort-Object -Unique))
    Write-Host "target: $dir ($($touched.Count) files touched)"
    [pscustomobject]@{ Dir = $dir; Src = $src; Lock = $lock; State = $file; Current = $current }
}

# After a build that succeeded: the dir holds only what this worktree built.
function Complete-TargetDir($Target) { [IO.File]::WriteAllLines($Target.State, $Target.Current) }
