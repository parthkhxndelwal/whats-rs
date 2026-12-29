# Assembles the complete license/notice bundle for the staged desktop sources
# and the files the root notices link to (used by packaging/package-desktop.ps1).
# Root README.md is included for the unofficial-client/WhatsApp trademark
# disclaimer; links to packaged notice files stay relative and repository-only
# links in that README are rewritten to public GitHub URLs.
#
# Usage:
#   pwsh -NoProfile -File packaging\desktop-notices.ps1 [-OutputDirectory <dir>]
[CmdletBinding()]
param(
    [string]$OutputDirectory,
    [string]$RepositoryRoot
)

$ErrorActionPreference = 'Stop'

function Get-RepoRelativePath {
    param(
        [Parameter(Mandatory = $true)][string]$Root,
        [Parameter(Mandatory = $true)][string]$Path
    )
    $rootTrimmed = $Root.TrimEnd([char[]]@('\', '/'))
    $full = [System.IO.Path]::GetFullPath($Path)
    $prefix = $rootTrimmed + [System.IO.Path]::DirectorySeparatorChar
    if (-not $full.StartsWith($prefix, [System.StringComparison]::OrdinalIgnoreCase)) {
        throw "Path is outside repository root: $Path"
    }
    return ($full.Substring($prefix.Length)) -replace '\\', '/'
}

if (-not $RepositoryRoot) {
    $RepositoryRoot = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
}
$RepositoryRoot = [System.IO.Path]::GetFullPath($RepositoryRoot)

if (-not $OutputDirectory) {
    $OutputDirectory = Join-Path $RepositoryRoot 'target/desktop-notices'
}
$OutputDirectory = [System.IO.Path]::GetFullPath($OutputDirectory)

$repoTrimmed = $RepositoryRoot.TrimEnd([char[]]@('\', '/'))
$outTrimmed = $OutputDirectory.TrimEnd([char[]]@('\', '/'))
$outRoot = [System.IO.Path]::GetPathRoot($OutputDirectory).TrimEnd([char[]]@('\', '/'))
if ($outTrimmed -eq $repoTrimmed -or $outTrimmed -eq $outRoot) {
    throw "Refusing to use the repository root or filesystem root as output: $OutputDirectory"
}

if (-not (Test-Path -LiteralPath $RepositoryRoot -PathType Container)) {
    throw "Repository root not found: $RepositoryRoot"
}

$required = @(
    'LICENSE',
    'README.md',
    'THIRD_PARTY_NOTICES.md',
    'UPSTREAM.md',
    'desktop/assets/fonts/Roboto-OFL.txt',
    'desktop/LICENSE',
    'desktop/assets/icons/APACHE-2.0.txt',
    'desktop/THIRD-PARTY-NOTICES.md',
    'desktop/Cargo.lock'
)

$files = [System.Collections.Generic.List[string]]::new()
foreach ($relative in $required) {
    $full = Join-Path $RepositoryRoot $relative
    if (-not (Test-Path -LiteralPath $full -PathType Leaf)) {
        throw "Required notice file is missing: $relative"
    }
    $files.Add($relative)
}

$licenseDirectory = Join-Path $RepositoryRoot 'licenses'
if (-not (Test-Path -LiteralPath $licenseDirectory -PathType Container)) {
    throw 'Required license directory is missing: licenses'
}
foreach ($file in Get-ChildItem -LiteralPath $licenseDirectory -File -Recurse) {
    $relative = Get-RepoRelativePath -Root $RepositoryRoot -Path $file.FullName
    $files.Add($relative)
}

$desktopAssets = Join-Path $RepositoryRoot 'desktop/assets'
if (-not (Test-Path -LiteralPath $desktopAssets -PathType Container)) {
    throw 'Desktop assets directory is missing: desktop/assets'
}
foreach ($file in Get-ChildItem -LiteralPath $desktopAssets -File -Recurse) {
    if ($file.Name -match '(^|[-_.])(LICENSE|LICENCE|COPYING|NOTICE)(\..*)?$' -or
        $file.Name -in @('README.md', 'SOURCES.md')) {
        $relative = Get-RepoRelativePath -Root $RepositoryRoot -Path $file.FullName
        $files.Add($relative)
    }
}

$files = @($files | Sort-Object -Unique)

if (Test-Path -LiteralPath $OutputDirectory) {
    Remove-Item -LiteralPath $OutputDirectory -Recurse -Force
}
New-Item -ItemType Directory -Force -Path $OutputDirectory | Out-Null

foreach ($relative in $files) {
    $source = Join-Path $RepositoryRoot $relative
    $destination = Join-Path $OutputDirectory $relative
    $parent = Split-Path -Parent $destination
    if (-not (Test-Path -LiteralPath $parent -PathType Container)) {
        New-Item -ItemType Directory -Force -Path $parent | Out-Null
    }
    Copy-Item -LiteralPath $source -Destination $destination
}

# Packaged Markdown files can carry repository-wide links that are not part of
# the notice bundle (root README.md documents the whole project). Keep links to
# packaged files (including all notice/license files) relative, and rewrite
# links whose target exists only in the repository to public GitHub URLs so the
# packaged documents have no dangling relative paths. Missing targets in both
# bundle and repository are rejected; every remaining relative link is then
# validated by the link checker below.
$repositoryUrl = 'https://github.com/parthkhxndelwal/whats-rs'
$repoRootTrimmed = $RepositoryRoot.TrimEnd([char[]]@('\', '/'))
$linkPattern = [regex]'\]\(([^)\r\n]+)\)'
foreach ($markdown in Get-ChildItem -LiteralPath $OutputDirectory -File -Recurse -Filter *.md) {
    $markdownRelative = Get-RepoRelativePath -Root $OutputDirectory -Path $markdown.FullName
    $markdownDirectoryRelative = [System.IO.Path]::GetRelativePath($OutputDirectory, $markdown.DirectoryName)
    $repoBase = if ($markdownDirectoryRelative -eq '.') {
        $RepositoryRoot
    } else {
        Join-Path $RepositoryRoot $markdownDirectoryRelative
    }
    $linkText = [System.IO.File]::ReadAllText($markdown.FullName)
    $builder = [System.Text.StringBuilder]::new()
    $lastIndex = 0
    $changed = $false
    foreach ($match in $linkPattern.Matches($linkText)) {
        [void]$builder.Append($linkText.Substring($lastIndex, $match.Index - $lastIndex))
        $inside = $match.Groups[1].Value.Trim()
        $target = $inside
        $title = ''
        if ($inside -match '^(\S+)(\s+.*)$') {
            $target = $Matches[1]
            $title = $Matches[2]
        }
        if ($target -match '^(https?://|mailto:|#)') {
            [void]$builder.Append($match.Value)
            $lastIndex = $match.Index + $match.Length
            continue
        }
        $pathPart = ($target -split '#', 2)[0]
        if (-not $pathPart) {
            [void]$builder.Append($match.Value)
            $lastIndex = $match.Index + $match.Length
            continue
        }
        $unescaped = [System.Uri]::UnescapeDataString($pathPart)
        $bundleCandidate = [System.IO.Path]::GetFullPath((Join-Path $markdown.DirectoryName $unescaped))
        if (Test-Path -LiteralPath $bundleCandidate) {
            [void]$builder.Append($match.Value)
            $lastIndex = $match.Index + $match.Length
            continue
        }
        $repoCandidate = [System.IO.Path]::GetFullPath((Join-Path $repoBase $unescaped))
        if (-not $repoCandidate.StartsWith($repoRootTrimmed + [System.IO.Path]::DirectorySeparatorChar, [System.StringComparison]::OrdinalIgnoreCase)) {
            throw "${markdownRelative}: relative link escapes repository root: $target"
        }
        if (-not (Test-Path -LiteralPath $repoCandidate)) {
            throw "${markdownRelative}: relative link target not found in bundle or repository: $target"
        }
        $repoRelative = ([System.IO.Path]::GetRelativePath($RepositoryRoot, $repoCandidate)) -replace '\\', '/'
        $kind = if (Test-Path -LiteralPath $repoCandidate -PathType Container) { 'tree' } else { 'blob' }
        $anchor = if ($target.Contains('#')) { $target.Substring($target.IndexOf('#')) } else { '' }
        $rewrittenTarget = "$repositoryUrl/$kind/main/$repoRelative$anchor"
        [void]$builder.Append("]($rewrittenTarget$title)")
        $changed = $true
        $lastIndex = $match.Index + $match.Length
    }
    [void]$builder.Append($linkText.Substring($lastIndex))
    if ($changed) {
        [System.IO.File]::WriteAllText($markdown.FullName, $builder.ToString(), [System.Text.UTF8Encoding]::new($false))
    }
}

# Check every relative Markdown link in the bundled documents resolves inside
# the bundle, so a future package can ship this directory without dangling paths.
$linkPattern = [regex]'\]\(([^)\r\n]+)\)'
$brokenLinks = [System.Collections.Generic.List[string]]::new()
foreach ($markdown in Get-ChildItem -LiteralPath $OutputDirectory -File -Recurse -Filter *.md) {
    $text = Get-Content -LiteralPath $markdown.FullName -Raw
    foreach ($match in $linkPattern.Matches($text)) {
        $target = $match.Groups[1].Value.Trim()
        if ($target -match '^(\S+)(\s+.*)?$') {
            $target = $Matches[1]
        }
        if ($target -match '^(https?://|mailto:|#)') {
            continue
        }
        $pathPart = ($target -split '#', 2)[0]
        if (-not $pathPart) {
            continue
        }
        $pathPart = [System.Uri]::UnescapeDataString($pathPart)
        $candidate = [System.IO.Path]::GetFullPath((Join-Path $markdown.DirectoryName $pathPart))
        if (-not (Test-Path -LiteralPath $candidate)) {
            $markdownRelative = Get-RepoRelativePath -Root $OutputDirectory -Path $markdown.FullName
            $brokenLinks.Add("$markdownRelative -> $target")
        }
    }
}
if ($brokenLinks.Count -gt 0) {
    throw ("Bundle has unresolved relative links:`n" + ($brokenLinks -join "`n"))
}

Write-Output "Assembled desktop notices bundle in $OutputDirectory ($($files.Count) files)."
