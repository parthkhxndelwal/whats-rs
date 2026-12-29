# Verifies the assembled desktop release directory before publishing:
# - the versioned portable ZIP and per-user Inno Setup installer exist;
# - the portable ZIP has a single whats-rs-v<version>-x86_64-pc-windows-msvc/
#   root folder containing the package and whats-rs-portable.txt with the exact
#   content "whats-rs-portable-v1\n" (fastframe-update portable layout);
# - each asset has an exact "<sha256>  <filename>\n" sidecar;
# - checksums.txt is sorted by filename (ordinal), lists every regular release
#   file except checksums.txt and checksums.txt.sig (assets and sidecars), and
#   matches the files on disk;
# - no unexpected files are present;
# - if checksums.txt.sig is present (or -RequireSignature is passed), the raw
#   64-byte Ed25519 signature verifies over the exact checksums.txt bytes with
#   the committed public key (desktop/assets/update-public-key.hex).
# Usage:
#   ./packaging/verify-desktop-release.ps1 -Directory <dir> -Version <version>
#       [-RequireSignature] [-PublicKeyPath <hex-file>]
#Requires -Version 7.0
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Directory,
    [Parameter(Mandatory)][string]$Version,
    [switch]$RequireSignature,
    # Also expect the Linux and macOS downloads.
    [switch]$AllPlatforms,
    [string]$PublicKeyPath
)

$ErrorActionPreference = 'Stop'

if ($Version -notmatch '^[0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z][0-9A-Za-z.-]*)?$') {
    throw "Invalid release version: $Version"
}
$Directory = [System.IO.Path]::GetFullPath($Directory, (Get-Location).ProviderPath)
if (!(Test-Path -LiteralPath $Directory -PathType Container)) {
    throw "Release directory not found: $Directory"
}

$expectedAssets = @(
    "whats-rs-v$Version-x86_64-pc-windows-msvc.zip",
    "whats-rs-v$Version-x86_64-pc-windows-msvc-setup.exe"
)
if ($AllPlatforms) {
    $expectedAssets += @(
        "whats-rs-v$Version-x86_64-unknown-linux-gnu.tar.gz",
        "whats-rs-$Version-x86_64.AppImage",
        "whats-rs-v$Version-macos-arm64.dmg"
    )
}
[Array]::Sort($expectedAssets, [System.StringComparer]::Ordinal)

$portableName = "whats-rs-v$Version-x86_64-pc-windows-msvc.zip"
$portableRootName = "whats-rs-v$Version-x86_64-pc-windows-msvc"
$portableMarkerName = 'whats-rs-portable.txt'
$portableMarkerEntry = "$portableRootName/$portableMarkerName"
$sigName = 'checksums.txt.sig'
$expectedFiles = [System.Collections.Generic.List[string]]::new()
foreach ($asset in $expectedAssets) {
    $expectedFiles.Add($asset)
    $expectedFiles.Add("$asset.sha256")
}
$expectedFiles.Add('checksums.txt')
$expectedUnsignedFiles = $expectedFiles.ToArray()
[Array]::Sort($expectedUnsignedFiles, [System.StringComparer]::Ordinal)

$actualFiles = @(Get-ChildItem -LiteralPath $Directory -File | ForEach-Object Name)
[Array]::Sort($actualFiles, [System.StringComparer]::Ordinal)
$hasSignature = $actualFiles -contains $sigName
if ($RequireSignature -and !$hasSignature) {
    throw "Missing $sigName in $Directory (signature required)."
}
$allowedFiles = [System.Collections.Generic.List[string]]::new()
$allowedFiles.AddRange([string[]]$expectedUnsignedFiles)
if ($hasSignature) { $allowedFiles.Add($sigName) }
$allowedFileArray = $allowedFiles.ToArray()
[Array]::Sort($allowedFileArray, [System.StringComparer]::Ordinal)
if (($actualFiles -join "`n") -cne ($allowedFileArray -join "`n")) {
    throw "Unexpected release directory contents in $Directory. Expected: $($allowedFileArray -join ', '); found: $($actualFiles -join ', ')."
}

$assetHashes = @{}
foreach ($asset in $expectedAssets) {
    $assetPath = Join-Path $Directory $asset
    $hash = (Get-FileHash -LiteralPath $assetPath -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($hash -notmatch '^[0-9a-f]{64}$') {
        throw "Could not compute a valid SHA-256 for $asset."
    }
    $assetHashes[$asset] = $hash
    $sidecarPath = "$assetPath.sha256"
    $sidecarText = [System.IO.File]::ReadAllText($sidecarPath)
    if ($sidecarText -cne "$hash  $asset`n") {
        throw "Sidecar mismatch for $asset."
    }
}

# The portable ZIP must unpack to a single versioned root folder holding the
# package plus the fastframe-update portable marker, never a flat archive.
Add-Type -AssemblyName System.IO.Compression.FileSystem
$portablePath = Join-Path $Directory $portableName
$portableRootPrefix = "$portableRootName/"
$requiredPortableEntries = @(
    "$portableRootName/whats-rs.exe",
    "$portableRootName/runtime/node.exe",
    "$portableRootName/bridge/bridge.mjs",
    "$portableRootName/media/ffmpeg.exe",
    "$portableRootName/README.md",
    "$portableRootName/LICENSE",
    "$portableRootName/THIRD_PARTY_NOTICES.md",
    "$portableRootName/UPSTREAM.md",
    "$portableRootName/desktop/LICENSE",
    "$portableRootName/desktop-crates/manifest.json",
    "$portableRootName/licenses/Node.js-LICENSE.txt",
    $portableMarkerEntry
)
$expectedMarkerText = "whats-rs-portable-v1`n"
$portableArchive = [System.IO.Compression.ZipFile]::OpenRead($portablePath)
try {
    $portableEntries = @($portableArchive.Entries)
    if ($portableEntries.Count -eq 0) {
        throw "$portableName is empty."
    }
    $portableEntryNames = [System.Collections.Generic.HashSet[string]]::new([System.StringComparer]::Ordinal)
    foreach ($entry in $portableEntries) {
        $fullName = $entry.FullName
        if ([string]::IsNullOrEmpty($fullName) -or $fullName.Contains('\') -or $fullName.StartsWith('/')) {
            throw "$portableName has an unsupported entry name: '$fullName'"
        }
        if (!$fullName.StartsWith($portableRootPrefix, [System.StringComparison]::Ordinal)) {
            throw "$portableName entry is outside the required top-level folder ${portableRootName}/: $fullName"
        }
        $trimmedName = $fullName.TrimEnd('/')
        if ($trimmedName.Length -eq 0) {
            throw "$portableName has an empty path entry."
        }
        foreach ($segment in $trimmedName.Split('/')) {
            if ($segment -in @('', '.', '..')) {
                throw "$portableName has an unsafe entry path: $fullName"
            }
        }
        if ($fullName.EndsWith('/')) {
            continue
        }
        if (!$portableEntryNames.Add($trimmedName)) {
            throw "$portableName has a duplicate entry: $fullName"
        }
        if ([System.IO.Path]::GetFileName($trimmedName) -ieq 'LOCAL-SMOKE-ONLY.txt') {
            throw "$portableName must not contain a LOCAL-SMOKE-ONLY.txt marker."
        }
    }
    foreach ($requiredEntry in $requiredPortableEntries) {
        if (!$portableEntryNames.Contains($requiredEntry)) {
            throw "$portableName is missing required entry: $requiredEntry"
        }
    }
    $markerEntry = $portableArchive.GetEntry($portableMarkerEntry)
    if ($null -eq $markerEntry) {
        throw "$portableName is missing $portableMarkerEntry."
    }
    $markerStream = $markerEntry.Open()
    try {
        $markerBuffer = [System.IO.MemoryStream]::new()
        try {
            $markerStream.CopyTo($markerBuffer)
            $markerBytes = $markerBuffer.ToArray()
        } finally {
            $markerBuffer.Dispose()
        }
    } finally {
        $markerStream.Dispose()
    }
    $expectedMarkerBytes = [System.Text.Encoding]::ASCII.GetBytes($expectedMarkerText)
    $markerMatches = $markerBytes.Length -eq $expectedMarkerBytes.Length
    if ($markerMatches) {
        for ($i = 0; $i -lt $markerBytes.Length; $i++) {
            if ($markerBytes[$i] -ne $expectedMarkerBytes[$i]) {
                $markerMatches = $false
                break
            }
        }
    }
    if (!$markerMatches) {
        throw "$portableMarkerEntry must contain exactly '$($expectedMarkerText.TrimEnd())' plus a trailing LF."
    }
} finally {
    $portableArchive.Dispose()
}
Write-Output "Verified portable ZIP layout: $portableRootName/ with $($portableEntryNames.Count) entries including $portableMarkerName."

# checksums.txt must match packaging/sign-update.mjs exactly: every regular
# file except checksums.txt and checksums.txt.sig, sorted ordinals, LF, no BOM.
$manifestNames = @($actualFiles | Where-Object { $_ -notin @('checksums.txt', $sigName) })
[Array]::Sort($manifestNames, [System.StringComparer]::Ordinal)
$expectedChecksumLines = [System.Collections.Generic.List[string]]::new()
foreach ($name in $manifestNames) {
    $path = Join-Path $Directory $name
    $hash = (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash.ToLowerInvariant()
    $expectedChecksumLines.Add("$hash  $name")
}
$checksumsPath = Join-Path $Directory 'checksums.txt'
$checksumsText = [System.IO.File]::ReadAllText($checksumsPath)
if ($checksumsText.Contains("`r")) {
    throw 'checksums.txt must use LF line endings.'
}
if (!$checksumsText.EndsWith("`n")) {
    throw 'checksums.txt must end with a newline.'
}
$expectedChecksumsText = ($expectedChecksumLines.ToArray() -join "`n") + "`n"
if ($checksumsText -cne $expectedChecksumsText) {
    throw 'checksums.txt does not exactly match the sorted hashes of all release files (assets and sidecars).'
}

if ($hasSignature) {
    $sigPath = Join-Path $Directory $sigName
    $sigBytes = [System.IO.File]::ReadAllBytes($sigPath)
    if ($sigBytes.Length -ne 64) {
        throw "$sigName must be a raw 64-byte Ed25519 signature; found $($sigBytes.Length) bytes."
    }
    if (!$PublicKeyPath) {
        $repoRoot = [System.IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
        $PublicKeyPath = Join-Path $repoRoot 'desktop\assets\update-public-key.hex'
    }
    $PublicKeyPath = [System.IO.Path]::GetFullPath($PublicKeyPath, (Get-Location).ProviderPath)
    if (!(Test-Path -LiteralPath $PublicKeyPath -PathType Leaf)) {
        throw "Update public key not found: $PublicKeyPath"
    }
    $node = Get-Command node.exe -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
    if (!$node) {
        $node = Get-Command node -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
    }
    if (!$node) {
        throw "Node.js is required to verify $sigName."
    }
    $verifyScript = @'
import { createPublicKey, verify } from "node:crypto";
import { readFileSync } from "node:fs";
const spkiPrefix = Buffer.from("302a300506032b6570032100", "hex");
const keyHex = readFileSync(process.env.WHATS_RS_VERIFY_PUBKEY, "utf8").trim();
if (!/^[0-9a-fA-F]{64}$/.test(keyHex)) {
  console.error("update public key must be 64 hexadecimal characters");
  process.exit(1);
}
const publicKey = createPublicKey({
  key: Buffer.concat([spkiPrefix, Buffer.from(keyHex, "hex")]),
  format: "der",
  type: "spki",
});
const manifest = readFileSync(process.env.WHATS_RS_VERIFY_MANIFEST);
const signature = readFileSync(process.env.WHATS_RS_VERIFY_SIG);
if (!verify(null, manifest, publicKey, signature)) {
  console.error("signature verification failed");
  process.exit(1);
}
'@
    $saved = @{
        WHATS_RS_VERIFY_PUBKEY = $env:WHATS_RS_VERIFY_PUBKEY
        WHATS_RS_VERIFY_MANIFEST = $env:WHATS_RS_VERIFY_MANIFEST
        WHATS_RS_VERIFY_SIG = $env:WHATS_RS_VERIFY_SIG
    }
    try {
        $env:WHATS_RS_VERIFY_PUBKEY = $PublicKeyPath
        $env:WHATS_RS_VERIFY_MANIFEST = $checksumsPath
        $env:WHATS_RS_VERIFY_SIG = $sigPath
        & $node.Source --input-type=module -e $verifyScript
        if ($LASTEXITCODE -ne 0) {
            throw "$sigName failed Ed25519 verification."
        }
    } finally {
        foreach ($entry in $saved.GetEnumerator()) {
            if ($null -eq $entry.Value) {
                Remove-Item -Path "Env:$($entry.Key)" -ErrorAction SilentlyContinue
            } else {
                Set-Item -Path "Env:$($entry.Key)" -Value $entry.Value
            }
        }
    }
    Write-Output "Verified $sigName (64-byte Ed25519 signature over checksums.txt)."
}

Write-Output "Verified $($expectedAssets.Count) release assets, sidecars and checksums.txt in $Directory."
