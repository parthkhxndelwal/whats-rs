# Assembles desktop Rust/Cargo crate notices for the locked Windows x64 graph.
# Offline-only: reads locked Cargo metadata/tree, local Cargo caches and the
# verified upstream notice corpus in docs/desktop-licenses/. Does not build,
# execute package code, call the network, modify the repository, commit or publish.
#
# The output contains:
#   CRATE-NOTICES.md          generated index of crate notices, explicit gaps and shipped disclosures
#   DISCLOSURES.md            shipped patent/attribution/provenance disclosures (not legal clearance)
#   SOURCE-AVAILABILITY.md    MPL-2.0 source availability notice
#   manifest.json             structured manifest with per-package notices, gaps and disclosures
#   manifest.csv              one-row-per-package manifest summary
#   licenses/                 cached/upstream/supplemental license texts per crate
#   MPL-SOURCES/              exact locked MPL-2.0 .crate archives + extracted sources
#
# Default output is a new directory under the OS temp directory. Pass
# -OutputDirectory to choose a new (or empty) output directory.
#
# Usage:
#   pwsh -NoProfile -File packaging/desktop-crate-notices.ps1 [-OutputDirectory <dir>]
#   pwsh -NoProfile -File packaging/desktop-crate-notices.ps1 [-FailOnGaps]
#Requires -Version 7.0
[CmdletBinding()]
param(
    [string]$OutputDirectory,
    [string]$RepositoryRoot,
    [string]$CargoPath,
    [switch]$FailOnGaps
)

$ErrorActionPreference = 'Stop'

$script:RepoRoot = if ($RepositoryRoot) {
    [System.IO.Path]::GetFullPath($RepositoryRoot)
} else {
    [System.IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
}
$script:DesktopDir = Join-Path $script:RepoRoot 'desktop'
$script:SupportDir = Join-Path $script:RepoRoot 'docs\desktop-licenses'
$script:SupportManifestPath = Join-Path $script:SupportDir 'upstream-sources.json'

if (-not $CargoPath) {
    $CargoPath = Join-Path $HOME '.cargo\bin\cargo.exe'
}
$CargoPath = [System.IO.Path]::GetFullPath($CargoPath)

if (-not (Test-Path -LiteralPath $CargoPath -PathType Leaf)) {
    throw "Cargo executable not found: $CargoPath"
}
if (-not (Test-Path -LiteralPath (Join-Path $script:DesktopDir 'Cargo.toml') -PathType Leaf)) {
    throw "Desktop Cargo.toml not found: $($script:DesktopDir)"
}
if (-not (Test-Path -LiteralPath (Join-Path $script:DesktopDir 'Cargo.lock') -PathType Leaf)) {
    throw "Desktop Cargo.lock not found: $($script:DesktopDir)"
}
if (-not (Test-Path -LiteralPath $script:SupportManifestPath -PathType Leaf)) {
    throw "Support manifest not found: $script:SupportManifestPath"
}

if (-not $OutputDirectory) {
    $OutputDirectory = Join-Path ([System.IO.Path]::GetTempPath()) ('whats-rs-desktop-crate-notices-' + [guid]::NewGuid().ToString('N'))
    $OutputDirectory = [System.IO.Path]::GetFullPath($OutputDirectory)
} else {
    $OutputDirectory = [System.IO.Path]::GetFullPath($OutputDirectory, (Get-Location).ProviderPath)
}

$repoTrimmed = $script:RepoRoot.TrimEnd([char[]]@('\', '/'))
$outTrimmed = $OutputDirectory.TrimEnd([char[]]@('\', '/'))
$outRoot = [System.IO.Path]::GetPathRoot($OutputDirectory).TrimEnd([char[]]@('\', '/'))
if ($outTrimmed -eq $repoTrimmed -or $outTrimmed -eq $outRoot) {
    throw "Refusing to use the repository root or filesystem root as output: $OutputDirectory"
}
if (Test-Path -LiteralPath $OutputDirectory) {
    if (-not (Test-Path -LiteralPath $OutputDirectory -PathType Container)) {
        throw "Output path exists and is not a directory: $OutputDirectory"
    }
    $existing = @(Get-ChildItem -LiteralPath $OutputDirectory -Force)
    if ($existing.Count -gt 0) {
        throw "Output directory must be new or empty (refusing to overwrite): $OutputDirectory"
    }
} else {
    New-Item -ItemType Directory -Force -Path $OutputDirectory | Out-Null
}

function Invoke-ProcessCapture {
    param(
        [Parameter(Mandatory = $true)][string]$FilePath,
        [Parameter(Mandatory = $true)][string[]]$Arguments,
        [Parameter(Mandatory = $true)][string]$WorkingDirectory
    )
    $psi = [System.Diagnostics.ProcessStartInfo]::new()
    $psi.FileName = $FilePath
    $psi.WorkingDirectory = $WorkingDirectory
    $psi.UseShellExecute = $false
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.StandardOutputEncoding = [System.Text.UTF8Encoding]::new($false)
    $psi.StandardErrorEncoding = [System.Text.UTF8Encoding]::new($false)
    foreach ($argument in $Arguments) {
        [void]$psi.ArgumentList.Add($argument)
    }
    $process = [System.Diagnostics.Process]::Start($psi)
    $stdoutTask = $process.StandardOutput.ReadToEndAsync()
    $stderrTask = $process.StandardError.ReadToEndAsync()
    $process.WaitForExit()
    $stdout = $stdoutTask.GetAwaiter().GetResult()
    $stderr = $stderrTask.GetAwaiter().GetResult()
    if ($process.ExitCode -ne 0) {
        throw "Command failed with exit code $($process.ExitCode): $FilePath $($Arguments -join ' ')`n$stderr"
    }
    return $stdout
}

function Get-BytesSha256 {
    param([Parameter(Mandatory = $true)][byte[]]$Bytes)
    return ([System.Security.Cryptography.SHA256]::HashData($Bytes) | ForEach-Object { $_.ToString('x2') }) -join ''
}

function Get-FileSha256 {
    param([Parameter(Mandatory = $true)][string]$Path)
    return (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant()
}

function Get-SafeRelativePath {
    param(
        [Parameter(Mandatory = $true)][string]$RelativePath,
        [Parameter(Mandatory = $true)][string]$Label
    )
    if ([string]::IsNullOrWhiteSpace($RelativePath)) { throw "$Label is empty." }
    $normalized = $RelativePath -replace '\\', '/'
    if ($normalized.StartsWith('/') -or [System.IO.Path]::IsPathRooted($normalized)) {
        throw "$Label must be relative: $RelativePath"
    }
    $segments = $normalized -split '/'
    foreach ($segment in $segments) {
        if ($segment -in @('', '.', '..')) { throw "$Label has invalid segment: $RelativePath" }
        if ($segment.IndexOfAny([char[]]@('<', '>', ':', '"', '|', '?', '*')) -ge 0) {
            throw "$Label has invalid characters: $RelativePath"
        }
    }
    return ($segments -join '/')
}

function Resolve-UnderRoot {
    param(
        [Parameter(Mandatory = $true)][string]$Root,
        [Parameter(Mandatory = $true)][string]$RelativePath,
        [Parameter(Mandatory = $true)][string]$Label
    )
    $safeRelative = Get-SafeRelativePath -RelativePath $RelativePath -Label $Label
    $fullRoot = [System.IO.Path]::GetFullPath($Root).TrimEnd([char[]]@('\', '/'))
    $candidate = [System.IO.Path]::GetFullPath((Join-Path $fullRoot ($safeRelative -replace '/', [System.IO.Path]::DirectorySeparatorChar)))
    if (-not $candidate.StartsWith($fullRoot + [System.IO.Path]::DirectorySeparatorChar, [System.StringComparison]::OrdinalIgnoreCase)) {
        throw "$Label escapes its root: $RelativePath"
    }
    return $candidate
}

function Get-SafeBundleName {
    param([string]$Name,[string]$Version)
    $raw = "$Name-$Version"
    $safe = [regex]::Replace($raw, '[<>:"/\\|?*\x00-\x1F]', '_').TrimEnd('.', ' ')
    if (-not $safe) { throw "Cannot derive safe bundle name for $Name $Version" }
    return $safe
}

function Copy-BytesToFile {
    param(
        [Parameter(Mandatory = $true)][string]$DestinationPath,
        [Parameter(Mandatory = $true)][byte[]]$Bytes
    )
    $parent = Split-Path -Parent $DestinationPath
    if ($parent -and -not (Test-Path -LiteralPath $parent -PathType Container)) {
        New-Item -ItemType Directory -Force -Path $parent | Out-Null
    }
    if (Test-Path -LiteralPath $DestinationPath) {
        throw "Refusing to overwrite bundle file: $DestinationPath"
    }
    [System.IO.File]::WriteAllBytes($DestinationPath, $Bytes)
}

function Add-ManifestNotice {
    param(
        [Parameter(Mandatory = $true)][AllowEmptyCollection()][System.Collections.Generic.List[object]]$Notices,
        [Parameter(Mandatory = $true)][string]$OutputRoot,
        [Parameter(Mandatory = $true)][string]$SourcePath,
        [Parameter(Mandatory = $true)][string]$BundleRelativePath,
        [Parameter(Mandatory = $true)][string]$Kind,
        [Parameter(Mandatory = $true)][string]$OriginalPath,
        [string]$Role = '',
        [string]$SourceUrl = '',
        [string]$Provenance = ''
    )
    $safeRelative = Get-SafeRelativePath -RelativePath $BundleRelativePath -Label 'notice path'
    $destination = Resolve-UnderRoot -Root $OutputRoot -RelativePath $safeRelative -Label 'notice path'
    $bytes = [System.IO.File]::ReadAllBytes($SourcePath)
    Copy-BytesToFile -DestinationPath $destination -Bytes $bytes
    $notice = [ordered]@{
        kind = $Kind
        path = $safeRelative
        sha256 = Get-BytesSha256 $bytes
        bytes = $bytes.Length
        originalPath = $OriginalPath
    }
    if ($Role) { $notice.role = $Role }
    if ($SourceUrl) { $notice.sourceUrl = $SourceUrl }
    if ($Provenance) { $notice.provenance = $Provenance }
    $Notices.Add($notice)
}

function Normalize-LicenseExpression {
    param([AllowNull()][string]$Raw)
    if (-not $Raw) { return '' }
    return ([regex]::Replace($Raw.Trim(), '\s*/\s*', ' OR '))
}

function Get-LicenseIds {
    param([AllowNull()][string]$Normalized)
    if (-not $Normalized) { return @() }
    $tokens = [regex]::Matches($Normalized, '[A-Za-z0-9][A-Za-z0-9.+\-]*') |
        ForEach-Object { $_.Value } |
        Where-Object { $_ -notin @('AND', 'OR', 'WITH') }
    $seen = [System.Collections.Generic.List[string]]::new()
    foreach ($token in $tokens) {
        if (-not $seen.Contains($token)) { $seen.Add($token) }
    }
    return $seen.ToArray()
}

$script:LicenseFileNamePattern = [regex]'(?i)(licen[cs]e|copying|notic|copyright|patent|unlicense|ofl|ufl|eula|wtfpl|blessing|authors|credits|^Hack-|^egui-icons\.txt$|BUFFA)'
$script:LicenseTextExtensions = @('', '.txt', '.md', '.markdown', '.rtf', '.apache', '.mit')

function Test-IsLicenseFile {
    param(
        [Parameter(Mandatory = $true)][string]$FileName,
        [Parameter(Mandatory = $true)][string]$RelativeDirectory
    )
    $extension = [System.IO.Path]::GetExtension($FileName).ToLowerInvariant()
    $isText = $script:LicenseTextExtensions -contains $extension
    $directoryParts = if ($RelativeDirectory -and $RelativeDirectory -ne '.') { $RelativeDirectory -split '[\\/]' } else { @() }
    if ($directoryParts | Where-Object { $_ -in @('license', 'licenses', 'licence', 'licences', 'legal') }) { return $true }
    if (($directoryParts | Where-Object { $_.ToLowerInvariant() -eq 'fonts' }) -and $extension -eq '.txt') { return $true }
    if (-not $isText) { return $false }
    return $script:LicenseFileNamePattern.IsMatch($FileName)
}

function Get-PackageLicenseFiles {
    param(
        [Parameter(Mandatory = $true)][string]$Root,
        [Parameter(Mandatory = $true)][System.Collections.Generic.HashSet[string]]$AllPackageRoots,
        [int]$MaxDepth = 6
    )
    $files = [System.Collections.Generic.List[string]]::new()
    $stack = [System.Collections.Generic.Stack[string]]::new()
    $stack.Push($Root)
    while ($stack.Count -gt 0) {
        $directory = $stack.Pop()
        $relativeDirectory = [System.IO.Path]::GetRelativePath($Root, $directory)
        foreach ($subdirectory in [System.IO.Directory]::EnumerateDirectories($directory)) {
            $fullSubdirectory = [System.IO.Path]::GetFullPath($subdirectory)
            if ($fullSubdirectory -ne $Root -and $AllPackageRoots.Contains($fullSubdirectory)) { continue }
            $relativeSubdirectory = [System.IO.Path]::GetRelativePath($Root, $fullSubdirectory)
            if (($relativeSubdirectory -split '[\\/]').Count -lt $MaxDepth) { $stack.Push($fullSubdirectory) }
        }
        foreach ($file in [System.IO.Directory]::EnumerateFiles($directory)) {
            $fileName = [System.IO.Path]::GetFileName($file)
            if (Test-IsLicenseFile -FileName $fileName -RelativeDirectory $relativeDirectory) {
                $files.Add(([System.IO.Path]::GetRelativePath($Root, $file) -replace '\\', '/'))
            }
        }
    }
    $sorted = $files.ToArray()
    [Array]::Sort($sorted, [System.StringComparer]::Ordinal)
    return $sorted
}

function Get-RepoRootLicenseFiles {
    param([Parameter(Mandatory = $true)][string]$RepoRoot)
    $files = [System.IO.Directory]::EnumerateFiles($RepoRoot) |
        Where-Object { Test-IsLicenseFile -FileName ([System.IO.Path]::GetFileName($_)) -RelativeDirectory '.' } |
        ForEach-Object { [System.IO.Path]::GetFileName($_) }
    $sorted = @($files)
    [Array]::Sort($sorted, [System.StringComparer]::Ordinal)
    return $sorted
}

function Escape-MarkdownCell {
    param([AllowNull()][object]$Value)
    if ($null -eq $Value) { return '' }
    return (([string]$Value) -replace '\r?\n', ' ' -replace '\|', '\|')
}

function Escape-CsvField {
    param([AllowNull()][object]$Value)
    $text = if ($null -eq $Value) { '' } else { [string]$Value }
    if ($text -match '[",\r\n]') { return '"' + ($text -replace '"', '""') + '"' }
    return $text
}

# ---------------------------------------------------------------------------
# Locked metadata and active feature graph (offline, no build).
# ---------------------------------------------------------------------------
$cargoVersion = (Invoke-ProcessCapture -FilePath $CargoPath -Arguments @('--version') -WorkingDirectory $script:DesktopDir).Trim()
$metadataArgs = @('metadata', '--locked', '--offline', '--format-version', '1', '--filter-platform', 'x86_64-pc-windows-msvc')
$treeArgs = @('tree', '--locked', '--offline', '--target', 'x86_64-pc-windows-msvc', '--edges', 'normal,build', '--prefix', 'none', '--format', '{p}')
$metadata = (Invoke-ProcessCapture -FilePath $CargoPath -Arguments $metadataArgs -WorkingDirectory $script:DesktopDir) | ConvertFrom-Json
$treeText = Invoke-ProcessCapture -FilePath $CargoPath -Arguments $treeArgs -WorkingDirectory $script:DesktopDir
$packages = @($metadata.packages)
if ($packages.Count -eq 0) { throw 'cargo metadata returned no packages.' }

$cargoTomlSha256 = Get-FileSha256 -Path (Join-Path $script:DesktopDir 'Cargo.toml')
$cargoLockPath = Join-Path $script:DesktopDir 'Cargo.lock'
$cargoLockSha256 = Get-FileSha256 -Path $cargoLockPath
$supportManifestSha256 = Get-FileSha256 -Path $script:SupportManifestPath

$lockText = [System.IO.File]::ReadAllText($cargoLockPath)
$lockPackageCount = [regex]::Matches($lockText, '(?m)^\[\[package\]\]\s*$').Count
$lockChecksums = @{}
foreach ($block in ($lockText -split '(?m)^\[\[package\]\]\s*$')) {
    $nameMatch = [regex]::Match($block, '(?m)^name = "([^"]+)"')
    $versionMatch = [regex]::Match($block, '(?m)^version = "([^"]+)"')
    $sourceMatch = [regex]::Match($block, '(?m)^source = "([^"]+)"')
    $checksumMatch = [regex]::Match($block, '(?m)^checksum = "([^"]+)"')
    if ($nameMatch.Success -and $versionMatch.Success -and $sourceMatch.Success -and $checksumMatch.Success) {
        $lockChecksums["$($nameMatch.Groups[1].Value)|$($versionMatch.Groups[1].Value)|$($sourceMatch.Groups[1].Value)"] = $checksumMatch.Groups[1].Value
    }
}

$packageById = @{}
$packageByKey = @{}
$packageRoots = [System.Collections.Generic.HashSet[string]]::new([System.StringComparer]::OrdinalIgnoreCase)
foreach ($package in $packages) {
    $key = "$($package.name)|$($package.version)"
    if ($packageByKey.ContainsKey($key)) { throw "Duplicate package name/version in metadata: $key" }
    $packageByKey[$key] = $package
    $packageById[$package.id] = $package
    [void]$packageRoots.Add([System.IO.Path]::GetFullPath((Split-Path -Parent $package.manifest_path)))
}

$activeKeys = [System.Collections.Generic.HashSet[string]]::new([System.StringComparer]::Ordinal)
foreach ($line in ($treeText -split "`r?`n")) {
    $trimmed = $line.Trim()
    if (-not $trimmed) { continue }
    $match = [regex]::Match($trimmed, '^(.*) v([^ ]+)(?: \(.*\))?$')
    if ($match.Success) { [void]$activeKeys.Add("$($match.Groups[1].Value)|$($match.Groups[2].Value)") }
}
foreach ($key in $activeKeys) {
    if (-not $packageByKey.ContainsKey($key)) { throw "cargo tree package not found in metadata: $key" }
}
$activeIds = [System.Collections.Generic.HashSet[string]]::new([System.StringComparer]::Ordinal)
foreach ($package in $packages) {
    if ($activeKeys.Contains("$($package.name)|$($package.version)")) { [void]$activeIds.Add($package.id) }
}

$nodesById = @{}
foreach ($node in $metadata.resolve.nodes) { $nodesById[$node.id] = $node }
$rootId = [string]$metadata.resolve.root
$edgesById = @{}
foreach ($node in $metadata.resolve.nodes) {
    if (-not $activeIds.Contains($node.id)) { continue }
    $edgeList = [System.Collections.Generic.List[object]]::new()
    foreach ($dependency in $node.deps) {
        if (-not $activeIds.Contains([string]$dependency.pkg)) { continue }
        $kinds = @($dependency.dep_kinds)
        if ($kinds.Count -eq 0) { $kinds = @([pscustomobject]@{ kind = $null }) }
        foreach ($depKind in $kinds) {
            $kind = if ($null -eq $depKind.kind -or "$($depKind.kind)" -eq '') { 'normal' } else { [string]$depKind.kind }
            $edgeList.Add([pscustomobject]@{ Pkg = [string]$dependency.pkg; Kind = $kind })
        }
    }
    $edgesById[$node.id] = $edgeList.ToArray()
}

$runtimeIds = [System.Collections.Generic.HashSet[string]]::new([System.StringComparer]::Ordinal)
$queue = [System.Collections.Generic.Queue[string]]::new()
[void]$runtimeIds.Add($rootId); $queue.Enqueue($rootId)
while ($queue.Count -gt 0) {
    $current = $queue.Dequeue()
    foreach ($edge in $edgesById[$current]) {
        if ($edge.Kind -eq 'normal' -and $runtimeIds.Add($edge.Pkg)) { $queue.Enqueue($edge.Pkg) }
    }
}
$buildIds = [System.Collections.Generic.HashSet[string]]::new([System.StringComparer]::Ordinal)
$queue = [System.Collections.Generic.Queue[string]]::new()
foreach ($id in $runtimeIds) {
    foreach ($edge in $edgesById[$id]) {
        if ($edge.Kind -eq 'build' -and $buildIds.Add($edge.Pkg)) { $queue.Enqueue($edge.Pkg) }
    }
}
while ($queue.Count -gt 0) {
    $current = $queue.Dequeue()
    foreach ($edge in $edgesById[$current]) {
        if ($edge.Kind -in @('normal', 'build') -and $buildIds.Add($edge.Pkg)) { $queue.Enqueue($edge.Pkg) }
    }
}

# ---------------------------------------------------------------------------
# Verify the pinned upstream corpus before using any of it.
# ---------------------------------------------------------------------------
$support = [System.IO.File]::ReadAllText($script:SupportManifestPath) | ConvertFrom-Json
if ([int]$support.schemaVersion -ne 2) { throw "Unsupported upstream support manifest schemaVersion: $($support.schemaVersion)" }
$allowedSourceNoticeRoles = @('license', 'notice', 'attribution', 'evidence')
$allowedSupplementRoles = @('supplemental-license', 'supplemental-notice', 'license', 'notice', 'attribution')
$supportDisclosures = [System.Collections.Generic.List[string]]::new()
if ($null -ne $support.disclosures) {
    foreach ($item in @($support.disclosures)) {
        $itemText = ([string]$item).Trim()
        if (-not $itemText) { throw 'Support manifest disclosures contains an empty item.' }
        $supportDisclosures.Add($itemText)
    }
}
$supportSources = @{}
$verifiedSupportFiles = @{}
foreach ($source in @($support.sources)) {
    if (-not $source.id) { throw 'Support source missing id.' }
    if ($supportSources.ContainsKey($source.id)) { throw "Duplicate support source id: $($source.id)" }
    $sourceFileList = [System.Collections.Generic.List[object]]::new()
    $noticePaths = [System.Collections.Generic.HashSet[string]]::new([System.StringComparer]::Ordinal)
    foreach ($file in @($source.files)) {
        $noticePath = Get-SafeRelativePath -RelativePath $file.noticePath -Label 'support noticePath'
        if (-not $noticePaths.Add($noticePath)) { throw "Duplicate noticePath $noticePath in support source $($source.id)" }
        $role = if ($file.role) { [string]$file.role } else { 'notice' }
        if ($allowedSourceNoticeRoles -notcontains $role) { throw "Unsupported role '$role' in support source $($source.id) file $noticePath." }
        $storedFull = Resolve-UnderRoot -Root $script:SupportDir -RelativePath $file.storedPath -Label "support storedPath for $($source.id)"
        if (-not (Test-Path -LiteralPath $storedFull -PathType Leaf)) { throw "Support file missing: $($file.storedPath)" }
        $bytes = [System.IO.File]::ReadAllBytes($storedFull)
        $actualSha = Get-BytesSha256 $bytes
        if ($actualSha -ne $file.sha256) { throw "Support file SHA-256 mismatch: $($file.storedPath) expected $($file.sha256), got $actualSha" }
        if ([long]$file.bytes -ne $bytes.Length) { throw "Support file size mismatch: $($file.storedPath)" }
        $sourceFileList.Add([pscustomobject]@{
            NoticePath = $noticePath
            StoredPath = $storedFull
            StoredRelativePath = ($file.storedPath -replace '\\', '/')
            Sha256 = $actualSha
            Bytes = $bytes.Length
            Role = $role
            Url = if ($file.url) { [string]$file.url } else { '' }
            Derivation = if ($file.derivation) { [string]$file.derivation } else { '' }
        })
    }
    $supportSources[$source.id] = [pscustomobject]@{
        Id = $source.id
        Owner = $source.owner
        Repo = $source.repo
        Repository = $source.repository
        PinnedCommit = $source.pinnedCommit
        PinnedCommitEvidence = $source.pinnedCommitEvidence
        Files = $sourceFileList.ToArray()
    }
}

$supportResolutions = @{}
foreach ($resolution in @($support.packageResolutions)) {
    $key = "$($resolution.name)|$($resolution.version)"
    if ($supportResolutions.ContainsKey($key)) { throw "Duplicate support package resolution: $key" }
    if (-not $supportSources.ContainsKey([string]$resolution.sourceId)) { throw "Support resolution $key references unknown sourceId $($resolution.sourceId)" }
    if ([string]$resolution.versionCheck -notmatch '(?i)match') { throw "Support resolution $key lacks a matched pinned Cargo.toml version check: $($resolution.versionCheck)" }
    $resolutionStatus = [string]$resolution.status
    if ($resolutionStatus -notin @('resolved', 'gap')) { throw "Support resolution $key has unsupported status '$resolutionStatus'." }
    $resolutionGapEntries = @($resolution.gaps)
    if ($resolutionStatus -eq 'resolved' -and $resolutionGapEntries.Count -gt 0) { throw "Support resolution $key is marked resolved but still lists gaps." }
    if ($null -ne $resolution.disclosures) {
        foreach ($item in @($resolution.disclosures)) {
            if (-not ([string]$item).Trim()) { throw "Support resolution $key contains an empty disclosures entry." }
        }
    }
    $supportResolutions[$key] = $resolution
}

$supportSupplements = @{}
foreach ($supplement in @($support.supplements)) {
    $key = "$($supplement.name)|$($supplement.version)"
    $storedFull = Resolve-UnderRoot -Root $script:SupportDir -RelativePath $supplement.storedPath -Label "supplement storedPath for $key"
    if (-not (Test-Path -LiteralPath $storedFull -PathType Leaf)) { throw "Supplement file missing: $($supplement.storedPath)" }
    $bytes = [System.IO.File]::ReadAllBytes($storedFull)
    $actualSha = Get-BytesSha256 $bytes
    if ($actualSha -ne $supplement.sha256) { throw "Supplement file SHA-256 mismatch: $($supplement.storedPath)" }
    if ([long]$supplement.bytes -ne $bytes.Length) { throw "Supplement file size mismatch: $($supplement.storedPath)" }
    $noticePath = Get-SafeRelativePath -RelativePath $supplement.noticePath -Label "supplement noticePath for $key"
    $supplementRole = if ($supplement.role) { [string]$supplement.role } else { 'supplemental-license' }
    if ($allowedSupplementRoles -notcontains $supplementRole) { throw "Unsupported supplement role '$supplementRole' for $key." }
    if (-not $supportSupplements.ContainsKey($key)) { $supportSupplements[$key] = [System.Collections.Generic.List[object]]::new() }
    $supportSupplements[$key].Add([pscustomobject]@{
        NoticePath = $noticePath
        StoredPath = $storedFull
        StoredRelativePath = ($supplement.storedPath -replace '\\', '/')
        Sha256 = $actualSha
        Bytes = $bytes.Length
        Role = $supplementRole
        Provenance = if ($supplement.provenance) { [string]$supplement.provenance } else { '' }
        Reason = if ($supplement.reason) { [string]$supplement.reason } else { '' }
    })
}

# ---------------------------------------------------------------------------
# Assemble package notices, MPL sources and manifest.
# ---------------------------------------------------------------------------
$crateDirRoot = Join-Path $OutputDirectory 'licenses\crates'
$mplArchiveDir = Join-Path $OutputDirectory 'MPL-SOURCES\archives'
$mplSourceDir = Join-Path $OutputDirectory 'MPL-SOURCES\sources'
New-Item -ItemType Directory -Force -Path $crateDirRoot, $mplArchiveDir, $mplSourceDir | Out-Null

$packageManifests = [System.Collections.Generic.List[object]]::new()
$allGaps = [System.Collections.Generic.List[object]]::new()
$allDisclosures = [System.Collections.Generic.List[object]]::new()
$mplEntries = [System.Collections.Generic.List[object]]::new()
$metadataOnly = [System.Collections.Generic.List[object]]::new()
$usedBundleDirs = [System.Collections.Generic.HashSet[string]]::new([System.StringComparer]::OrdinalIgnoreCase)
$licenseTextRoles = @('license', 'notice', 'supplemental-license', 'supplemental-notice')

function Add-PackageGap {
    param(
        [Parameter(Mandatory = $true)][AllowEmptyCollection()][System.Collections.Generic.List[object]]$Gaps,
        [Parameter(Mandatory = $true)][string]$Code,
        [Parameter(Mandatory = $true)][string]$Message
    )
    $Gaps.Add([ordered]@{ code = $Code; message = $Message })
}

function Find-CrateArchive {
    param(
        [Parameter(Mandatory = $true)][string]$Name,
        [Parameter(Mandatory = $true)][string]$Version,
        [Parameter(Mandatory = $true)][string]$ManifestPath
    )
    $fileName = "$Name-$Version.crate"
    $candidates = [System.Collections.Generic.List[string]]::new()
    $parts = $ManifestPath -split '[\\/]'
    for ($i = 0; $i -lt $parts.Count - 1; $i++) {
        if ($parts[$i] -eq 'registry' -and $parts[$i + 1] -eq 'src' -and ($i + 2) -lt $parts.Count) {
            $rootParts = @($parts[0..($i - 1)]) + @('registry', 'cache', $parts[$i + 2], $fileName)
            $candidates.Add(($rootParts -join [System.IO.Path]::DirectorySeparatorChar))
        }
    }
    $cargoHomes = [System.Collections.Generic.List[string]]::new()
    if ($env:CARGO_HOME) { $cargoHomes.Add($env:CARGO_HOME) }
    $cargoHomes.Add((Join-Path $HOME '.cargo'))
    foreach ($cargoHome in $cargoHomes) {
        $cacheRoot = Join-Path $cargoHome 'registry\cache'
        if (Test-Path -LiteralPath $cacheRoot -PathType Container) {
            foreach ($dir in (Get-ChildItem -LiteralPath $cacheRoot -Directory | Sort-Object Name)) {
                $candidates.Add((Join-Path $dir.FullName $fileName))
            }
        }
    }
    foreach ($candidate in ($candidates | Select-Object -Unique)) {
        if (Test-Path -LiteralPath $candidate -PathType Leaf) { return $candidate }
    }
    return $null
}

function Get-TreeDigest {
    param([Parameter(Mandatory = $true)][string]$Root)
    $rootFull = [System.IO.Path]::GetFullPath($Root).TrimEnd([char[]]@('\', '/'))
    $entries = [System.Collections.Generic.List[string]]::new()
    $fileCount = 0
    [long]$totalBytes = 0
    foreach ($file in (Get-ChildItem -LiteralPath $Root -Recurse -File)) {
        $relative = [System.IO.Path]::GetRelativePath($rootFull, $file.FullName) -replace '\\', '/'
        $hash = Get-FileSha256 -Path $file.FullName
        $entries.Add("$hash  $relative")
        $fileCount++
        $totalBytes += $file.Length
    }
    $sorted = $entries.ToArray()
    [Array]::Sort($sorted, [System.StringComparer]::Ordinal)
    $manifestBytes = [System.Text.UTF8Encoding]::new($false).GetBytes(($sorted -join "`n") + "`n")
    return [pscustomobject]@{
        FileCount = $fileCount
        Bytes = $totalBytes
        ManifestSha256 = Get-BytesSha256 $manifestBytes
    }
}

$activePackages = @($packages | Where-Object { $activeIds.Contains($_.id) } | Sort-Object name, version)
foreach ($package in $activePackages) {
    $key = "$($package.name)|$($package.version)"
    if (-not $activeIds.Contains($package.id)) { continue }
    $scope = if ($runtimeIds.Contains($package.id) -and $buildIds.Contains($package.id)) { 'runtime+build' } elseif ($runtimeIds.Contains($package.id)) { 'runtime' } else { 'build-only' }
    $source = if ($null -eq $package.source) { '' } else { [string]$package.source }
    $sourceKind = if ($source -like 'registry+*') { 'registry' } elseif ($source -like 'git+*') { 'git' } else { 'path' }
    $resolution = $supportResolutions[$key]
    if ($resolution.crateArchiveSha256) {
        $expectedChecksum = [string]$resolution.crateArchiveSha256
        $lockKey = "$key|$source"
        if ($sourceKind -ne 'registry' -or $lockChecksums[$lockKey] -ne $expectedChecksum) {
            throw "Upstream notice provenance for $key does not match the registry checksum in desktop/Cargo.lock."
        }
        $archivePath = Find-CrateArchive -Name $package.name -Version $package.version -ManifestPath $package.manifest_path
        if (-not $archivePath -or (Get-FileSha256 -Path $archivePath) -ne $expectedChecksum) {
            throw "Cached crate archive for $key is missing or does not match the verified upstream notice provenance."
        }
    }
    $licenseRaw = if ($null -eq $package.license) { '' } else { [string]$package.license }
    $licenseNormalized = Normalize-LicenseExpression $licenseRaw
    $licenseIds = @(Get-LicenseIds $licenseNormalized)
    $repository = if ($null -eq $package.repository) { '' } else { [string]$package.repository }

    $bundleName = Get-SafeBundleName -Name $package.name -Version $package.version
    if (-not $usedBundleDirs.Add($bundleName)) { throw "Bundle directory collision for $($package.name) $($package.version): $bundleName" }
    $packageBundleRelative = "licenses/crates/$bundleName"
    $packageBundleDir = Join-Path $crateDirRoot $bundleName
    New-Item -ItemType Directory -Force -Path $packageBundleDir | Out-Null

    $notices = [System.Collections.Generic.List[object]]::new()
    $gaps = [System.Collections.Generic.List[object]]::new()
    $reviewNotes = [System.Collections.Generic.List[string]]::new()
    $packageDisclosures = [System.Collections.Generic.List[string]]::new()
    $licenseTextCount = 0

    # Cached package-local license files.
    $packageRoot = [System.IO.Path]::GetFullPath((Split-Path -Parent $package.manifest_path))
    $localFiles = @(Get-PackageLicenseFiles -Root $packageRoot -AllPackageRoots $packageRoots -MaxDepth 6)
    foreach ($relative in $localFiles) {
        $sourceFull = Resolve-UnderRoot -Root $packageRoot -RelativePath $relative -Label "cached license path for $key"
        if (-not (Test-Path -LiteralPath $sourceFull -PathType Leaf)) { throw "Cached license file missing: $sourceFull" }
        $kind = if ($relative -match '/') { 'cached-embedded' } else { 'cached-root' }
        Add-ManifestNotice -Notices $notices -OutputRoot $OutputDirectory -SourcePath $sourceFull -BundleRelativePath "$packageBundleRelative/$relative" -Kind $kind -OriginalPath $relative
        $licenseTextCount++
    }

    # Cached git checkout-root license files for subcrates.
    if ($sourceKind -eq 'git') {
        $checkoutMatch = [regex]::Match($package.manifest_path, '^(.+?[\\/]checkouts[\\/][^\\/]+[\\/][^\\/]+)')
        if ($checkoutMatch.Success) {
            $repoRoot = $checkoutMatch.Groups[1].Value
            if ([System.IO.Path]::GetFullPath($packageRoot) -ne [System.IO.Path]::GetFullPath($repoRoot)) {
                foreach ($repoFile in @(Get-RepoRootLicenseFiles -RepoRoot $repoRoot)) {
                    $sourceFull = Join-Path $repoRoot $repoFile
                    Add-ManifestNotice -Notices $notices -OutputRoot $OutputDirectory -SourcePath $sourceFull -BundleRelativePath "$packageBundleRelative/repo-root/$repoFile" -Kind 'cached-git-repo-root' -OriginalPath $repoFile
                    $licenseTextCount++
                }
            }
        }
    }

    # Verified upstream texts and evidence for cached gaps.
    $upstreamProvenance = $null
    if ($null -ne $resolution) {
        $sourceInfo = $supportSources[[string]$resolution.sourceId]
        foreach ($file in $sourceInfo.Files) {
            Add-ManifestNotice -Notices $notices -OutputRoot $OutputDirectory -SourcePath $file.StoredPath -BundleRelativePath "$packageBundleRelative/upstream/$($file.NoticePath)" -Kind 'upstream' -OriginalPath $file.NoticePath -Role $file.Role -SourceUrl $file.Url -Provenance $file.Derivation
            if ($licenseTextRoles -contains $file.Role) { $licenseTextCount++ }
        }
        $upstreamProvenance = [ordered]@{
            repository = $resolution.repository
            pinnedCommit = $resolution.pinnedCommit
            vcsPath = $resolution.vcsPath
            vcsEvidence = $resolution.vcsEvidence
            pinnedCargoTomlUrl = $resolution.pinnedCargoTomlUrl
            pinnedCargoTomlSha256 = $resolution.pinnedCargoTomlSha256
            versionCheck = $resolution.versionCheck
            status = $resolution.status
        }
        if ($resolution.crateArchiveSha256) {
            $upstreamProvenance.crateArchiveSha256 = $resolution.crateArchiveSha256
        }
        if ($resolution.notes) { $reviewNotes.Add([string]$resolution.notes) }
        if ($null -ne $resolution.disclosures) {
            foreach ($disclosureItem in @($resolution.disclosures)) {
                $disclosureText = ([string]$disclosureItem).Trim()
                $packageDisclosures.Add($disclosureText)
                $allDisclosures.Add([ordered]@{
                    package = $package.name
                    version = $package.version
                    item = $disclosureText
                })
            }
        }
        if ([string]$resolution.status -eq 'gap') {
            $resolutionGaps = @($resolution.gaps)
            if ($resolutionGaps.Count -eq 0) {
                Add-PackageGap -Gaps $gaps -Code 'upstream-unresolved' -Message 'Pinned upstream source is marked as a gap without details.'
            } else {
                foreach ($resolutionGap in $resolutionGaps) {
                    Add-PackageGap -Gaps $gaps -Code ([string]$resolutionGap.code) -Message ([string]$resolutionGap.message)
                }
            }
        } elseif ($licenseTextCount -eq 0) {
            Add-PackageGap -Gaps $gaps -Code 'upstream-resolution-lacks-license-text' -Message 'Upstream resolution provided no license/notice-role file.'
        }
    }

    # Supplemental texts from verified cached payloads.
    if ($supportSupplements.ContainsKey($key)) {
        foreach ($supplement in $supportSupplements[$key]) {
            Add-ManifestNotice -Notices $notices -OutputRoot $OutputDirectory -SourcePath $supplement.StoredPath -BundleRelativePath "$packageBundleRelative/supplemental/$($supplement.NoticePath)" -Kind 'supplemental' -OriginalPath $supplement.NoticePath -Role $supplement.Role -Provenance $supplement.Provenance
            if ($licenseTextRoles -contains $supplement.Role) { $licenseTextCount++ }
            $reviewNotes.Add($supplement.Reason)
        }
    }

    if ($licenseTextCount -eq 0) {
        Add-PackageGap -Gaps $gaps -Code 'missing-license-text' -Message 'No cached or resolved upstream license/notice text is available for this active package.'
    }

    # Exact MPL source archives and source trees.
    $mplSource = $null
    if ($licenseIds -contains 'MPL-2.0') {
        $archiveName = "$($package.name)-$($package.version).crate"
        $archiveRelative = "MPL-SOURCES/archives/$archiveName"
        $sidecarRelative = "$archiveRelative.sha256"
        $sourcesRelative = "MPL-SOURCES/sources/$($package.name)-$($package.version)"
        $lockKey = "$($package.name)|$($package.version)|$source"
        $expectedChecksum = if ($lockChecksums.ContainsKey($lockKey)) { [string]$lockChecksums[$lockKey] } else { '' }
        if ($sourceKind -ne 'registry') {
            Add-PackageGap -Gaps $gaps -Code 'mpl-source-not-registry' -Message 'MPL-2.0 package is not from the locked crates.io registry; exact source packaging is not automatic.'
        } elseif (-not $expectedChecksum) {
            Add-PackageGap -Gaps $gaps -Code 'mpl-source-lock-checksum-missing' -Message 'Cargo.lock has no checksum for this registry MPL-2.0 package.'
        } else {
            $archivePath = Find-CrateArchive -Name $package.name -Version $package.version -ManifestPath $package.manifest_path
            if (-not $archivePath) {
                Add-PackageGap -Gaps $gaps -Code 'mpl-source-archive-missing' -Message "Cached crates.io archive not found: $archiveName"
            } else {
                $actualChecksum = Get-FileSha256 -Path $archivePath
                if ($actualChecksum -ne $expectedChecksum) {
                    Add-PackageGap -Gaps $gaps -Code 'mpl-source-checksum-mismatch' -Message "Cached $archiveName SHA-256 $actualChecksum does not match Cargo.lock $expectedChecksum."
                } else {
                    $archiveBytes = [System.IO.File]::ReadAllBytes($archivePath)
                    $archiveDest = Resolve-UnderRoot -Root $OutputDirectory -RelativePath $archiveRelative -Label 'MPL archive path'
                    Copy-BytesToFile -DestinationPath $archiveDest -Bytes $archiveBytes
                    $sidecarText = "$actualChecksum  $archiveName`n"
                    $sidecarDest = Resolve-UnderRoot -Root $OutputDirectory -RelativePath $sidecarRelative -Label 'MPL checksum path'
                    Copy-BytesToFile -DestinationPath $sidecarDest -Bytes ([System.Text.UTF8Encoding]::new($false).GetBytes($sidecarText))

                    $extractedOk = $false
                    $extractError = ''
                    try {
                        $fs = [System.IO.File]::OpenRead($archiveDest)
                        try {
                            $gz = [System.IO.Compression.GZipStream]::new($fs, [System.IO.Compression.CompressionMode]::Decompress)
                            try {
                                [System.Formats.Tar.TarFile]::ExtractToDirectory($gz, $mplSourceDir, $false)
                            } finally {
                                $gz.Dispose()
                            }
                        } finally {
                            $fs.Dispose()
                        }
                        $expectedSourceDir = Join-Path $mplSourceDir "$($package.name)-$($package.version)"
                        if (Test-Path -LiteralPath $expectedSourceDir -PathType Container) {
                            $digest = Get-TreeDigest -Root $expectedSourceDir
                            $extractedOk = $digest.FileCount -gt 0
                        } else {
                            $extractError = 'expected top-level directory missing after extraction'
                        }
                    } catch {
                        $extractError = $_.Exception.Message
                    }
                    if (-not $extractedOk) {
                        Add-PackageGap -Gaps $gaps -Code 'mpl-source-extract-failed' -Message "Could not extract exact MPL source archive ${archiveName}: $extractError"
                    } else {
                        $mplSource = [ordered]@{
                            archive = $archiveRelative
                            checksumFile = $sidecarRelative
                            sha256 = $actualChecksum
                            bytes = $archiveBytes.Length
                            extractedSource = "$sourcesRelative/"
                            extractedFileCount = $digest.FileCount
                            extractedBytes = $digest.Bytes
                            extractedTreeManifestSha256 = $digest.ManifestSha256
                            upstreamSource = "https://crates.io/crates/$($package.name)/$($package.version)"
                            upstreamArchiveUrl = "https://static.crates.io/crates/$($package.name)/$($package.name)-$($package.version).crate"
                        }
                        $mplEntries.Add([ordered]@{
                            name = $package.name
                            version = $package.version
                            scope = $scope
                            license = $licenseNormalized
                            repository = $repository
                            archive = $archiveRelative
                            checksumFile = $sidecarRelative
                            extractedSource = "$sourcesRelative/"
                            sha256 = $actualChecksum
                            bytes = $archiveBytes.Length
                            extractedFileCount = $digest.FileCount
                            extractedBytes = $digest.Bytes
                            extractedTreeManifestSha256 = $digest.ManifestSha256
                            upstreamSource = "https://crates.io/crates/$($package.name)/$($package.version)"
                            upstreamArchiveUrl = "https://static.crates.io/crates/$($package.name)/$($package.name)-$($package.version).crate"
                        })
                    }
                }
            }
        }
    }

    $packageStatus = if ($gaps.Count -eq 0) { 'complete' } else { 'gap' }
    $packageManifest = [ordered]@{
        name = $package.name
        version = $package.version
        scope = $scope
        activeInCargoTree = $true
        licenseRaw = $licenseRaw
        licenseNormalized = $licenseNormalized
        licenseIds = $licenseIds
        sourceKind = $sourceKind
        source = $source
        repository = $repository
        status = $packageStatus
        notices = $notices.ToArray()
        gaps = $gaps.ToArray()
        mplSource = $mplSource
        upstreamProvenance = $upstreamProvenance
        reviewNotes = $reviewNotes.ToArray()
        disclosures = $packageDisclosures.ToArray()
    }
    $packageManifests.Add($packageManifest)
    foreach ($gap in $gaps) {
        $allGaps.Add([ordered]@{
            package = $package.name
            version = $package.version
            code = $gap.code
            message = $gap.message
        })
    }
}

foreach ($package in ($packages | Where-Object { -not $activeIds.Contains($_.id) } | Sort-Object name, version)) {
    $metadataOnly.Add([ordered]@{ name = $package.name; version = $package.version })
}
foreach ($disclosureText in $supportDisclosures) {
    $allDisclosures.Add([ordered]@{
        package = ''
        version = ''
        item = $disclosureText
    })
}

# Dedicated MPL-2.0 license text file for the source availability bundle.
$mplLicenseTextPath = $null
$mplLicenseSourceNotice = $null
foreach ($candidatePackage in ($packageManifests | Where-Object { $_.name -eq 'option-ext' })) {
    foreach ($notice in $candidatePackage.notices) {
        if ($notice.path -match '/LICENSE\.txt$') {
            $mplLicenseTextPath = $notice.path
            break
        }
    }
}
if (-not $mplLicenseTextPath) {
    foreach ($candidatePackage in ($packageManifests | Where-Object { $_.mplSource -ne $null })) {
        foreach ($notice in $candidatePackage.notices) {
            if ($notice.path -match '/LICENSE$' -or $notice.path -match '/LICENSE\.txt$') {
                $mplLicenseTextPath = $notice.path
                break
            }
        }
        if ($mplLicenseTextPath) { break }
    }
}
if ($mplLicenseTextPath) {
    $mplLicenseSource = Resolve-UnderRoot -Root $OutputDirectory -RelativePath $mplLicenseTextPath -Label 'MPL license text source'
    $mplLicenseBytes = [System.IO.File]::ReadAllBytes($mplLicenseSource)
    $mplLicenseDest = Join-Path $OutputDirectory 'MPL-SOURCES\LICENSE-MPL-2.0.txt'
    Copy-BytesToFile -DestinationPath $mplLicenseDest -Bytes $mplLicenseBytes
    $mplLicenseSourceNotice = [ordered]@{
        path = 'MPL-SOURCES/LICENSE-MPL-2.0.txt'
        copiedFrom = $mplLicenseTextPath
        sha256 = Get-BytesSha256 $mplLicenseBytes
        bytes = $mplLicenseBytes.Length
    }
} else {
    $allGaps.Add([ordered]@{
        package = '(mpl-license-text)'
        version = ''
        code = 'mpl-license-text-missing'
        message = 'No cached/resolved MPL-2.0 license text file was found to place at MPL-SOURCES/LICENSE-MPL-2.0.txt.'
    })
}

# Verify all copied notice files before writing manifests.
foreach ($packageManifest in $packageManifests) {
    foreach ($notice in $packageManifest.notices) {
        $full = Resolve-UnderRoot -Root $OutputDirectory -RelativePath $notice.path -Label 'manifest notice path'
        if (-not (Test-Path -LiteralPath $full -PathType Leaf)) { throw "Bundle integrity failure: notice missing $($notice.path)" }
        $actual = Get-FileSha256 -Path $full
        if ($actual -ne $notice.sha256) { throw "Bundle integrity failure: notice hash mismatch $($notice.path)" }
    }
    if ($packageManifest.mplSource) {
        $archiveFull = Resolve-UnderRoot -Root $OutputDirectory -RelativePath $packageManifest.mplSource.archive -Label 'MPL archive path'
        if ((Get-FileSha256 -Path $archiveFull) -ne $packageManifest.mplSource.sha256) { throw "Bundle integrity failure: MPL archive hash mismatch $($packageManifest.mplSource.archive)" }
        $sourceFull = Resolve-UnderRoot -Root $OutputDirectory -RelativePath ($packageManifest.mplSource.extractedSource.TrimEnd('/')) -Label 'MPL source path'
        if (-not (Test-Path -LiteralPath $sourceFull -PathType Container)) { throw "Bundle integrity failure: MPL source tree missing $($packageManifest.mplSource.extractedSource)" }
    }
}

# ---------------------------------------------------------------------------
# SOURCE-AVAILABILITY.md
# ---------------------------------------------------------------------------
$mplSourceNoticeLines = [System.Collections.Generic.List[string]]::new()
$mplSourceNoticeLines.Add('# MPL-2.0 source availability notice')
$mplSourceNoticeLines.Add('')
$mplSourceNoticeLines.Add('This bundle includes the exact published source archives for every active package in the locked `x86_64-pc-windows-msvc` desktop Cargo graph whose declared license is MPL-2.0 (or includes MPL-2.0). Each archive is copied unmodified from the local Cargo registry cache and its SHA-256 is verified against `desktop/Cargo.lock`.')
$mplSourceNoticeLines.Add('')
if ($mplEntries.Count -gt 0) {
    $mplSourceNoticeLines.Add('## Packages and exact source')
    $mplSourceNoticeLines.Add('')
    $mplSourceNoticeLines.Add('| Package | Version | Source archive in this bundle | Extracted source in this bundle | SHA-256 | Obtain upstream |')
    $mplSourceNoticeLines.Add('| --- | --- | --- | --- | --- | --- |')
    foreach ($entry in ($mplEntries | Sort-Object name, version)) {
        $mplSourceNoticeLines.Add("| $($entry.name) | $($entry.version) | ``$($entry.archive)`` | ``$($entry.extractedSource)`` | ``$($entry.sha256)`` | https://crates.io/crates/$($entry.name)/$($entry.version) |")
    }
    $mplSourceNoticeLines.Add('')
    $mplSourceNoticeLines.Add('## How to obtain the source')
    $mplSourceNoticeLines.Add('')
    $mplSourceNoticeLines.Add('The exact corresponding source code is provided in this bundle as both the original `.crate` source archive under `MPL-SOURCES/archives/` and the extracted source tree under `MPL-SOURCES/sources/`. You may also obtain the same exact source archive from crates.io at the versioned links above or from `https://static.crates.io/crates/<package>/<package>-<version>.crate`.')
    $mplSourceNoticeLines.Add('')
    $mplSourceNoticeLines.Add('The MPL-2.0 license text is at `MPL-SOURCES/LICENSE-MPL-2.0.txt` (and also in the package notice directories). No MPL-2.0-covered package is modified by this packaging step: the archives are byte-for-byte the packages pinned in `desktop/Cargo.lock`.')
} else {
    $mplSourceNoticeLines.Add('No active MPL-2.0 packages were found in the locked graph; no MPL source bundle was produced.')
}
$mplPackageGaps = @($allGaps | Where-Object { $_.code -like 'mpl-*' })
$mplSourceNoticeLines.Add('')
if ($mplPackageGaps.Count -eq 0) {
    $mplSourceNoticeLines.Add('MPL-2.0 source status: **complete for the active locked graph** (no MPL source gaps recorded).')
} else {
    $mplSourceNoticeLines.Add('MPL-2.0 source status: **explicit gaps remain**:')
    $mplSourceNoticeLines.Add('')
    foreach ($gap in ($mplPackageGaps | Sort-Object package, version, code)) {
        $mplSourceNoticeLines.Add("- ``$($gap.package) $($gap.version)`` ($($gap.code)): $($gap.message)")
    }
}
$mplSourceNoticeLines.Add('')
$mplSourceNoticeLines.Add('This notice addresses source availability for MPL-2.0 packages only; see `manifest.json`, `CRATE-NOTICES.md` and `DISCLOSURES.md` for explicit notice/source gaps and shipped disclosures. It is not legal clearance.')
$mplSourceNoticeText = ($mplSourceNoticeLines -join "`n") + "`n"
[System.IO.File]::WriteAllText((Join-Path $OutputDirectory 'SOURCE-AVAILABILITY.md'), $mplSourceNoticeText, [System.Text.UTF8Encoding]::new($false))

# ---------------------------------------------------------------------------
# CRATE-NOTICES.md
# ---------------------------------------------------------------------------
$noticeLines = [System.Collections.Generic.List[string]]::new()
$noticeLines.Add('# Desktop Windows crate notices')
$noticeLines.Add('')
$noticeLines.Add('Generated from the locked `x86_64-pc-windows-msvc` Cargo graph by `packaging/desktop-crate-notices.ps1` (offline; no build). This file is an index of assembled notice texts under `licenses/`; see `manifest.json` for machine-readable details, `DISCLOSURES.md` for the shipped patent/attribution/provenance disclosures and `SOURCE-AVAILABILITY.md` for MPL-2.0 source availability. This is not legal clearance.')
$noticeLines.Add('')
$noticeLines.Add("- Target: ``x86_64-pc-windows-msvc``")
$noticeLines.Add("- Cargo: ``$cargoVersion``")
$noticeLines.Add("- ``desktop/Cargo.toml`` SHA-256: ``$cargoTomlSha256``")
$noticeLines.Add("- ``desktop/Cargo.lock`` SHA-256: ``$cargoLockSha256``")
$noticeLines.Add("- Active packages: $($packageManifests.Count)")
$noticeLines.Add("- Explicit gap packages: $(@($packageManifests | Where-Object { $_.status -eq 'gap' }).Count)")
$noticeLines.Add("- MPL-2.0 source packages: $($mplEntries.Count)")
$noticeLines.Add("- Disclosures recorded: $($allDisclosures.Count) (shipped; not legal clearance)")
$noticeLines.Add('')
$noticeLines.Add('## Explicit gaps')
$noticeLines.Add('')
if ($allGaps.Count -eq 0) {
    $noticeLines.Add('No explicit notice/source gaps are recorded for the active locked graph. This does not constitute legal clearance.')
} else {
    $noticeLines.Add('The following gaps remain unresolved by the cached notices and the verified upstream corpus:')
    $noticeLines.Add('')
    $noticeLines.Add('| Package | Version | Gap code | Detail |')
    $noticeLines.Add('| --- | --- | --- | --- |')
    foreach ($gap in ($allGaps | Sort-Object package, version, code)) {
        $noticeLines.Add("| $(Escape-MarkdownCell $gap.package) | $(Escape-MarkdownCell $gap.version) | $(Escape-MarkdownCell $gap.code) | $(Escape-MarkdownCell $gap.message) |")
    }
}
$noticeLines.Add('')
$noticeLines.Add('## License texts by package')
$noticeLines.Add('')
$noticeLines.Add('Notice paths are relative to this output directory. `cached-*` entries come from the locked crate payload/checkout; `upstream` entries record their individual pinned sources in `manifest.json`; `supplemental` entries fill specific cached-payload gaps. Only `license`, `notice`, `supplemental-license` and `supplemental-notice` roles satisfy the license-text check; `attribution` and `evidence` files are recorded but do not by themselves satisfy a license-text gap.')
$noticeLines.Add('')
$noticeLines.Add('| Package | Version | Scope | Declared license (normalized) | Notice files | Status |')
$noticeLines.Add('| --- | --- | --- | --- | --- | --- |')
foreach ($packageManifest in $packageManifests) {
    $noticePaths = @($packageManifest.notices | ForEach-Object { "``$($_.path)``" })
    $noticeCell = if ($noticePaths.Count -gt 0) { $noticePaths -join '<br>' } else { '(none)' }
    $status = $packageManifest.status
    if (@($packageManifest.gaps).Count -gt 0) {
        $status += ': ' + (@($packageManifest.gaps | ForEach-Object { $_.code }) -join ', ')
    }
    $noticeLines.Add("| $(Escape-MarkdownCell $packageManifest.name) | $(Escape-MarkdownCell $packageManifest.version) | $(Escape-MarkdownCell $packageManifest.scope) | $(Escape-MarkdownCell $packageManifest.licenseNormalized) | $(Escape-MarkdownCell $noticeCell) | $(Escape-MarkdownCell $status) |")
}
$noticeLines.Add('')
$noticeLines.Add('## Review notes')
$noticeLines.Add('')
$notePackageCount = 0
foreach ($packageManifest in $packageManifests) {
    $notes = @($packageManifest.reviewNotes)
    if ($notes.Count -gt 0) {
        $notePackageCount++
        foreach ($note in $notes) {
            $noticeLines.Add("- ``$($packageManifest.name) $($packageManifest.version)``: $note")
        }
    }
}
if ($notePackageCount -eq 0) { $noticeLines.Add('No additional review notes recorded.') }
$noticeLines.Add('')
$noticeLines.Add('## Disclosures (not legal clearance; not a distribution blocker when the gap gate passes)')
$noticeLines.Add('')
if ($allDisclosures.Count -eq 0) {
    $noticeLines.Add('No disclosures are recorded in the support manifest. This does not constitute legal clearance.')
} else {
    $noticeLines.Add('The following patent, attribution and provenance disclosures are shipped with this bundle and recorded in `DISCLOSURES.md` and `manifest.json`; they are not legal clearance and do not block packaging while explicit notice/source gaps are 0:')
    $noticeLines.Add('')
    foreach ($disclosure in $allDisclosures) {
        if ($disclosure.package) {
            $noticeLines.Add("- ``$($disclosure.package) $($disclosure.version)``: $($disclosure.item)")
        } else {
            $noticeLines.Add("- General: $($disclosure.item)")
        }
    }
}
$noticeLines.Add('')
$noticeLines.Add('## Excluded from this bundle')
$noticeLines.Add('')
$noticeLines.Add("$($metadataOnly.Count) locked packages are present in cargo metadata but inactive in the current feature/target graph (`cargo tree`); they are listed in ``manifest.json`` under ``excludedMetadataOnly`` and are not part of this release notice scope. If features change, regenerate this bundle.")
$noticeLines.Add('')
[System.IO.File]::WriteAllText((Join-Path $OutputDirectory 'CRATE-NOTICES.md'), (($noticeLines -join "`n") + "`n"), [System.Text.UTF8Encoding]::new($false))

# ---------------------------------------------------------------------------
# DISCLOSURES.md
# ---------------------------------------------------------------------------
$disclosureLines = [System.Collections.Generic.List[string]]::new()
$disclosureLines.Add('# Desktop Windows crate disclosures')
$disclosureLines.Add('')
$disclosureLines.Add('Generated from the locked `x86_64-pc-windows-msvc` Cargo graph by `packaging/desktop-crate-notices.ps1` (offline; no build). Disclosures are shipped with this notice bundle and are **not legal clearance or legal advice**. They are not a packaging blocker when the explicit notice/source gap count is 0 (`-FailOnGaps`).')
$disclosureLines.Add('')
$disclosureLines.Add("- Disclosures recorded: $($allDisclosures.Count) (shipped; not legal clearance)")
$disclosureLines.Add("- Explicit notice/source gaps recorded: $($allGaps.Count)")
$disclosureLines.Add('')
$disclosureLines.Add('## Important notes')
$disclosureLines.Add('')
$disclosureLines.Add('- **Not legal clearance:** This bundle is an engineering notice/attribution record, not legal advice or legal clearance. Third-party terms govern their respective components.')
$disclosureLines.Add('- **H.264/AVC (OpenH264 source build):** No H.264/AVC patent license is granted or implied by this project. The cached Cisco `BINARY_LICENSE.txt` describes Cisco prebuilt-binary terms and does not clearly grant source-build patent rights; source-built OpenH264 patent/licensing questions remain disclosed.')
$disclosureLines.Add('- **AAC (Symphonia):** The MPL-2.0 license text and exact source archives for `symphonia*` are included under `licenses/` and `MPL-SOURCES/`, but AAC patent/licensing exposure is not resolved and no patent license or clearance is claimed.')
$disclosureLines.Add('- **Third-party terms and attribution:** Third-party license texts, NOTICE files, attribution records and evidence are reproduced under `licenses/`; see `CRATE-NOTICES.md` and `manifest.json`.')
$disclosureLines.Add('- **MPL-2.0 source availability:** Exact `.crate` archives and extracted source trees for active MPL-2.0 packages are under `MPL-SOURCES/`; see `SOURCE-AVAILABILITY.md`.')
$disclosureLines.Add('- **Unofficial client:** This is an unofficial client and is not affiliated, associated, authorized, endorsed by, or in any way officially connected with WhatsApp, Meta Platforms, Inc., or their subsidiaries or affiliates. WhatsApp is a trademark of WhatsApp LLC / Meta Platforms, Inc. Using an unofficial client may violate WhatsApp''s terms of service and risks account suspension; use at your own risk. See the packaged `README.md` disclaimer.')
$disclosureLines.Add('')
$disclosureLines.Add('## Disclosures (not legal clearance; not distribution blockers when notice/source gaps are 0)')
$disclosureLines.Add('')
if ($allDisclosures.Count -eq 0) {
    $disclosureLines.Add('No disclosures are recorded in the support manifest. This does not constitute legal clearance.')
} else {
    foreach ($disclosure in $allDisclosures) {
        if ($disclosure.package) {
            $disclosureLines.Add("- ``$($disclosure.package) $($disclosure.version)``: $($disclosure.item)")
        } else {
            $disclosureLines.Add("- General: $($disclosure.item)")
        }
    }
}
$disclosureLines.Add('')
[System.IO.File]::WriteAllText((Join-Path $OutputDirectory 'DISCLOSURES.md'), (($disclosureLines -join "`n") + "`n"), [System.Text.UTF8Encoding]::new($false))

# ---------------------------------------------------------------------------
# manifest.json and manifest.csv
# ---------------------------------------------------------------------------
$noticeFileCount = 0
foreach ($packageManifest in $packageManifests) { $noticeFileCount += @($packageManifest.notices).Count }
$gapPackageCount = @($packageManifests | Where-Object { $_.status -eq 'gap' }).Count
$manifest = [ordered]@{
    schemaVersion = 2
    generatedBy = 'packaging/desktop-crate-notices.ps1'
    target = 'x86_64-pc-windows-msvc'
    offline = $true
    buildPerformed = $false
    networkUsed = $false
    cargoVersion = $cargoVersion
    cargoTomlSha256 = $cargoTomlSha256
    cargoLockSha256 = $cargoLockSha256
    supportManifest = 'docs/desktop-licenses/upstream-sources.json'
    supportManifestSha256 = $supportManifestSha256
    commands = @(
        '$HOME/.cargo/bin/cargo.exe metadata --locked --offline --format-version 1 --filter-platform x86_64-pc-windows-msvc',
        '$HOME/.cargo/bin/cargo.exe tree --locked --offline --target x86_64-pc-windows-msvc --edges normal,build --prefix none --format "{p}"'
    )
    counts = [ordered]@{
        lockfilePackages = $lockPackageCount
        metadataPackages = $packages.Count
        activePackages = $packageManifests.Count
        excludedMetadataOnly = $metadataOnly.Count
        completePackages = $packageManifests.Count - $gapPackageCount
        gapPackages = $gapPackageCount
        explicitGapEntries = $allGaps.Count
        noticeFiles = $noticeFileCount
        mplSourcePackages = $mplEntries.Count
        upstreamResolvedPackages = @($packageManifests | Where-Object { $_.upstreamProvenance -and $_.upstreamProvenance.status -eq 'resolved' }).Count
        packagesWithReviewNotes = @($packageManifests | Where-Object { @($_.reviewNotes).Count -gt 0 }).Count
        disclosureCount = $allDisclosures.Count
        packagesWithDisclosures = @($packageManifests | Where-Object { @($_.disclosures).Count -gt 0 }).Count
    }
    mplLicenseText = $mplLicenseSourceNotice
    mplSources = @($mplEntries | Sort-Object name, version)
    gaps = @($allGaps | Sort-Object package, version, code)
    disclosures = @($allDisclosures)
    excludedMetadataOnly = @($metadataOnly | Sort-Object name, version)
    packages = @($packageManifests)
}
$manifestJson = ($manifest | ConvertTo-Json -Depth 14) -replace "`r`n", "`n"
[System.IO.File]::WriteAllText((Join-Path $OutputDirectory 'manifest.json'), ($manifestJson + "`n"), [System.Text.UTF8Encoding]::new($false))

$csvColumns = @('name', 'version', 'scope', 'license_normalized', 'status', 'license_notice_count', 'notice_files', 'gap_codes', 'gap_messages', 'mpl_source_archive', 'mpl_source_extracted')
$csvLines = [System.Collections.Generic.List[string]]::new()
$csvLines.Add(($csvColumns | ForEach-Object { Escape-CsvField $_ }) -join ',')
foreach ($packageManifest in $packageManifests) {
    $record = [ordered]@{
        name = $packageManifest.name
        version = $packageManifest.version
        scope = $packageManifest.scope
        license_normalized = $packageManifest.licenseNormalized
        status = $packageManifest.status
        license_notice_count = @($packageManifest.notices).Count
        notice_files = (@($packageManifest.notices | ForEach-Object { $_.path }) -join ';')
        gap_codes = (@($packageManifest.gaps | ForEach-Object { $_.code }) -join ';')
        gap_messages = (@($packageManifest.gaps | ForEach-Object { $_.message }) -join ' | ')
        mpl_source_archive = if ($packageManifest.mplSource) { $packageManifest.mplSource.archive } else { '' }
        mpl_source_extracted = if ($packageManifest.mplSource) { $packageManifest.mplSource.extractedSource } else { '' }
    }
    $csvLines.Add((($csvColumns | ForEach-Object { Escape-CsvField $record[$_] }) -join ','))
}
[System.IO.File]::WriteAllText((Join-Path $OutputDirectory 'manifest.csv'), (($csvLines -join "`n") + "`n"), [System.Text.UTF8Encoding]::new($false))

# Final self-check of manifest links before reporting success.
$writtenManifest = [System.IO.File]::ReadAllText((Join-Path $OutputDirectory 'manifest.json')) | ConvertFrom-Json
$verifiedNotices = 0
foreach ($packageManifest in @($writtenManifest.packages)) {
    foreach ($notice in @($packageManifest.notices)) {
        $full = Resolve-UnderRoot -Root $OutputDirectory -RelativePath $notice.path -Label 'final manifest notice path'
        if (-not (Test-Path -LiteralPath $full -PathType Leaf)) { throw "Final manifest check failed: missing $($notice.path)" }
        if ((Get-FileSha256 -Path $full) -ne $notice.sha256) { throw "Final manifest check failed: hash mismatch $($notice.path)" }
        $verifiedNotices++
    }
}

Write-Output "Desktop crate notices assembled in $OutputDirectory"
Write-Output "Active packages: $($packageManifests.Count); notice files: $verifiedNotices; MPL source packages: $($mplEntries.Count); explicit gap entries: $($allGaps.Count) across $gapPackageCount packages; disclosures: $($allDisclosures.Count)."
if ($allGaps.Count -gt 0) {
    foreach ($gap in ($allGaps | Sort-Object package, version, code)) {
        Write-Output "GAP $($gap.package) $($gap.version) [$($gap.code)] $($gap.message)"
    }
}
if ($FailOnGaps -and $allGaps.Count -gt 0) {
    throw "Explicit notice/source gaps remain ($($allGaps.Count) entries); see $OutputDirectory\manifest.json"
}
