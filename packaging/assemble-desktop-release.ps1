# Builds the versioned desktop release assets from a strict package-desktop ZIP:
# - validates the extracted package layout and notice/disclosure manifest;
# - writes the versioned portable ZIP with a nested root folder
#   whats-rs-v<version>-x86_64-pc-windows-msvc/ containing the full package plus
#   whats-rs-portable.txt ("whats-rs-portable-v1\n"), as fastframe-update expects;
# - compiles the maintained per-user Inno Setup installer from the unmodified
#   extracted package as whats-rs-v<version>-x86_64-pc-windows-msvc-setup.exe
#   (the portable marker is never added to the installer stage);
# - writes per-asset ".sha256" sidecars and a sorted consolidated checksums.txt;
# - re-verifies the written hashes before returning.
# Inno Setup 6.3+ (ISCC.exe) is required unless -SkipInstaller is passed for a
# local layout/checksum smoke. Release CI does not pass -SkipInstaller.
# Usage:
#   ./packaging/assemble-desktop-release.ps1 -PackageZip <zip> -Version <version>
#       -OutputDirectory <new-or-empty-dir> [-IsccPath <ISCC.exe>]
#       [-IconPath <icon.ico>] [-RequireCandidateBridge] [-SkipInstaller]
#Requires -Version 7.0
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$PackageZip,
    [Parameter(Mandatory)][string]$Version,
    [Parameter(Mandatory)][string]$OutputDirectory,
    [string]$IsccPath,
    [string]$IconPath,
    [switch]$RequireCandidateBridge,
    [switch]$SkipInstaller
)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true

if ($Version -notmatch '^([0-9]+)\.([0-9]+)\.([0-9]+)(?:-[0-9A-Za-z][0-9A-Za-z.-]*)?$') {
    throw "Invalid release version '$Version'; expected a desktop/Cargo.toml version without a leading v (for example 1.0.0)."
}
$numericVersion = "$($Matches[1]).$($Matches[2]).$($Matches[3]).0"

$repoRoot = [System.IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
$installerScript = Join-Path $repoRoot 'desktop\packaging\windows\whats-rs.iss'
if (!$IconPath) { $IconPath = Join-Path $repoRoot 'crates\dak\assets\icon.ico' }
$PackageZip = [System.IO.Path]::GetFullPath($PackageZip, (Get-Location).ProviderPath)
$IconPath = [System.IO.Path]::GetFullPath($IconPath, (Get-Location).ProviderPath)
$OutputDirectory = [System.IO.Path]::GetFullPath($OutputDirectory, (Get-Location).ProviderPath)

if (!(Test-Path -LiteralPath $PackageZip -PathType Leaf)) {
    throw "Package ZIP not found: $PackageZip"
}
if (!(Test-Path -LiteralPath $installerScript -PathType Leaf)) {
    throw "Installer script not found: $installerScript"
}
if (!(Test-Path -LiteralPath $IconPath -PathType Leaf)) {
    throw "Installer icon not found: $IconPath"
}
if (Test-Path -LiteralPath $OutputDirectory) {
    if (!(Test-Path -LiteralPath $OutputDirectory -PathType Container)) {
        throw "Output path exists and is not a directory: $OutputDirectory"
    }
    if (@(Get-ChildItem -LiteralPath $OutputDirectory -Force).Count -ne 0) {
        throw "Output directory must be new or empty (refusing to mix release assets): $OutputDirectory"
    }
} else {
    New-Item -ItemType Directory -Force -Path $OutputDirectory | Out-Null
}

$baseName = "whats-rs-v$Version-x86_64-pc-windows-msvc"
$portableRootName = $baseName
$portableMarkerName = 'whats-rs-portable.txt'
$portableMarkerContent = "whats-rs-portable-v1`n"
$portableName = "$baseName.zip"
$installerName = "$baseName-setup.exe"
$temp = Join-Path ([System.IO.Path]::GetTempPath()) ("whats-rs-release-" + [guid]::NewGuid())
$stage = Join-Path $temp 'stage'

try {
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    [System.IO.Compression.ZipFile]::ExtractToDirectory($PackageZip, $stage)

    if (Test-Path -LiteralPath (Join-Path $stage 'LOCAL-SMOKE-ONLY.txt')) {
        throw 'Refusing to assemble release assets from a non-distributable LOCAL-SMOKE-ONLY package.'
    }

    $requiredFiles = @(
        'whats-rs.exe',
        'runtime/node.exe',
        'bridge/bridge.mjs',
        'media/ffmpeg.exe',
        'media/ffplay.exe',
        'media/LICENSE.txt',
        'media/source.txt',
        'README.md',
        'LICENSE',
        'THIRD_PARTY_NOTICES.md',
        'UPSTREAM.md',
        'desktop/LICENSE',
        'desktop/THIRD-PARTY-NOTICES.md',
        'desktop-crates/CRATE-NOTICES.md',
        'desktop-crates/DISCLOSURES.md',
        'desktop-crates/SOURCE-AVAILABILITY.md',
        'desktop-crates/manifest.json',
        'licenses/Node.js-LICENSE.txt',
        'licenses/Baileys-LICENSE.txt'
    )
    foreach ($relative in $requiredFiles) {
        $path = Join-Path $stage ($relative -replace '/', '\')
        if (!(Test-Path -LiteralPath $path -PathType Leaf)) {
            throw "Package ZIP is missing required release payload: $relative"
        }
    }

    $candidateMarker = Join-Path $stage 'bridge\BAILEYS-PREVIEW.txt'
    if ($RequireCandidateBridge -and !(Test-Path -LiteralPath $candidateMarker -PathType Leaf)) {
        throw 'Release packaging requires the candidate bridge marker bridge/BAILEYS-PREVIEW.txt.'
    }

    $manifest = Get-Content -LiteralPath (Join-Path $stage 'desktop-crates\manifest.json') -Raw | ConvertFrom-Json
    if (@($manifest.gaps).Count -ne 0) {
        throw "Package ZIP carries $($manifest.gaps.Count) explicit desktop crate notice/source gaps; refusing release assembly."
    }
    if ($null -eq $manifest.PSObject.Properties['disclosures'] -or @($manifest.disclosures).Count -le 0) {
        throw 'Package ZIP is missing shipped desktop crate disclosures in desktop-crates/manifest.json.'
    }

    if (Test-Path -LiteralPath (Join-Path $stage $portableMarkerName)) {
        throw "Package ZIP unexpectedly contains root $portableMarkerName; refusing to nest a portable release."
    }

    # Build the portable ZIP with the layout fastframe-update expects:
    #   whats-rs-v<version>-x86_64-pc-windows-msvc/<all package files>
    #   whats-rs-v<version>-x86_64-pc-windows-msvc/whats-rs-portable.txt
    # The marker is written only into this archive, never into $stage, so the
    # installer built below does not install it.
    $portablePath = Join-Path $OutputDirectory $portableName
    $portableTempZip = Join-Path $temp $portableName
    Write-Output "Building nested portable ZIP ($portableRootName/ root, $portableMarkerName marker)..."
    $portableArchive = [System.IO.Compression.ZipFile]::Open(
        $portableTempZip, [System.IO.Compression.ZipArchiveMode]::Create)
    try {
        $stageFiles = @(
            Get-ChildItem -LiteralPath $stage -File -Recurse |
                ForEach-Object {
                    [pscustomobject]@{
                        File = $_
                        Relative = ([System.IO.Path]::GetRelativePath($stage, $_.FullName) -replace '\\', '/')
                    }
                } |
                Sort-Object -Property Relative
        )
        foreach ($item in $stageFiles) {
            $entryName = "$portableRootName/$($item.Relative)"
            [void][System.IO.Compression.ZipFileExtensions]::CreateEntryFromFile(
                $portableArchive, $item.File.FullName, $entryName,
                [System.IO.Compression.CompressionLevel]::Optimal)
        }
        $markerEntry = $portableArchive.CreateEntry(
            "$portableRootName/$portableMarkerName",
            [System.IO.Compression.CompressionLevel]::Optimal)
        $markerStream = $markerEntry.Open()
        try {
            $markerBytes = [System.Text.Encoding]::ASCII.GetBytes($portableMarkerContent)
            $markerStream.Write($markerBytes, 0, $markerBytes.Length)
        } finally {
            $markerStream.Dispose()
        }
    } finally {
        $portableArchive.Dispose()
    }
    Move-Item -LiteralPath $portableTempZip -Destination $portablePath
    if (Test-Path -LiteralPath (Join-Path $stage $portableMarkerName)) {
        throw 'Portable marker leaked into the installer staging directory.'
    }

    if (!$SkipInstaller) {
        if (!$IsccPath) {
            $isccCommand = Get-Command iscc.exe -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
            if ($isccCommand) {
                $IsccPath = $isccCommand.Source
            } else {
                foreach ($candidate in @(
                    (Join-Path ${env:ProgramFiles(x86)} 'Inno Setup 6\ISCC.exe'),
                    (Join-Path $env:ProgramFiles 'Inno Setup 6\ISCC.exe')
                )) {
                    if ($candidate -and (Test-Path -LiteralPath $candidate -PathType Leaf)) {
                        $IsccPath = $candidate
                        break
                    }
                }
            }
        }
        if (!$IsccPath -or !(Test-Path -LiteralPath $IsccPath -PathType Leaf)) {
            throw 'Inno Setup 6.3+ compiler (ISCC.exe) not found. Install Inno Setup or pass -IsccPath (use -SkipInstaller only for local layout checks).'
        }
        $IsccPath = [System.IO.Path]::GetFullPath($IsccPath, (Get-Location).ProviderPath)

        # The installer script uses ArchitecturesAllowed=x64compatible, which
        # requires Inno Setup 6.3+; older compilers reject it during compilation.
        $isccArgs = @(
            '/Qp',
            "/DVersion=$Version",
            "/DNumericVersion=$numericVersion",
            "/DStageDir=$($stage.TrimEnd('\'))",
            "/DOutputDir=$($OutputDirectory.TrimEnd('\'))",
            "/DIconFile=$IconPath",
            $installerScript
        )
        & $IsccPath @isccArgs
        if ($LASTEXITCODE -ne 0) {
            throw "Inno Setup compilation failed with exit code $LASTEXITCODE."
        }
        $installerPath = Join-Path $OutputDirectory $installerName
        if (!(Test-Path -LiteralPath $installerPath -PathType Leaf)) {
            throw "Inno Setup finished without producing $installerName."
        }
    }

    $artifactNames = [System.Collections.Generic.List[string]]::new()
    $artifactNames.Add($portableName)
    if (!$SkipInstaller) { $artifactNames.Add($installerName) }
    $artifactArray = $artifactNames.ToArray()
    [Array]::Sort($artifactArray, [System.StringComparer]::Ordinal)

    foreach ($name in $artifactArray) {
        $path = Join-Path $OutputDirectory $name
        $hash = (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash.ToLowerInvariant()
        [System.IO.File]::WriteAllText(
            "$path.sha256",
            "$hash  $name`n",
            [System.Text.Encoding]::ASCII)
    }

    # checksums.txt covers every regular release file except checksums.txt and
    # checksums.txt.sig (portable ZIP, installer and their .sha256 sidecars),
    # sorted by ordinal filename. This is the exact format packaging/sign-update.mjs
    # signs for the updater, so signing leaves the manifest bytes unchanged.
    $manifestNames = @(
        Get-ChildItem -LiteralPath $OutputDirectory -File |
            Where-Object { $_.Name -notin @('checksums.txt', 'checksums.txt.sig') } |
            ForEach-Object Name
    )
    [Array]::Sort($manifestNames, [System.StringComparer]::Ordinal)
    $checksumLines = [System.Collections.Generic.List[string]]::new()
    foreach ($name in $manifestNames) {
        $path = Join-Path $OutputDirectory $name
        $hash = (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash.ToLowerInvariant()
        $checksumLines.Add("$hash  $name")
    }
    $checksumsPath = Join-Path $OutputDirectory 'checksums.txt'
    [System.IO.File]::WriteAllText(
        $checksumsPath,
        (($checksumLines -join "`n") + "`n"),
        [System.Text.UTF8Encoding]::new($false))

    # Re-read everything before returning so a partial write cannot be uploaded.
    foreach ($name in $artifactArray) {
        $path = Join-Path $OutputDirectory $name
        $hash = (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash.ToLowerInvariant()
        $sidecar = [System.IO.File]::ReadAllText("$path.sha256")
        if ($sidecar -cne "$hash  $name`n") {
            throw "Written sidecar verification failed for $name."
        }
    }
    if ([System.IO.File]::ReadAllText($checksumsPath) -cne (($checksumLines -join "`n") + "`n")) {
        throw 'Written checksums.txt verification failed.'
    }

    Write-Output "Assembled release assets in ${OutputDirectory}:"
    foreach ($name in $artifactArray) {
        Write-Output "  $name ($((Get-Item -LiteralPath (Join-Path $OutputDirectory $name)).Length) bytes)"
    }
    Write-Output "  checksums.txt ($($manifestNames.Count) entries)"
    if ($SkipInstaller) {
        Write-Output 'Skipped Inno Setup installer (-SkipInstaller); checksums cover the portable ZIP only.'
    }
} finally {
    if (Test-Path -LiteralPath $temp) {
        Remove-Item -LiteralPath $temp -Recurse -Force
    }
}
