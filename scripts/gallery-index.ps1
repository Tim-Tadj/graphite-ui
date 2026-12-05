# Reads the gallery's pages and openable overlays from its source, for the
# capture and documentation scripts. Dot-source it, then call Get-GalleryIndex.

function ConvertTo-Slug([string]$Title) {
    ($Title.ToLowerInvariant() -replace '[^a-z0-9]+', '-').Trim('-')
}

function Get-GalleryIndex {
    $root = Split-Path -Parent $PSScriptRoot
    $source = Get-Content -Raw (Join-Path $root 'crates/graphite-ui/src/gallery/mod.rs')
    $numbers = @{}
    foreach ($const in [regex]::Matches($source, 'const ([A-Z_]+): usize = (\d+);')) {
        $numbers[$const.Groups[1].Value] = [int]$const.Groups[2].Value
    }
    $resolve = { param($token) if ($token -match '^\d+$') { [int]$token } else { $numbers[$token] } }
    $block = { param($name) [regex]::Match($source, "(?s)const $name\b.*?\n\];").Value }
    $entry = '\((\w+), "([^"]+)"\)'
    $pages = foreach ($page in [regex]::Matches((& $block 'CATEGORIES'), $entry)) {
        [pscustomobject]@{
            Index = & $resolve $page.Groups[1].Value
            Title = $page.Groups[2].Value
            Slug  = ConvertTo-Slug $page.Groups[2].Value
        }
    }
    $overlays = foreach ($overlay in [regex]::Matches((& $block 'OVERLAYS'), '\("([a-z-]+)", (\w+)\)')) {
        [pscustomobject]@{
            Name = $overlay.Groups[1].Value
            Page = & $resolve $overlay.Groups[2].Value
        }
    }
    if ($pages.Count -ne $numbers['PAGES'] -or -not $overlays) {
        throw "Could not read the gallery pages and overlays from $root"
    }
    [pscustomobject]@{ Pages = @($pages | Sort-Object Index); Overlays = @($overlays) }
}
