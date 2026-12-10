<#
.SYNOPSIS
Checks the optional Open CASCADE adapter, crates/graphite-ui-occt, which the
workspace leaves out: format, clippy and tests against a prebuilt OCCT 8.0.
Windows only.

.DESCRIPTION
With -Install it first downloads the official Open CASCADE 8.0.2 Windows build
and the third-party DLLs its libraries load (about 250 MB, LGPL-2.1 and their
own licences) from the project's GitHub release into -Root. Cargo itself never
downloads or builds OCCT.
#>
param(
    [switch]$Install,
    [string]$Root = $(if ($env:OCCT_ROOT) { $env:OCCT_ROOT }
        else { Join-Path $env:LOCALAPPDATA 'graphite-ui\opencascade-8.0.2-vc14-64' })
)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
# Windows' own bsdtar, not a GNU tar from Git that reads C: as a host.
$tar = Join-Path $env:SystemRoot 'System32/tar.exe'
$release = 'https://github.com/Open-Cascade-SAS/OCCT/releases/download/V8_0_2'
# What TKernel, TKService and the libraries above them load at run time.
$runtime = 'tbb-2021.13.0-x64/bin/tbb12.dll', 'jemalloc-vc14-64/bin/jemalloc.dll',
    'freetype-2.13.3-x64/bin/freetype.dll', 'freeimage-3.18.0-x64/bin/FreeImage.dll',
    'openvr-1.14.15-64/bin/win64/openvr_api.dll', 'ffmpeg-3.3.4-64/bin/*.dll'

function Expand-Nested([string]$Zip, [string]$Into) {
    # Each release asset is a zip holding one more zip.
    $outer = Join-Path $Into 'outer'
    New-Item -ItemType Directory -Force $outer | Out-Null
    & $tar -xf $Zip -C $outer
    Get-ChildItem $outer -Filter *.zip | ForEach-Object { & $tar -xf $_.FullName -C $Into }
    Remove-Item -Recurse -Force $outer
}

if ($Install) {
    $work = Join-Path ([IO.Path]::GetTempPath()) "graphite-occt-$PID"
    New-Item -ItemType Directory -Force $work | Out-Null
    try {
        foreach ($asset in 'opencascade-release-no-pch.zip', '3rdparty-vc14-64.zip') {
            Write-Host "Downloading $asset"
            Invoke-WebRequest "$release/$asset" -OutFile (Join-Path $work $asset) -UseBasicParsing
            Expand-Nested (Join-Path $work $asset) $work
        }
        New-Item -ItemType Directory -Force (Split-Path -Parent $Root) | Out-Null
        if (Test-Path $Root) { Remove-Item -Recurse -Force $Root }
        Move-Item (Join-Path $work 'opencascade-8.0.2-vc14-64') $Root
        foreach ($dll in $runtime) {
            Copy-Item (Join-Path $work "3rdparty-vc14-64/$dll") (Join-Path $Root 'win64/vc14/bin')
        }
    }
    finally { Remove-Item -Recurse -Force $work -ErrorAction SilentlyContinue }
}

$bin = @('win64/vc14/bin', 'bin', 'installed/x64-windows/bin') |
    ForEach-Object { Join-Path $Root $_ } | Where-Object { Test-Path (Join-Path $_ 'TKernel.dll') } |
    Select-Object -First 1
if (-not $bin) { throw "No Open CASCADE at $Root; run scripts/occt.ps1 -Install or set OCCT_ROOT." }
$env:OCCT_ROOT = $Root
$env:PATH = "$bin;$env:PATH"
$manifest = Join-Path (Split-Path -Parent $PSScriptRoot) 'crates/graphite-ui-occt/Cargo.toml'
cargo fmt --manifest-path $manifest -- --check
if ($LASTEXITCODE -ne 0) { throw 'The adapter is not formatted.' }
cargo clippy --locked --manifest-path $manifest --all-targets -- -D warnings
if ($LASTEXITCODE -ne 0) { throw 'Clippy failed on the adapter.' }
cargo test --locked --manifest-path $manifest
if ($LASTEXITCODE -ne 0) { throw 'The adapter tests failed.' }
