# Exercises preview packaging with a synthetic desktop executable and the built bridge.
# Requires the same Node runtime and bridge build as package-desktop.ps1.
# Validates:
# - default packaging succeeds with zero explicit notice/source gaps and ships
#   desktop-crates/ notices, MPL sources, DISCLOSURES.md, manifest and README.md;
# - shipped disclosures are recorded in manifest/marker without blocking packaging;
# - explicit notice/source gaps remain fail-closed under -FailOnGaps (synthetic gap fixture);
# - candidate bridges (BAILEYS-PREVIEW.txt) are refused by default without
#   -AllowCandidateBridge or -LocalSmokeOnly, and publish no artifact on refusal;
# - explicit -AllowCandidateBridge packages a candidate bridge in strict mode
#   with the normal distribution ZIP name and notices, preserving the marker
#   and without LOCAL-SMOKE-ONLY.txt;
# - -LocalSmokeOnly produces its distinct ZIP name, non-distributable marker,
#   and included desktop-crates records.
# Runs the extracted FFmpeg tools with no third-party programs on PATH.
$ErrorActionPreference = 'Stop'
$repository = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
$temp = Join-Path ([System.IO.Path]::GetTempPath()) ("whats-rs preview test " + [guid]::NewGuid())
$package = Join-Path $PSScriptRoot 'package-desktop.ps1'
$fixtureExe = Join-Path $temp 'fixture.exe'
$bridge = Join-Path $temp 'fixture-bridge'
$defaultOutput = Join-Path $temp 'default-artifacts'
$smokeOutput = Join-Path $temp 'smoke-artifacts'
$defaultUnpacked = Join-Path $temp 'default-unpacked'
$candidateOutput = Join-Path $temp 'allowed-candidate-artifacts'
$candidateUnpacked = Join-Path $temp 'allowed-candidate-unpacked'
$smokeUnpacked = Join-Path $temp 'smoke-unpacked'
$smokeZipName = 'whats-rs-desktop-preview-windows-x64-local-smoke-only.zip'
$previewZipName = 'whats-rs-desktop-preview-windows-x64.zip'
$defaultZip = Join-Path $defaultOutput $previewZipName
$candidateZip = Join-Path $candidateOutput $previewZipName
$smokeZip = Join-Path $smokeOutput $smokeZipName
$gapRepo = Join-Path $temp 'gap-repo'
$gapDesktopJunction = Join-Path $gapRepo 'desktop'
$gapOutput = Join-Path $temp 'gap-notices'

function Assert-CrateBundle {
    param(
        [Parameter(Mandatory = $true)][string]$Root,
        [Parameter(Mandatory = $true)][string]$Label
    )
    $crateRoot = Join-Path $Root 'desktop-crates'
    $manifestPath = Join-Path $crateRoot 'manifest.json'
    if (!(Test-Path -LiteralPath $manifestPath -PathType Leaf)) {
        throw "Missing desktop-crates/manifest.json in $Label."
    }
    $manifest = Get-Content -LiteralPath $manifestPath -Raw | ConvertFrom-Json
    if ($null -ne $manifest.PSObject.Properties['legalReviewItems'] -or
        $null -ne $manifest.counts.PSObject.Properties['legalReviewItemCount']) {
        throw "The $Label manifest still uses legacy legalReviewItems fields."
    }
    $gaps = @($manifest.gaps)
    if ($gaps.Count -ne 0) {
        throw "Expected zero explicit desktop crate notice gaps in $Label; found $($gaps.Count)."
    }
    if ($null -eq $manifest.PSObject.Properties['disclosures']) {
        throw "The $Label manifest is missing disclosures."
    }
    $disclosures = @($manifest.disclosures)
    if ($disclosures.Count -le 0) {
        throw "Expected shipped desktop crate disclosures in $Label."
    }
    if ($manifest.counts.gapPackages -ne 0 -or
        $manifest.counts.explicitGapEntries -ne 0 -or
        $manifest.counts.disclosureCount -ne $disclosures.Count -or
        $manifest.counts.packagesWithDisclosures -le 0) {
        throw "The $Label crate manifest has unexpected gap/disclosure counts."
    }
    if ($manifest.counts.activePackages -le 0 -or $manifest.counts.mplSourcePackages -le 0) {
        throw "The $Label crate manifest has unexpected counts."
    }
    $disclosurePackages = @($disclosures | Where-Object { $_.package } | ForEach-Object { $_.package } | Sort-Object -Unique)
    foreach ($expectedPackage in @('crc32c', 'oncemutex', 'openh264')) {
        if ($disclosurePackages -notcontains $expectedPackage) {
            throw "Expected disclosure package missing from $Label manifest: $expectedPackage"
        }
        $packageEntry = @($manifest.packages | Where-Object { $_.name -eq $expectedPackage })
        if ($packageEntry.Count -ne 1) {
            throw "Expected one package entry for $expectedPackage in $Label manifest."
        }
        if ($null -ne $packageEntry[0].PSObject.Properties['legalReviewItems']) {
            throw "Package $expectedPackage in $Label manifest still uses legacy legalReviewItems."
        }
        if (@($packageEntry[0].disclosures).Count -le 0) {
            throw "Expected package disclosures in $Label manifest: $expectedPackage"
        }
    }
    if (@($disclosures | Where-Object { -not $_.package }).Count -le 0) {
        throw "Expected general disclosures in $Label manifest."
    }
    if (@($manifest.mplSources).Count -gt 0) {
        $mpl = @($manifest.mplSources)[0]
        $mplArchive = Join-Path $crateRoot ($mpl.archive -replace '/', '\')
        if (!(Test-Path -LiteralPath $mplArchive -PathType Leaf)) {
            throw "Missing MPL source archive in $Label`: $($mpl.archive)"
        }
        if ((Get-FileHash -LiteralPath $mplArchive -Algorithm SHA256).Hash.ToLowerInvariant() -ne $mpl.sha256) {
            throw "$Label MPL source archive does not match manifest SHA-256."
        }
    }
    $noticeChecked = 0
    foreach ($cratePackage in @($manifest.packages)) {
        foreach ($notice in @($cratePackage.notices)) {
            $noticePath = Join-Path $crateRoot ($notice.path -replace '/', '\')
            if (!(Test-Path -LiteralPath $noticePath -PathType Leaf)) {
                throw "Missing crate notice in $Label`: $($notice.path)"
            }
            if ((Get-FileHash -LiteralPath $noticePath -Algorithm SHA256).Hash.ToLowerInvariant() -ne $notice.sha256) {
                throw "Crate notice hash mismatch in $Label`: $($notice.path)"
            }
            $noticeChecked++
            if ($noticeChecked -ge 12) { break }
        }
        if ($noticeChecked -ge 12) { break }
    }
    if ($noticeChecked -eq 0) { throw "No crate notices were checked in $Label." }
    return $manifest
}

try {
    New-Item -ItemType Directory -Path $temp | Out-Null
    Set-Content -LiteralPath $fixtureExe -Value 'Synthetic, never executed'
    Copy-Item -LiteralPath (Join-Path $repository 'bridge/dist') -Destination $bridge -Recurse
    $candidateMarker = Join-Path $bridge 'BAILEYS-PREVIEW.txt'

    Push-Location -LiteralPath $temp
    try {
        # A candidate bridge (BAILEYS-PREVIEW.txt) is refused by default, and no
        # artifact is created on refusal.
        Set-Content -LiteralPath $candidateMarker -Value 'Synthetic candidate bridge marker'
        $candidateRejected = $false
        try {
            & $package -DesktopExe 'fixture.exe' -BridgeDist 'fixture-bridge' -OutputDirectory 'candidate-artifacts'
        } catch {
            if ($_.Exception.Message -notlike '*The candidate bridge requires -AllowCandidateBridge*') { throw }
            $candidateRejected = $true
        }
        if (!$candidateRejected) {
            throw 'Default packaging did not refuse the candidate bridge without -AllowCandidateBridge.'
        }
        if (Test-Path -LiteralPath (Join-Path $temp 'candidate-artifacts')) {
            throw 'Candidate bridge refusal published an artifact directory.'
        }
        Remove-Item -LiteralPath $candidateMarker

        # Default packaging succeeds when explicit notice/source gaps are zero,
        # even though the shipped disclosures list is non-empty.
        & $package -DesktopExe 'fixture.exe' -BridgeDist 'fixture-bridge' -OutputDirectory 'default-artifacts'

        # Explicit -AllowCandidateBridge permits strict distribution packaging
        # with the candidate bridge marker preserved.
        Set-Content -LiteralPath $candidateMarker -Value 'Synthetic candidate bridge marker'
        & $package -DesktopExe 'fixture.exe' -BridgeDist 'fixture-bridge' -OutputDirectory 'allowed-candidate-artifacts' -AllowCandidateBridge

        # Explicit -LocalSmokeOnly also allows the candidate bridge fixture, but
        # produces an isolated, distinctly named, non-distributable smoke ZIP.
        & $package -DesktopExe 'fixture.exe' -BridgeDist 'fixture-bridge' -OutputDirectory 'smoke-artifacts' -LocalSmokeOnly
    } finally {
        Pop-Location
    }

    if (!(Test-Path -LiteralPath $defaultZip -PathType Leaf)) {
        throw "Missing default preview ZIP: $previewZipName"
    }
    if (Test-Path -LiteralPath (Join-Path $defaultOutput $smokeZipName)) {
        throw 'Default packaging must not publish the local smoke-only ZIP name.'
    }
    $defaultHash = (Get-FileHash -LiteralPath $defaultZip -Algorithm SHA256).Hash.ToLowerInvariant()
    if ((Get-Content -LiteralPath "$defaultZip.sha256" -Raw) -cne "$defaultHash  $previewZipName`n") {
        throw 'The default preview SHA-256 sidecar does not match the ZIP.'
    }
    Expand-Archive -LiteralPath $defaultZip -DestinationPath $defaultUnpacked
    $defaultExe = Join-Path $defaultUnpacked 'whats-rs.exe'
    if ((Get-FileHash -LiteralPath $defaultExe).Hash -ne (Get-FileHash -LiteralPath $fixtureExe).Hash) {
        throw 'The renamed executable in the default ZIP does not match the input.'
    }
    if (Test-Path -LiteralPath (Join-Path $defaultUnpacked 'LOCAL-SMOKE-ONLY.txt')) {
        throw 'The default preview ZIP unexpectedly contains LOCAL-SMOKE-ONLY.txt.'
    }
    foreach ($file in @(
        'README.md',
        'LICENSE',
        'THIRD_PARTY_NOTICES.md',
        'UPSTREAM.md',
        'licenses/Node.js-LICENSE.txt',
        'desktop/LICENSE',
        'desktop/THIRD-PARTY-NOTICES.md',
        'desktop/assets/sounds/README.md',
        'bridge/baileys_voip_bg.wasm',
        'bridge/wasm/simd.wasm',
        'bridge/node_modules/@node-datachannel/win32-x64-msvc/node_datachannel.node',
        'media/ffmpeg.exe',
        'media/ffplay.exe',
        'media/LICENSE.txt',
        'media/source.txt',
        'desktop-crates/CRATE-NOTICES.md',
        'desktop-crates/DISCLOSURES.md',
        'desktop-crates/SOURCE-AVAILABILITY.md',
        'desktop-crates/manifest.json',
        'desktop-crates/manifest.csv',
        'desktop-crates/MPL-SOURCES/LICENSE-MPL-2.0.txt',
        'desktop-crates/licenses/crates/crc32c-0.6.8/upstream/LICENSE-APACHE',
        'desktop-crates/licenses/crates/crc32c-0.6.8/upstream/LICENSE-MIT',
        'desktop-crates/licenses/crates/crc32c-0.6.8/upstream/LICENSE-zlib.txt',
        'desktop-crates/licenses/crates/crc32c-0.6.8/upstream/NOTICE-crc32.c.txt',
        'desktop-crates/licenses/crates/oncemutex-0.1.1/upstream/LICENSE-Apache-2.0-SPDX.txt',
        'desktop-crates/licenses/crates/oncemutex-0.1.1/upstream/LICENSE-MIT-SPDX-template.txt',
        'desktop-crates/licenses/crates/oncemutex-0.1.1/upstream/METADATA-NOTICE.txt',
        'desktop-crates/licenses/crates/openh264-0.9.10/upstream/LICENSE-BSD-2-Clause-SPDX-template.txt',
        'desktop-crates/licenses/crates/openh264-0.9.10/upstream/METADATA-NOTICE.txt',
        'desktop-crates/licenses/crates/openh264-sys2-0.9.10/upstream/LICENSE',
        'desktop-crates/licenses/crates/wgpu-30.0.1/LICENSE.APACHE',
        'desktop-crates/licenses/crates/wgpu-30.0.1/LICENSE.MIT',
        'desktop-crates/licenses/crates/spirv-0.4.0+sdk-1.4.341.0/supplemental/Apache-2.0.txt'
    )) {
        if (!(Test-Path -LiteralPath (Join-Path $defaultUnpacked $file) -PathType Leaf)) {
            throw "Missing default preview ZIP entry: $file"
        }
    }
    $packagedReadme = Get-Content -LiteralPath (Join-Path $defaultUnpacked 'README.md') -Raw
    if ($packagedReadme -notmatch 'not affiliated' -or
        $packagedReadme -notmatch 'WhatsApp' -or
        $packagedReadme -notmatch 'registered trademarks') {
        throw 'The packaged README.md is missing the unofficial-client/WhatsApp trademark disclaimer.'
    }
    $defaultManifest = Assert-CrateBundle -Root $defaultUnpacked -Label 'default ZIP'
    $disclosuresText = Get-Content -LiteralPath (Join-Path $defaultUnpacked 'desktop-crates/DISCLOSURES.md') -Raw
    if ($disclosuresText -notmatch 'not legal clearance' -or
        $disclosuresText -notmatch 'H\.264/AVC' -or
        $disclosuresText -notmatch 'AAC' -or
        $disclosuresText -notmatch 'WhatsApp' -or
        $disclosuresText -notmatch 'MPL-SOURCES') {
        throw 'The packaged DISCLOSURES.md is missing required notice/disclosure points.'
    }
    $crateNoticesText = Get-Content -LiteralPath (Join-Path $defaultUnpacked 'desktop-crates/CRATE-NOTICES.md') -Raw
    if ($crateNoticesText -notmatch 'Disclosures \(not legal clearance') {
        throw 'The packaged CRATE-NOTICES.md is missing the disclosures section.'
    }

    # -AllowCandidateBridge keeps strict distribution packaging and the default
    # ZIP name, preserves the candidate marker and never emits the smoke marker.
    if (!(Test-Path -LiteralPath $candidateZip -PathType Leaf)) {
        throw "Missing -AllowCandidateBridge ZIP: $previewZipName"
    }
    if (Test-Path -LiteralPath (Join-Path $candidateOutput $smokeZipName)) {
        throw '-AllowCandidateBridge must not publish the local smoke-only ZIP name.'
    }
    $candidateHash = (Get-FileHash -LiteralPath $candidateZip -Algorithm SHA256).Hash.ToLowerInvariant()
    if ((Get-Content -LiteralPath "$candidateZip.sha256" -Raw) -cne "$candidateHash  $previewZipName`n") {
        throw 'The -AllowCandidateBridge SHA-256 sidecar does not match the ZIP.'
    }
    Expand-Archive -LiteralPath $candidateZip -DestinationPath $candidateUnpacked
    $candidateExe = Join-Path $candidateUnpacked 'whats-rs.exe'
    if ((Get-FileHash -LiteralPath $candidateExe).Hash -ne (Get-FileHash -LiteralPath $fixtureExe).Hash) {
        throw 'The renamed executable in the -AllowCandidateBridge ZIP does not match the input.'
    }
    if (Test-Path -LiteralPath (Join-Path $candidateUnpacked 'LOCAL-SMOKE-ONLY.txt')) {
        throw 'The -AllowCandidateBridge ZIP unexpectedly contains LOCAL-SMOKE-ONLY.txt.'
    }
    if (!(Test-Path -LiteralPath (Join-Path $candidateUnpacked 'bridge/BAILEYS-PREVIEW.txt') -PathType Leaf)) {
        throw 'The -AllowCandidateBridge ZIP did not preserve bridge/BAILEYS-PREVIEW.txt.'
    }
    foreach ($file in @(
        'README.md',
        'LICENSE',
        'THIRD_PARTY_NOTICES.md',
        'UPSTREAM.md',
        'licenses/Node.js-LICENSE.txt',
        'desktop/LICENSE',
        'desktop/THIRD-PARTY-NOTICES.md',
        'media/ffmpeg.exe',
        'media/ffplay.exe',
        'media/LICENSE.txt',
        'media/source.txt',
        'desktop-crates/CRATE-NOTICES.md',
        'desktop-crates/DISCLOSURES.md',
        'desktop-crates/SOURCE-AVAILABILITY.md',
        'desktop-crates/manifest.json',
        'desktop-crates/MPL-SOURCES/LICENSE-MPL-2.0.txt'
    )) {
        if (!(Test-Path -LiteralPath (Join-Path $candidateUnpacked $file) -PathType Leaf)) {
            throw "Missing -AllowCandidateBridge ZIP entry: $file"
        }
    }
    $candidateManifest = Assert-CrateBundle -Root $candidateUnpacked -Label 'candidate ZIP'
    if (@($candidateManifest.gaps).Count -ne 0 -or @($candidateManifest.disclosures).Count -le 0) {
        throw 'The -AllowCandidateBridge ZIP does not carry the expected gap/disclosure records.'
    }

    # Explicit notice/source gaps must remain fail-closed under -FailOnGaps.
    # Build a temporary support manifest fixture with one synthetic gap.
    New-Item -ItemType Directory -Path (Join-Path $gapRepo 'docs/desktop-licenses') -Force | Out-Null
    New-Item -ItemType Junction -Path $gapDesktopJunction -Target (Join-Path $repository 'desktop') | Out-Null
    Copy-Item -LiteralPath (Join-Path $repository 'docs/desktop-licenses/upstream') -Destination (Join-Path $gapRepo 'docs/desktop-licenses/upstream') -Recurse
    $gapSupportPath = Join-Path $gapRepo 'docs/desktop-licenses/upstream-sources.json'
    $gapSupport = Get-Content -LiteralPath (Join-Path $repository 'docs/desktop-licenses/upstream-sources.json') -Raw | ConvertFrom-Json
    $gapResolution = @($gapSupport.packageResolutions | Where-Object { $_.name -eq 'crc32c' -and $_.version -eq '0.6.8' })
    if ($gapResolution.Count -ne 1) {
        throw 'Could not locate crc32c 0.6.8 in the support manifest for the fail-closed fixture.'
    }
    $gapResolution[0].status = 'gap'
    $gapResolution[0].gaps = @([pscustomobject]@{
        code = 'synthetic-explicit-gap'
        message = 'Synthetic explicit notice gap for fail-closed testing.'
    })
    $gapJson = ($gapSupport | ConvertTo-Json -Depth 32) -replace "`r`n", "`n"
    [System.IO.File]::WriteAllText($gapSupportPath, $gapJson + "`n", [System.Text.UTF8Encoding]::new($false))
    $gapRejected = $false
    try {
        & "$PSScriptRoot\desktop-crate-notices.ps1" -RepositoryRoot $gapRepo -OutputDirectory $gapOutput -FailOnGaps
    } catch {
        if ($_.Exception.Message -notlike '*Explicit notice/source gaps remain*') { throw }
        $gapRejected = $true
    }
    if (!$gapRejected) {
        throw 'Desktop crate notice assembly did not fail closed on a synthetic explicit notice/source gap.'
    }
    $gapManifestPath = Join-Path $gapOutput 'manifest.json'
    if (!(Test-Path -LiteralPath $gapManifestPath -PathType Leaf)) {
        throw 'The fail-closed gap fixture did not write manifest.json before rejecting packaging.'
    }
    $gapManifest = Get-Content -LiteralPath $gapManifestPath -Raw | ConvertFrom-Json
    if (@($gapManifest.gaps | Where-Object { $_.code -eq 'synthetic-explicit-gap' }).Count -ne 1) {
        throw 'The fail-closed gap fixture manifest is missing the synthetic explicit gap.'
    }

    if (!(Test-Path -LiteralPath $smokeZip -PathType Leaf)) {
        throw "Missing local smoke ZIP: $smokeZipName"
    }
    if (Test-Path -LiteralPath (Join-Path $smokeOutput $previewZipName)) {
        throw 'LocalSmokeOnly must not publish the default distribution preview ZIP name.'
    }
    $smokeHash = (Get-FileHash -LiteralPath $smokeZip -Algorithm SHA256).Hash.ToLowerInvariant()
    if ((Get-Content -LiteralPath "$smokeZip.sha256" -Raw) -cne "$smokeHash  $smokeZipName`n") {
        throw 'The local smoke SHA-256 sidecar does not match the ZIP.'
    }
    Expand-Archive -LiteralPath $smokeZip -DestinationPath $smokeUnpacked
    $smokeExe = Join-Path $smokeUnpacked 'whats-rs.exe'
    if ((Get-FileHash -LiteralPath $smokeExe).Hash -ne (Get-FileHash -LiteralPath $fixtureExe).Hash) {
        throw 'The renamed executable does not match the input.'
    }
    if (!(Test-Path -LiteralPath (Join-Path $smokeUnpacked 'bridge/BAILEYS-PREVIEW.txt') -PathType Leaf)) {
        throw 'The local smoke ZIP did not include the fixture candidate bridge marker.'
    }
    foreach ($file in @(
        'README.md',
        'THIRD_PARTY_NOTICES.md',
        'licenses/Node.js-LICENSE.txt',
        'desktop/THIRD-PARTY-NOTICES.md',
        'desktop/assets/sounds/README.md',
        'bridge/baileys_voip_bg.wasm',
        'bridge/wasm/simd.wasm',
        'bridge/node_modules/@node-datachannel/win32-x64-msvc/node_datachannel.node',
        'media/ffmpeg.exe',
        'media/ffplay.exe',
        'media/LICENSE.txt',
        'media/source.txt',
        'LOCAL-SMOKE-ONLY.txt',
        'desktop-crates/CRATE-NOTICES.md',
        'desktop-crates/DISCLOSURES.md',
        'desktop-crates/SOURCE-AVAILABILITY.md',
        'desktop-crates/manifest.json',
        'desktop-crates/manifest.csv',
        'desktop-crates/MPL-SOURCES/LICENSE-MPL-2.0.txt',
        'desktop-crates/licenses/crates/crc32c-0.6.8/upstream/LICENSE-APACHE',
        'desktop-crates/licenses/crates/crc32c-0.6.8/upstream/LICENSE-MIT',
        'desktop-crates/licenses/crates/crc32c-0.6.8/upstream/LICENSE-zlib.txt',
        'desktop-crates/licenses/crates/crc32c-0.6.8/upstream/NOTICE-crc32.c.txt',
        'desktop-crates/licenses/crates/oncemutex-0.1.1/upstream/LICENSE-Apache-2.0-SPDX.txt',
        'desktop-crates/licenses/crates/oncemutex-0.1.1/upstream/LICENSE-MIT-SPDX-template.txt',
        'desktop-crates/licenses/crates/oncemutex-0.1.1/upstream/METADATA-NOTICE.txt',
        'desktop-crates/licenses/crates/openh264-0.9.10/upstream/LICENSE-BSD-2-Clause-SPDX-template.txt',
        'desktop-crates/licenses/crates/openh264-0.9.10/upstream/METADATA-NOTICE.txt',
        'desktop-crates/licenses/crates/openh264-sys2-0.9.10/upstream/LICENSE',
        'desktop-crates/licenses/crates/wgpu-30.0.1/LICENSE.APACHE',
        'desktop-crates/licenses/crates/wgpu-30.0.1/LICENSE.MIT',
        'desktop-crates/licenses/crates/spirv-0.4.0+sdk-1.4.341.0/supplemental/Apache-2.0.txt'
    )) {
        if (!(Test-Path -LiteralPath (Join-Path $smokeUnpacked $file) -PathType Leaf)) {
            throw "Missing ZIP entry: $file"
        }
    }

    # The smoke ZIP must carry zero explicit gaps, shipped disclosures and the
    # non-distributable marker.
    $smokeManifest = Assert-CrateBundle -Root $smokeUnpacked -Label 'smoke ZIP'
    $smokeDisclosures = @($smokeManifest.disclosures)
    $marker = Get-Content -LiteralPath (Join-Path $smokeUnpacked 'LOCAL-SMOKE-ONLY.txt') -Raw
    if ($marker -notmatch 'NOT FOR DISTRIBUTION' -or
        $marker -notmatch 'desktop-crates/manifest\.json' -or
        $marker -notmatch 'gap entries included in this archive: 0' -or
        $marker -notmatch "disclosures included in this archive: $($smokeDisclosures.Count) \(not legal clearance\)" -or
        $marker -notmatch 'Disclosures \(not legal clearance\)') {
        throw 'The LOCAL-SMOKE-ONLY marker is missing required non-distributable/gap/disclosure details.'
    }

    # Compare the extracted files with the pinned cache and exercise the shipped tools.
    $media = Join-Path $smokeUnpacked 'media'
    foreach ($file in Get-ChildItem -LiteralPath (Join-Path $repository 'target/ffmpeg') -File) {
        $extracted = Join-Path $media $file.Name
        if (!(Test-Path -LiteralPath $extracted -PathType Leaf) -or
            (Get-FileHash -LiteralPath $extracted).Hash -ne (Get-FileHash -LiteralPath $file.FullName).Hash) {
            throw "The extracted media file does not match the pinned FFmpeg cache: $($file.Name)"
        }
    }
    $ffmpeg = Join-Path $media 'ffmpeg.exe'
    $originalPath = $env:PATH
    try {
        $env:PATH = "$env:SystemRoot\System32"
        foreach ($tool in 'ffmpeg', 'ffplay') {
            & (Join-Path $media "$tool.exe") -hide_banner -version | Out-Null
            if ($LASTEXITCODE -ne 0) { throw "The extracted $tool does not run without a global install." }
        }
        $encoders = & $ffmpeg -hide_banner -encoders | Out-String
        if ($LASTEXITCODE -ne 0 -or $encoders -notmatch 'libopus' -or $encoders -notmatch 'libopenh264') {
            throw 'The extracted FFmpeg lacks a required Opus or H.264 encoder.'
        }

        $voice = Join-Path $temp 'synthetic-voice.ogg'
        & $ffmpeg -hide_banner -loglevel error -f lavfi -i 'anullsrc=r=48000:cl=mono' -t 1 -c:a libopus $voice
        if ($LASTEXITCODE -ne 0 -or !(Test-Path -LiteralPath $voice -PathType Leaf) -or
            (Get-Item -LiteralPath $voice).Length -eq 0) {
            throw 'The extracted FFmpeg did not encode the synthetic Opus voice fixture.'
        }
    } finally {
        $env:PATH = $originalPath
    }

    # Call only hello, using the extracted runtime and an empty synthetic profile.
    $node = Join-Path $smokeUnpacked 'runtime/node.exe'
    $script = Join-Path $smokeUnpacked 'bridge/bridge.mjs'
    $state = Join-Path $temp 'synthetic-bridge-state'
    $hello = '{"id":1,"method":"hello","params":{"protocol":1}}' |
        & $node --no-warnings $script $state | ConvertFrom-Json
    if ($LASTEXITCODE -ne 0 -or $hello.id -ne 1 -or $hello.ok.protocol -ne 1 -or !$hello.ok.store) {
        throw 'The extracted bridge did not return a compatible hello response.'
    }

    # An incomplete bridge must fail without replacing an existing smoke package.
    $native = Join-Path $bridge 'node_modules/@node-datachannel/win32-x64-msvc/node_datachannel.node'
    Remove-Item -LiteralPath $native
    $missingNativeRejected = $false
    try {
        & $package -DesktopExe $fixtureExe -BridgeDist $bridge -OutputDirectory $smokeOutput -LocalSmokeOnly
    } catch {
        if ($_.Exception.Message -notlike 'Bridge runtime file is missing: *node_datachannel.node*') { throw }
        $missingNativeRejected = $true
    }
    if (!$missingNativeRejected -or (Get-FileHash -LiteralPath $smokeZip).Hash.ToLowerInvariant() -ne $smokeHash) {
        throw 'Packaging with a missing native binding did not preserve the existing smoke ZIP.'
    }
    Write-Output 'Desktop preview packaging test passed.'
} finally {
    if ($gapDesktopJunction -and (Test-Path -LiteralPath $gapDesktopJunction)) {
        & cmd.exe /d /c rmdir "$gapDesktopJunction" | Out-Null
    }
    if (Test-Path -LiteralPath $temp) { Remove-Item -LiteralPath $temp -Recurse -Force }
}
