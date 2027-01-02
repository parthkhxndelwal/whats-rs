# Generates the locked Windows desktop Cargo license inventory for docs/desktop-licenses/.
# Offline only and read-only with respect to Cargo: runs cargo metadata and cargo tree
# (no build, no network). Requires PowerShell 7+ and the Windows target cache populated.
#
# Usage:
#   pwsh -NoProfile -File docs/desktop-licenses/generate-inventory.ps1
# Optional:
#   -CargoPath <cargo.exe> -DesktopDirectory <dir> -OutputDirectory <dir>
[CmdletBinding()]
param(
    [string]$CargoPath,
    [string]$DesktopDirectory,
    [string]$OutputDirectory
)

$ErrorActionPreference = 'Stop'

$script:RepoRoot = [System.IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..\..'))
if (-not $DesktopDirectory) {
    $DesktopDirectory = Join-Path $script:RepoRoot 'desktop'
}
if (-not $OutputDirectory) {
    $OutputDirectory = $PSScriptRoot
}
if (-not $CargoPath) {
    $CargoPath = Join-Path $HOME '.cargo/bin/cargo.exe'
}
$DesktopDirectory = [System.IO.Path]::GetFullPath($DesktopDirectory)
$OutputDirectory = [System.IO.Path]::GetFullPath($OutputDirectory)
$CargoPath = [System.IO.Path]::GetFullPath($CargoPath)

if (-not (Test-Path -LiteralPath $CargoPath -PathType Leaf)) {
    throw "Cargo executable not found: $CargoPath"
}
if (-not (Test-Path -LiteralPath (Join-Path $DesktopDirectory 'Cargo.toml') -PathType Leaf)) {
    throw "Desktop Cargo.toml not found in: $DesktopDirectory"
}
New-Item -ItemType Directory -Force -Path $OutputDirectory | Out-Null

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
        throw "Command failed with exit code $($process.ExitCode):`n$FilePath $($Arguments -join ' ')`n$stderr"
    }
    return $stdout
}

function Get-FileSha256 {
    param([Parameter(Mandatory = $true)][string]$Path)
    return (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant()
}

function Escape-CsvField {
    param([AllowNull()][object]$Value)
    $text = if ($null -eq $Value) { '' } else { [string]$Value }
    if ($text -match '[",\r\n]') {
        return '"' + ($text -replace '"', '""') + '"'
    }
    return $text
}

function Write-CsvFile {
    param(
        [Parameter(Mandatory = $true)][string]$Path,
        [Parameter(Mandatory = $true)][string[]]$Columns,
        [Parameter(Mandatory = $true)][object[]]$Rows
    )
    $lines = [System.Collections.Generic.List[string]]::new()
    $lines.Add(($Columns | ForEach-Object { Escape-CsvField $_ }) -join ',')
    foreach ($row in $Rows) {
        $fields = foreach ($column in $Columns) {
            Escape-CsvField $row[$column]
        }
        $lines.Add($fields -join ',')
    }
    [System.IO.File]::WriteAllText($Path, (($lines -join "`n") + "`n"), [System.Text.UTF8Encoding]::new($false))
}

function Normalize-LicenseExpression {
    param([AllowNull()][string]$Raw)
    if (-not $Raw) { return '' }
    # Crates in this graph use Cargo's historical slash-separated dual-license form.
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
    $directoryParts = if ($RelativeDirectory -and $RelativeDirectory -ne '.') {
        $RelativeDirectory -split '[\\/]'
    } else { @() }
    if ($directoryParts | Where-Object { $_ -in @('license', 'licenses', 'licence', 'licences', 'legal') }) {
        return $true
    }
    if (($directoryParts | Where-Object { $_.ToLowerInvariant() -eq 'fonts' }) -and $extension -eq '.txt') {
        return $true
    }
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
            if ($fullSubdirectory -ne $Root -and $AllPackageRoots.Contains($fullSubdirectory)) {
                continue
            }
            $relativeSubdirectory = [System.IO.Path]::GetRelativePath($Root, $fullSubdirectory)
            $depth = ($relativeSubdirectory -split '[\\/]').Count
            if ($depth -lt $MaxDepth) {
                $stack.Push($fullSubdirectory)
            }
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

$cargoVersion = (Invoke-ProcessCapture -FilePath $CargoPath -Arguments @('--version') -WorkingDirectory $DesktopDirectory).Trim()
$metadataArguments = @(
    'metadata', '--locked', '--offline', '--format-version', '1',
    '--filter-platform', 'x86_64-pc-windows-msvc'
)
$treeArguments = @(
    'tree', '--locked', '--offline', '--target', 'x86_64-pc-windows-msvc',
    '--edges', 'normal,build', '--prefix', 'none', '--format', '{p}'
)
$metadataText = Invoke-ProcessCapture -FilePath $CargoPath -Arguments $metadataArguments -WorkingDirectory $DesktopDirectory
$treeText = Invoke-ProcessCapture -FilePath $CargoPath -Arguments $treeArguments -WorkingDirectory $DesktopDirectory
$metadata = $metadataText | ConvertFrom-Json
$packages = @($metadata.packages)
if ($packages.Count -eq 0) { throw 'cargo metadata returned no packages.' }

$cargoTomlSha256 = Get-FileSha256 -Path (Join-Path $DesktopDirectory 'Cargo.toml')
$cargoLockPath = Join-Path $DesktopDirectory 'Cargo.lock'
$cargoLockSha256 = Get-FileSha256 -Path $cargoLockPath

# Registry checksums from the lockfile (metadata intentionally does not expose them).
$lockChecksums = @{}
$lockPackageCount = 0
if (Test-Path -LiteralPath $cargoLockPath -PathType Leaf) {
    $lockText = [System.IO.File]::ReadAllText($cargoLockPath)
    $lockPackageCount = [regex]::Matches($lockText, '(?m)^\[\[package\]\]\s*$').Count
    foreach ($block in ($lockText -split '(?m)^\[\[package\]\]\s*$')) {
        $nameMatch = [regex]::Match($block, '(?m)^name = "([^"]+)"')
        $versionMatch = [regex]::Match($block, '(?m)^version = "([^"]+)"')
        $sourceMatch = [regex]::Match($block, '(?m)^source = "([^"]+)"')
        $checksumMatch = [regex]::Match($block, '(?m)^checksum = "([^"]+)"')
        if ($nameMatch.Success -and $versionMatch.Success -and $sourceMatch.Success -and $checksumMatch.Success) {
            $lockChecksums["$($nameMatch.Groups[1].Value)|$($versionMatch.Groups[1].Value)|$($sourceMatch.Groups[1].Value)"] = $checksumMatch.Groups[1].Value
        }
    }
}

# Package lookup and package-root set (used to avoid attributing nested sibling crates).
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

# Active package set from cargo tree (the feature-resolved graph for this target).
$activeKeys = [System.Collections.Generic.HashSet[string]]::new([System.StringComparer]::Ordinal)
foreach ($line in ($treeText -split "`r?`n")) {
    $trimmed = $line.Trim()
    if (-not $trimmed) { continue }
    $match = [regex]::Match($trimmed, '^(.*) v([^ ]+)(?: \(.*\))?$')
    if (-not $match.Success) { continue }
    [void]$activeKeys.Add("$($match.Groups[1].Value)|$($match.Groups[2].Value)")
}
foreach ($key in $activeKeys) {
    if (-not $packageByKey.ContainsKey($key)) { throw "cargo tree package not found in metadata: $key" }
}
$activeIds = [System.Collections.Generic.HashSet[string]]::new([System.StringComparer]::Ordinal)
foreach ($package in $packages) {
    if ($activeKeys.Contains("$($package.name)|$($package.version)")) {
        [void]$activeIds.Add($package.id)
    }
}

# Active dependency graph edges, classified by Cargo edge kind.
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
        if ($kinds.Count -eq 0) {
            $kinds = @([pscustomobject]@{ kind = $null })
        }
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
$activeIdsWithoutScope = $activeIds | Where-Object { -not ($runtimeIds.Contains($_) -or $buildIds.Contains($_)) }
if ($activeIdsWithoutScope) { throw "Active packages without runtime/build scope: $((@($activeIdsWithoutScope)) -join ', ')" }

$licenseIdRequirements = [ordered]@{
    'MIT'                  = 'include copyright + MIT permission notice'
    'Apache-2.0'           = 'include Apache-2.0 text; preserve NOTICE/attribution; mark changed files if source distributed'
    'BSD-2-Clause'         = 'include copyright, conditions + disclaimer in distribution materials'
    'BSD-3-Clause'         = 'include copyright, conditions + disclaimer in distribution materials; no endorsement'
    'ISC'                  = 'include copyright + ISC permission notice'
    'Zlib'                 = 'include Zlib notice; mark altered source if source distributed'
    'MPL-2.0'              = 'include MPL-2.0 text; make source for covered files available and tell recipients how to obtain it; mark modifications'
    'Unicode-3.0'          = 'include Unicode copyright + permission notice'
    'Unlicense'            = 'public-domain-style dedication; no attribution condition; retain notice'
    'OFL-1.1'              = 'include font copyright notice + OFL-1.1 text; observe Reserved Font Name if modified'
    'Ubuntu-font-1.0'      = 'include font copyright/trademark notice + Ubuntu Font Licence 1.0; observe naming terms'
    'BSL-1.0'              = 'include copyright + BSL-1.0 text (binary object-code exception noted; review)'
    'CDLA-Permissive-2.0'  = 'include CDLA-Permissive-2.0 notice/license with the data'
    'MIT-0'                = 'no attribution required; retain notice'
    '0BSD'                 = 'no attribution required; retain notice'
    'GPL-2.0-only'         = 'OR alternative in self_cell; elect Apache-2.0 and record election (legal review)'
    'blessing'             = 'SQLite public-domain blessing; preserve/record notice'
    'WTFPL'                = 'LibTomCrypt dual public-domain/WTFPL; preserve/record notice'
}

$reviewNotes = @{
    'whats-rs@1.0.0' = 'First-party package under desktop/LICENSE (MIT, Copyright (c) 2026 Carmine Paolino); built on imported upstream source, not a third-party crate.'
    'sqlcipher-src@420.0.0+sqlcipher-4.20.0-sqlite-3.54.1-libtomcrypt-1.18.2' = 'Build dependency whose C sources are compiled into libsqlite3-sys and linked. Bundles SQLCipher 4.20.0 (BSD-3-Clause, sqlcipher/LICENSE-sqlcipher), libtomcrypt 1.18.2 (public domain/WTFPL, sqlcipher/LICENSE-libtomcrypt), and SQLite 3.54.1 (public-domain blessing in sqlite3.h). Metadata uses non-SPDX "blessing"; include all nested notices; legal review required.'
    'openssl-src@300.6.1+3.6.3' = 'Build dependency that builds bundled OpenSSL 3.6.3 (VERSION.dat) under Apache-2.0 (openssl/LICENSE.txt), linked through openssl-sys. Include crate MIT/Apache texts and bundled OpenSSL LICENSE.txt; review before release.'
    'openssl-sys@0.9.117' = 'Crate MIT; links OpenSSL built by openssl-src; include OpenSSL Apache-2.0 notice with bundle.'
    'libsqlite3-sys@0.40.0' = 'Crate MIT; feature bundled-sqlcipher-vendored-openssl compiles sqlcipher-src and openssl-src into linked native code.'
    'rusqlite@0.43.0' = 'Crate MIT; bundled SQLCipher and OpenSSL are linked through libsqlite3-sys.'
    'openh264@0.9.10' = 'BSD-2-Clause metadata but no license file in crate payload; upstream OpenH264 source in openh264-sys2/upstream/LICENSE is BSD-2-Clause. Source feature is active.'
    'openh264-sys2@0.9.10' = 'Builds bundled OpenH264 C++/asm source (source feature active). Include upstream/LICENSE. tests/reference/BINARY_LICENSE.txt describes Cisco prebuilt-binary AVC/H.264 patent terms and is not the source build; patent/licensing review required before release.'
    'libwebp-sys2@0.1.11' = 'Binding BSD-3-Clause (LICENSE, Masaki Hara); bundled libwebp c_src is BSD-3-Clause (c_src/COPYING, Google) with WebM patent grant (c_src/PATENTS) and c_src/AUTHORS. On MSVC build.rs may use vcpkg/system libwebp before bundled source; verify release linkage.'
    'libwebp-sys2@0.2.0' = 'Wrapper/binding BSD-3-Clause plus bundled libwebp c_src BSD-3-Clause (c_src/COPYING), c_src/PATENTS and c_src/AUTHORS; both 0.1.11 and 0.2.0 are active; include both copyright notices and PATENTS.'
    'opusic-sys@0.7.5' = 'Bundles libopus 1.6.1 through CMake (bundled default feature active). Include Opus BSD-3-Clause license and patent-license URLs in LICENSE and opus/COPYING, plus opus/AUTHORS.'
    'opus@0.4.0' = 'Opus wrapper (MIT/Apache-2.0) over opusic-sys.'
    'ring@0.17.14' = 'Apache-2.0 AND ISC. Bundles BoringSSL-derived C/asm (Apache-2.0, LICENSE-BoringSSL), fiat-crypto (Apache-2.0, third_party/fiat/LICENSE), once_cell polyfill (MIT/Apache-2.0), and LICENSE-other-bits ISC text; include all notices.'
    'sonora@0.2.0' = 'BSD-3-Clause port of WebRTC audio processing (AEC3/NS/AGC2); preserve LICENSE copyrights (WebRTC Project Authors, Arun Raghavan and contributors, dignifiedquire).'
    'sonora-aec3@0.2.0' = 'BSD-3-Clause metadata but no license file in crate payload; same copyright/license text is cached in sonora/LICENSE (WebRTC Project Authors etc.); preserve notice.'
    'symphonia-codec-aac@0.5.5' = 'MPL-2.0 package payload lacks a license file. Include MPL-2.0 text and source availability/offer; review AAC patent/licensing position separately (not legal clearance).'
    'epaint_default_fonts@0.38.0' = 'Runtime embeds Hack-Regular.ttf (MIT + Bitstream Vera reserved names "Bitstream"/"Vera"), NotoEmoji-Regular.ttf (OFL-1.1), Ubuntu-Light.ttf (Ubuntu Font Licence 1.0), emoji-icon-font.ttf and derived egui-icons.ttf (MIT, John Slegers). Metadata omits Hack/Bitstream Vera and emoji-icon MIT, and OFL.txt/UFL.txt in package contain license text without a copyright holder line. Include fonts/Hack-Regular.txt, OFL.txt, UFL.txt, emoji-icon-font-mit-license.txt, egui-icons.txt and missing copyright notices; review RFN/modification terms.'
    'fastframe-fonts@0.20.0' = 'Runtime embeds InterVariable.ttf (Inter 4.001) under OFL-1.1; include fonts/Inter-LICENSE.txt (Copyright 2016 The Inter Project Authors) and repo-root MIT LICENSE. Test-fixture font OFL files are not runtime assets.'
    'fastframe-icons@0.20.0' = 'MIT crate plus ISC Lucide icons and Feather-derived MIT icons in icons/lucide/LICENSE.txt; include both texts and repo-root MIT LICENSE.'
    'fastframe-ui@0.20.0' = 'MIT AND Apache-2.0 AND ISC. NOTICE attributes gpui-kit (Apache-2.0, Longbridge), shadcn/ui (MIT), and Lucide (ISC) + Feather (MIT). Include NOTICE, full Apache-2.0 license text (not present in package; obtain from cached crate or upstream), src/icon/lucide/LICENSE.txt, and repo-root MIT LICENSE; mark changes if source distributed.'
    'fastframe-emoji@0.20.0' = 'MIT crate. tests/fixtures Noto font subsets/OFL.txt are inside cfg(test) modules and not compiled into the release binary (verified in source); not a release notice driver.'
    'waproto@0.8.0' = 'MIT AND Apache-2.0. NOTICE attributes buffa 0.9.2 Apache-2.0; licenses/BUFFA-APACHE-2.0 and repo-root MIT LICENSE are cached. Include NOTICE, BUFFA license, and MIT notice.'
    'wacore-libsignal@0.8.0' = 'MIT AND BSD-3-Clause. src/curve/LICENSE is BSD-3-Clause (isis agora lovecruft, Henry de Valence); include it and repo-root MIT LICENSE.'
    'wacore@0.8.0' = 'MIT crate; depends on wacore-libsignal (BSD-3-Clause curve notice) and shares repo-root MIT LICENSE.'
    'whatsapp-rust@0.8.0' = 'Repo-root package under MIT LICENSE (Copyright (c) 2025 Joao Lucas de Oliveira Lopes); workspace crates share that license and add nested notices noted on their rows.'
    'regex-syntax@0.6.29' = 'Metadata says MIT OR Apache-2.0, but package ships Unicode data tables under src/unicode_tables/LICENSE-UNICODE (Unicode Inc. license agreement, Copyright 1991-2018). Include Unicode notice/license.'
    'regex-syntax@0.8.11' = 'Metadata says MIT OR Apache-2.0, but package ships Unicode data tables under src/unicode_tables/LICENSE-UNICODE (Unicode Inc. license agreement, Copyright 1991-2018). Include Unicode notice/license.'
    'emojis@0.9.1' = 'Metadata (MIT OR Apache-2.0) AND Unicode-3.0; LICENSE-MIT, LICENSE-APACHE, LICENSE-UNICODE present; include all.'
    'unicode-ident@1.0.24' = 'Metadata (MIT OR Apache-2.0) AND Unicode-3.0; include Unicode notice and MIT/Apache files (LICENSE-UNICODE present).'
    'unicode-properties@0.1.5' = 'Metadata (MIT OR Apache-2.0) AND Unicode-3.0; include Unicode notice, COPYRIGHT, and MIT/Apache files.'
    'enum-map@3.1.0' = 'Metadata MIT OR Apache-2.0; package also contains LICENSES/CC0-1.0.txt not referenced by metadata or README. Clarify applicability and include text if applicable.'
    'enum-map-derive@1.0.1' = 'Metadata MIT OR Apache-2.0; package also contains LICENSES/CC0-1.0.txt not referenced by metadata or README. Clarify applicability and include text if applicable.'
    'self_cell@1.3.0' = 'Apache-2.0 OR GPL-2.0-only; package includes LICENSE-APACHE and LICENSE-GPLv2. If Apache-2.0 is elected, include Apache-2.0 text/notice and record election (legal review).'
    'webpki-roots@1.0.10' = 'CDLA-Permissive-2.0 data license; LICENSE cached; include license/notice.'
    'clipboard-win@5.4.3' = 'BSL-1.0 metadata, but package payload has no license file. Obtain/include BSL-1.0 text and copyright notice; binary object-code exception noted for review.'
    'option-ext@0.2.0' = 'MPL-2.0; LICENSE.txt contains full MPL-2.0 text. Include text and satisfy MPL source availability/notice for covered files.'
    'symphonia@0.5.5' = 'MPL-2.0 package payload lacks a license file (symphonia crate family). Include MPL-2.0 text and source availability/offer for covered files.'
    'symphonia-bundle-mp3@0.5.5' = 'MPL-2.0 package payload lacks a license file (symphonia crate family). Include MPL-2.0 text and source availability/offer for covered files.'
    'symphonia-codec-pcm@0.5.5' = 'MPL-2.0 package payload lacks a license file (symphonia crate family). Include MPL-2.0 text and source availability/offer for covered files.'
    'symphonia-codec-vorbis@0.5.5' = 'MPL-2.0 package payload lacks a license file (symphonia crate family). Include MPL-2.0 text and source availability/offer for covered files.'
    'symphonia-core@0.5.5' = 'MPL-2.0 package payload lacks a license file (symphonia crate family). Include MPL-2.0 text and source availability/offer for covered files.'
    'symphonia-format-isomp4@0.5.5' = 'MPL-2.0 package payload lacks a license file (symphonia crate family). Include MPL-2.0 text and source availability/offer for covered files.'
    'symphonia-format-ogg@0.5.5' = 'MPL-2.0 package payload lacks a license file (symphonia crate family). Include MPL-2.0 text and source availability/offer for covered files.'
    'symphonia-format-riff@0.5.5' = 'MPL-2.0 package payload lacks a license file (symphonia crate family). Include MPL-2.0 text and source availability/offer for covered files.'
    'symphonia-metadata@0.5.5' = 'MPL-2.0 package payload lacks a license file (symphonia crate family). Include MPL-2.0 text and source availability/offer for covered files.'
    'symphonia-utils-xiph@0.5.5' = 'MPL-2.0 package payload lacks a license file (symphonia crate family). Include MPL-2.0 text and source availability/offer for covered files.'
    'dpi@0.1.1' = 'Git winit fork package Apache-2.0; license is in winit repo-root LICENSE and/or dpi/LICENSE; separate from crates.io dpi 0.1.2.'
    'dpi@0.1.2' = 'Crates.io package declares Apache-2.0 AND MIT; both texts needed; separate from git winit dpi 0.1.1.'
}

$rows = [System.Collections.Generic.List[object]]::new()
$activeLicenseCounts = [ordered]@{}
$scopeCounts = [ordered]@{ 'runtime' = 0; 'runtime+build' = 0; 'build-only' = 0; 'metadata-only' = 0 }
$gapRows = [System.Collections.Generic.List[object]]::new()
$metadataOnlyRows = [System.Collections.Generic.List[object]]::new()

foreach ($package in ($packages | Sort-Object name, version, source)) {
    $key = "$($package.name)|$($package.version)"
    $isActive = $activeIds.Contains($package.id)
    if (-not $isActive) {
        $scope = 'metadata-only'
    } elseif ($runtimeIds.Contains($package.id) -and $buildIds.Contains($package.id)) {
        $scope = 'runtime+build'
    } elseif ($runtimeIds.Contains($package.id)) {
        $scope = 'runtime'
    } else {
        $scope = 'build-only'
    }
    $scopeCounts[$scope] = [int]$scopeCounts[$scope] + 1

    $source = if ($null -eq $package.source) { '' } else { [string]$package.source }
    $sourceKind = 'path'; $gitUrl = ''; $gitRef = ''; $gitRev = ''
    if ($source -like 'registry+*') {
        $sourceKind = 'registry'
    } elseif ($source -like 'git+*') {
        $sourceKind = 'git'
        $withoutPrefix = $source.Substring(4)
        $hashIndex = $withoutPrefix.LastIndexOf('#')
        if ($hashIndex -ge 0) {
            $gitRev = $withoutPrefix.Substring($hashIndex + 1)
            $beforeHash = $withoutPrefix.Substring(0, $hashIndex)
        } else {
            $beforeHash = $withoutPrefix
        }
        $queryIndex = $beforeHash.IndexOf('?')
        if ($queryIndex -ge 0) {
            $gitUrl = $beforeHash.Substring(0, $queryIndex)
            $gitRef = $beforeHash.Substring($queryIndex + 1)
        } else {
            $gitUrl = $beforeHash
        }
    }
    $checksum = ''
    if ($sourceKind -eq 'registry' -and $lockChecksums.ContainsKey("$($package.name)|$($package.version)|$source")) {
        $checksum = $lockChecksums["$($package.name)|$($package.version)|$source"]
    }

    $licenseRaw = if ($null -eq $package.license) { '' } else { [string]$package.license }
    $licenseNormalized = Normalize-LicenseExpression $licenseRaw
    $licenseIds = @(Get-LicenseIds $licenseNormalized)
    $expressionFlags = [System.Collections.Generic.List[string]]::new()
    if ($licenseRaw -match '/') { $expressionFlags.Add('non-standard-slash') }
    if ($licenseRaw -match '\bAND\b') { $expressionFlags.Add('and-all-apply') }
    if ($licenseRaw -match '\bOR\b') { $expressionFlags.Add('or-choice') }
    $validObservedIds = @('MIT', 'Apache-2.0', 'BSD-2-Clause', 'BSD-3-Clause', 'ISC', 'Zlib', 'MPL-2.0', 'Unicode-3.0', 'Unlicense', 'OFL-1.1', 'Ubuntu-font-1.0', 'BSL-1.0', 'CDLA-Permissive-2.0', 'MIT-0', '0BSD', 'GPL-2.0-only', 'WTFPL')
    foreach ($id in $licenseIds) {
        if ($id -notin $validObservedIds) { $expressionFlags.Add("non-spdx-or-unknown-identifier:$id") }
    }
    if ($licenseIds -contains 'MPL-2.0') { $expressionFlags.Add('mpl-source-availability') }
    if ($licenseIds -contains 'GPL-2.0-only') { $expressionFlags.Add('gpl-alternative-review') }
    if ($licenseIds -contains 'BSL-1.0') { $expressionFlags.Add('bsl-binary-exception-review') }
    if ($licenseIds -contains 'CDLA-Permissive-2.0') { $expressionFlags.Add('data-license-review') }

    $requirements = [System.Collections.Generic.List[string]]::new()
    foreach ($id in $licenseIds) {
        if ($licenseIdRequirements.Contains($id)) {
            $requirements.Add("$id`: $($licenseIdRequirements[$id])")
        } else {
            $requirements.Add("$id`: review required")
        }
    }
    if ($requirements.Count -eq 0) { $requirements.Add('no license metadata: review required') }

    $packageRoot = [System.IO.Path]::GetFullPath((Split-Path -Parent $package.manifest_path))
    $localFiles = @(Get-PackageLicenseFiles -Root $packageRoot -AllPackageRoots $packageRoots -MaxDepth 6)
    $rootLevelFiles = @($localFiles | Where-Object { $_ -notmatch '/' })
    $embeddedFiles = @($localFiles | Where-Object { $_ -match '/' })

    $repoLicenseFiles = @()
    $repoRoot = $null
    if ($sourceKind -eq 'git') {
        $checkoutMatch = [regex]::Match($package.manifest_path, '^(.+?[\\/]checkouts[\\/][^\\/]+[\\/][^\\/]+)')
        if ($checkoutMatch.Success) {
            $repoRoot = $checkoutMatch.Groups[1].Value
            if ([System.IO.Path]::GetFullPath($packageRoot) -ne [System.IO.Path]::GetFullPath($repoRoot)) {
                $repoLicenseFiles = @(Get-RepoRootLicenseFiles -RepoRoot $repoRoot)
            }
        }
    }
    $hasLicenseText = ($rootLevelFiles.Count + $embeddedFiles.Count + $repoLicenseFiles.Count) -gt 0
    $licenseTextStatus = if ($hasLicenseText) { 'yes' } else { 'no' }

    $noteKey = "$($package.name)@$($package.version)"
    $reviewNote = ''
    if ($reviewNotes.ContainsKey($noteKey)) {
        $reviewNote = $reviewNotes[$noteKey]
    } elseif ($reviewNotes.ContainsKey($package.name)) {
        $reviewNote = $reviewNotes[$package.name]
    }

    $crateKinds = @($package.targets | ForEach-Object { $_.kind } | ForEach-Object { $_ } | Sort-Object -Unique) -join ';'

    $row = [ordered]@{
        name = $package.name
        version = $package.version
        scope = $scope
        active_in_cargo_tree = if ($isActive) { 'yes' } else { 'no' }
        crate_kinds = $crateKinds
        source_kind = $sourceKind
        source = $source
        git_url = $gitUrl
        git_ref = $gitRef
        git_rev = $gitRev
        repository = if ($null -eq $package.repository) { '' } else { [string]$package.repository }
        checksum = $checksum
        license_raw = $licenseRaw
        license_normalized = $licenseNormalized
        license_ids = ($licenseIds -join ';')
        expression_flags = ($expressionFlags.ToArray() -join ';')
        license_text_in_cache = $licenseTextStatus
        package_license_files = ($rootLevelFiles -join ';')
        embedded_license_files = ($embeddedFiles -join ';')
        repo_license_files = ($repoLicenseFiles -join ';')
        notice_source_requirements = ($requirements.ToArray() -join ' | ')
        review_notes = $reviewNote
    }
    $rows.Add($row)

    if ($isActive) {
        $countKey = if ($licenseNormalized) { $licenseNormalized } else { '(none)' }
        if (-not $activeLicenseCounts.Contains($countKey)) { $activeLicenseCounts[$countKey] = 0 }
        $activeLicenseCounts[$countKey] = [int]$activeLicenseCounts[$countKey] + 1
        if (-not $hasLicenseText) {
            $gapRows.Add([ordered]@{
                name = $package.name
                version = $package.version
                scope = $scope
                license_raw = $licenseRaw
                license_normalized = $licenseNormalized
                source = $source
                repository = if ($null -eq $package.repository) { '' } else { [string]$package.repository }
                review_notes = $reviewNote
            })
        }
    } else {
        $metadataOnlyRows.Add([ordered]@{
            name = $package.name
            version = $package.version
            license_raw = $licenseRaw
            license_normalized = $licenseNormalized
            source = $source
            repository = if ($null -eq $package.repository) { '' } else { [string]$package.repository }
            license_text_in_cache = $licenseTextStatus
            review_notes = $reviewNote
        })
    }
}

$inventoryColumns = @(
    'name', 'version', 'scope', 'active_in_cargo_tree', 'crate_kinds',
    'source_kind', 'source', 'git_url', 'git_ref', 'git_rev', 'repository', 'checksum',
    'license_raw', 'license_normalized', 'license_ids', 'expression_flags',
    'license_text_in_cache', 'package_license_files', 'embedded_license_files',
    'repo_license_files', 'notice_source_requirements', 'review_notes'
)
Write-CsvFile -Path (Join-Path $OutputDirectory 'inventory.csv') -Columns $inventoryColumns -Rows $rows.ToArray()

$gapColumns = @('name', 'version', 'scope', 'license_raw', 'license_normalized', 'source', 'repository', 'review_notes')
Write-CsvFile -Path (Join-Path $OutputDirectory 'license-text-gaps.csv') -Columns $gapColumns -Rows @($gapRows | Sort-Object name, version)

$metadataOnlyColumns = @('name', 'version', 'license_raw', 'license_normalized', 'source', 'repository', 'license_text_in_cache', 'review_notes')
Write-CsvFile -Path (Join-Path $OutputDirectory 'metadata-only.csv') -Columns $metadataOnlyColumns -Rows @($metadataOnlyRows | Sort-Object name, version)

$licenseCountsSorted = [ordered]@{}
foreach ($entry in ($activeLicenseCounts.GetEnumerator() | Sort-Object @{ Expression = 'Value'; Descending = $true }, @{ Expression = 'Key'; Descending = $false })) {
    $licenseCountsSorted[$entry.Key] = [int]$entry.Value
}
$metadataOnlyLicenseCounts = [ordered]@{}
foreach ($row in $metadataOnlyRows) { $k = if ($row.license_normalized) { $row.license_normalized } else { '(none)' }; if (-not $metadataOnlyLicenseCounts.Contains($k)) { $metadataOnlyLicenseCounts[$k] = 0 }; $metadataOnlyLicenseCounts[$k] = [int]$metadataOnlyLicenseCounts[$k] + 1 }
$metadataOnlyLicenseSorted = [ordered]@{}
foreach ($entry in ($metadataOnlyLicenseCounts.GetEnumerator() | Sort-Object @{ Expression = 'Value'; Descending = $true }, @{ Expression = 'Key'; Descending = $false })) {
    $metadataOnlyLicenseSorted[$entry.Key] = [int]$entry.Value
}
$activeCount = @($rows | Where-Object { $_.active_in_cargo_tree -eq 'yes' }).Count
$metadataOnlyCount = @($rows | Where-Object { $_.active_in_cargo_tree -eq 'no' }).Count
$runtimeEdgeCount = @($rows | Where-Object { $_.scope -in @('runtime', 'runtime+build') }).Count
$summary = [ordered]@{
    target = 'x86_64-pc-windows-msvc'
    offline = $true
    locked = $true
    build_performed = $false
    generated_by = 'docs/desktop-licenses/generate-inventory.ps1'
    cargo_version = $cargoVersion
    desktop_rust_toolchain_channel = '1.100.1'
    cargo_toml_sha256 = $cargoTomlSha256
    cargo_lock_sha256 = $cargoLockSha256
    commands = @(
        '$HOME/.cargo/bin/cargo.exe metadata --locked --offline --format-version 1 --filter-platform x86_64-pc-windows-msvc',
        '$HOME/.cargo/bin/cargo.exe tree --locked --offline --target x86_64-pc-windows-msvc --edges normal,build --prefix none --format "{p}"'
    )
    counts = [ordered]@{
        lockfile_packages = $lockPackageCount
        metadata_packages = $packages.Count
        active_in_cargo_tree = $activeCount
        metadata_only = $metadataOnlyCount
        runtime_normal_edges = $runtimeEdgeCount
        runtime_only_packages = [int]$scopeCounts['runtime']
        runtime_and_build_packages = [int]$scopeCounts['runtime+build']
        build_only_packages = [int]$scopeCounts['build-only']
        active_missing_license_text_in_cache = @($gapRows).Count
    }
    active_license_expression_counts = $licenseCountsSorted
    metadata_only_license_expression_counts = $metadataOnlyLicenseSorted
}
[System.IO.File]::WriteAllText(
    (Join-Path $OutputDirectory 'summary.json'),
    (($summary | ConvertTo-Json -Depth 8) + "`n"),
    [System.Text.UTF8Encoding]::new($false)
)

Write-Output "Wrote $($rows.Count) inventory rows ($activeCount active, $metadataOnlyCount metadata-only), $($gapRows.Count) active license-text gaps to $OutputDirectory"
