#Requires -Version 7.0
# Builds only the isolated desktop candidate. Do not substitute this for the
# released client's npm pin or modify bridge/node_modules in place.
[CmdletBinding()]
param([string]$SourceRepository)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$revision = 'cf8c754135a4269d8e6b1438271685dc6ca113b4'
$root = Split-Path -Parent $PSScriptRoot
$bridge = Join-Path $root 'bridge'
$target = Join-Path $root 'target'
$scratch = Join-Path $target ("candidate-" + [guid]::NewGuid())
$trial = Join-Path $scratch 'bridge'
$destination = Join-Path $target "bridge-$revision"
$before = $env:DAK_DATA
$npm = if ($IsWindows) { 'npm.cmd' } else { 'npm' }
New-Item -ItemType Directory -Path $trial -Force | Out-Null
Push-Location $trial
try {
    $env:DAK_DATA = Join-Path $scratch 'fixture'
    if (!$SourceRepository) {
        $SourceRepository = Join-Path $scratch 'upstream'
        git init --quiet $SourceRepository
        git -C $SourceRepository fetch --quiet --no-tags --depth=1 https://github.com/WhiskeySockets/Baileys.git $revision
    }
    $tree = git -C $SourceRepository rev-parse "${revision}:packages/baileys/src"
    if ($tree -ne '4ad6b22429dc2f3cd25be47a7ac9f9ae9b818f78') { throw 'Unexpected Baileys source tree' }
    # Export committed files, never the working tree or upstream build scripts.
    $archive = Join-Path $scratch 'source.zip'
    git -C $SourceRepository archive --format=zip "--output=$archive" $revision packages/baileys/src packages/baileys/WAProto packages/baileys/LICENSE
    [IO.Compression.ZipFile]::ExtractToDirectory($archive, $scratch)
    foreach ($item in 'src','test','tools','package.json','package-lock.json','build.mjs','tsconfig.json') {
        Copy-Item -LiteralPath (Join-Path $bridge $item) -Destination $trial -Recurse
    }
    & $npm ci --prefer-offline --no-audit --no-fund --ignore-scripts
    # Type-check the bridge against the public compatibility baseline.
    & $npm run check
    $pkg = 'node_modules/baileys/package.json'
    $metadata = Get-Content $pkg -Raw | ConvertFrom-Json
    if ($metadata.version -ne '7.3.1' -or $metadata.main -notmatch '^(\./)?lib/index\.js$') {
        throw 'Unexpected npm baseline. Review compatibility before changing the preview.'
    }
    $metadata.version += "+preview.$($revision.Substring(0,12))"
    $metadata | ConvertTo-Json -Depth 32 | Set-Content -Encoding utf8NoBOM $pkg
    & "./node_modules/.bin/esbuild$(if ($IsWindows) { '.cmd' })" ../packages/baileys/src/index.ts --bundle --platform=node --format=esm --packages=external --outfile=node_modules/baileys/lib/index.js
    # Detect a fallback to the npm implementation before any packaging.
    @'
import assert from 'node:assert/strict';
import { chatModificationToAppPatch } from 'baileys';
const jid = '10000001@s.whatsapp.net';
const lastMessages = [{ key: { remoteJid: jid, fromMe: true, id: 'fixture' }, messageTimestamp: 100 }];
for (const keepStarred of [true, false]) {
  const patch = chatModificationToAppPatch({ clear: true, keepStarred, lastMessages }, jid);
  assert.deepEqual(patch.index, ['clearChat', jid, keepStarred ? '0' : '1', '0']);
}
'@ | node --input-type=module
    & $npm run build
    & $npm test
    Copy-Item ../packages/baileys/LICENSE dist/LICENSE-Baileys.txt
    @(
        "Source: https://github.com/WhiskeySockets/Baileys/tree/$revision/packages/baileys"
        "Source tree: $tree"
        "Bridge lock SHA-256: $((Get-FileHash package-lock.json).Hash)"
        "Bundle SHA-256: $((Get-FileHash dist/bridge.mjs).Hash)"
        "Experimental local QA only"
    ) | Set-Content -Encoding utf8NoBOM dist/BAILEYS-PREVIEW.txt
    if (Test-Path $destination) {
        $destination += "-$([guid]::NewGuid())"
    }
    Move-Item -LiteralPath dist -Destination $destination
    Write-Output "Verified candidate: $destination"
} finally {
    Pop-Location
    $env:DAK_DATA = $before
    Remove-Item -LiteralPath $scratch -Force -Recurse
}
