<#
.SYNOPSIS
Fails when the documentation breaks its own rules: a file over its line limit,
a relative link or image that does not resolve, a gallery page or overlay
without screenshots, or a component exported from the graphite_ui,
graphite_ui_3d, graphite_ui_canvas, graphite_ui_media or graphite_ui_view
crate root that no docs/components page names.
#>
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'gallery-index.ps1')
$root = Split-Path -Parent $PSScriptRoot
$problems = New-Object System.Collections.Generic.List[string]

# Re-exports that are not components: the Kit, its input action and the vector maths.
$ignoredExports = @('gpui_kit', 'Escape', 'glam')
$shortLimit = 60
$limit = 120

Push-Location $root
try {
    $docs = @(git ls-files --cached --others --exclude-standard -- '*.md' 'llms.txt') |
        Where-Object { Test-Path $_ } | Sort-Object -Unique
}
finally { Pop-Location }
if (-not $docs) { throw 'Found no documentation; is git available?' }

function Get-Prose([string]$Path) {
    # The text outside fenced code blocks, where links and code spans are read.
    $fenced = $false
    $kept = foreach ($line in [System.IO.File]::ReadAllLines($Path)) {
        if ($line -match '^\s*```') { $fenced = -not $fenced; continue }
        if (-not $fenced) { $line }
    }
    $kept -join "`n"
}

function Get-CodeWords([string[]]$Paths) {
    # Every identifier written in a code span of these files.
    $words = New-Object System.Collections.Generic.HashSet[string]
    foreach ($path in $Paths) {
        foreach ($span in [regex]::Matches((Get-Prose $path), '`([^`\n]+)`')) {
            foreach ($word in [regex]::Matches($span.Groups[1].Value, '[A-Za-z_][A-Za-z0-9_]*')) {
                [void]$words.Add($word.Value)
            }
        }
    }
    , $words
}

$linked = New-Object System.Collections.Generic.HashSet[string]
foreach ($doc in $docs) {
    $path = Join-Path $root $doc
    $lines = [System.IO.File]::ReadAllLines($path).Count
    $allowed = if ((Split-Path -Leaf $doc) -in 'README.md', 'AGENTS.md') { $shortLimit }
        else { $limit }
    if ($lines -gt $allowed) { $problems.Add("$doc has $lines lines; the limit is $allowed") }

    foreach ($link in [regex]::Matches((Get-Prose $path), '\]\(([^)\s]+)\)')) {
        $target = $link.Groups[1].Value
        if ($target -match '^(https?:|mailto:|#)') { continue }
        $file = Join-Path (Split-Path -Parent $path) ($target -replace '#.*$', '')
        if (Test-Path $file) { [void]$linked.Add((Resolve-Path $file).Path) }
        else { $problems.Add("$doc links to $target, which does not exist") }
    }
}

$gallery = Get-GalleryIndex
$shots = @($gallery.Pages | ForEach-Object { "gallery/$($_.Slug)" })
$shots += @($gallery.Overlays | ForEach-Object { "gallery/overlay-$($_.Name)" })
$shots += 'viewport', 'player', 'canvas', 'canvas-rotated', 'sheets'
$shots += 'select', 'box', 'move', 'reshape', 'snap', 'edit', 'draw', 'measure' | ForEach-Object { "canvas-$_" }
foreach ($shot in $shots) {
    foreach ($theme in 'light', 'dark') {
        $image = Join-Path $root "docs/images/$shot-$theme.png"
        if (-not (Test-Path $image)) { $problems.Add("docs/images/$shot-$theme.png is missing; run scripts/capture-gallery.ps1") }
        elseif ($theme -eq 'light' -and -not $linked.Contains((Resolve-Path $image).Path)) {
            $problems.Add("docs/images/$shot-light.png is shown by no document")
        }
    }
}

function Get-Exports([string]$Crate, [int]$Minimum) {
    # The names a crate root re-exports with `pub use`, which are its components.
    $library = Get-Content -Raw (Join-Path $root "crates/$Crate/src/lib.rs")
    $names = foreach ($use in [regex]::Matches($library, '(?ms)^pub use ([^;]+);')) {
        $list = $use.Groups[1].Value -replace '(?s)^.*\{(.*)\}.*$', '$1'
        foreach ($name in $list -split ',') { ($name.Trim() -split '::')[-1] }
    }
    $names = @($names | Where-Object { $_ -and $_ -ne 'self' -and $ignoredExports -notcontains $_ } | Sort-Object -Unique)
    if ($names.Count -lt $Minimum) { throw "Read only $($names.Count) exports from $Crate" }
    , $names
}

$exports = @((Get-Exports 'graphite-ui' 100) + (Get-Exports 'graphite-ui-3d' 40) + (Get-Exports 'graphite-ui-canvas' 60) + (Get-Exports 'graphite-ui-media' 8) + (Get-Exports 'graphite-ui-view' 60) | Sort-Object -Unique)
$catalogue = Get-CodeWords @(Get-ChildItem (Join-Path $root 'docs/components') -Filter *.md | ForEach-Object FullName)
foreach ($name in $exports) {
    if (-not $catalogue.Contains($name)) { $problems.Add("$name is exported but in no docs/components page") }
}

if ($problems.Count) {
    $problems | ForEach-Object { Write-Host "error: $_" }
    throw "$($problems.Count) documentation problem(s)"
}
Write-Host "Documentation is consistent: $($docs.Count) files, $($shots.Count * 2) screenshots, $($exports.Count) exports."
