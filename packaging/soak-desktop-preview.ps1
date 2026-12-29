#Requires -Version 7.0
[CmdletBinding(DefaultParameterSetName = 'Preview')]
param(
    [Parameter(Mandatory, ParameterSetName = 'Preview')][string]$ZipPath,
    [Parameter(Mandatory, ParameterSetName = 'Preview')]
    [ValidatePattern('\A[0-9a-fA-F]{64}\z')][string]$ExpectedSha256,
    [Parameter(ParameterSetName = 'Preview')][switch]$TwoHours,
    [Parameter(Mandatory, ParameterSetName = 'Fixture')][switch]$FixtureOnly
)

$ErrorActionPreference = 'Stop'
$fixtures = Join-Path $PSScriptRoot 'desktop-preview-fixtures'
$temp = [IO.Path]::GetTempPath()
if ($env:LOCALAPPDATA) {
    $agentTemp = Join-Path $env:LOCALAPPDATA 'Temp/whats-rs'
    if (Test-Path -LiteralPath $agentTemp -PathType Container) { $temp = $agentTemp }
}
$root = Join-Path $temp ("whats-rs-preview-soak-" + [guid]::NewGuid())
$profile = Join-Path $root 'profile'
$settings = Join-Path $profile 'whats-rs-preview/config'
$archive = Join-Path $profile 'whats-rs-preview/state/accounts/1/baileys'
$markers = Join-Path $root 'markers'
$stage = Join-Path $root 'preview'
$node = Join-Path $stage 'runtime/node.exe'
$bridgeFile = Join-Path $stage 'bridge/bridge.mjs'
$credential = $null
$app = $null
$bridge = $null
$result = $null
$generation = 0
$previewWindow = [IntPtr]::Zero
$failure = $null
$diagnostics = $null
$cleanupErrors = [System.Collections.Generic.List[string]]::new()

function New-TestProcessInfo([string]$Executable) {
    $info = [Diagnostics.ProcessStartInfo]::new($Executable)
    $info.UseShellExecute = $false
    $info.CreateNoWindow = $true
    $info.Environment['DAK_DATA'] = $profile
    $info.Environment['DAK_PREVIEW_TEST_ROOT'] = $root
    foreach ($variable in 'DAK_BRIDGE', 'DAK_NODE', 'NODE_OPTIONS', 'NODE_PATH', 'NODE_V8_COVERAGE', 'NODE_COMPILE_CACHE') {
        [void]$info.Environment.Remove($variable)
    }
    return $info
}

function Get-TestBridge([string]$RunDirectory) {
    $pidFile = Join-Path $RunDirectory 'pid'
    if (!(Test-Path -LiteralPath $pidFile -PathType Leaf)) { return }
    $bridgeId = [int](Get-Content -LiteralPath $pidFile -Raw)
    $process = Get-Process -Id $bridgeId -ErrorAction SilentlyContinue
    if (!$process) { return }
    if ([string]::Equals($process.Path, [IO.Path]::GetFullPath($node), [StringComparison]::OrdinalIgnoreCase)) {
        # Retain the OS process handle across exit; do not rely on a reusable PID.
        [void]$process.Handle
        return $process
    }
    $process.Dispose()
}

function Get-TestTextTail([string]$Path, [int]$Count = 40) {
    if (!(Test-Path -LiteralPath $Path -PathType Leaf)) { return $null }
    try {
        $tail = @(Get-Content -LiteralPath $Path -Tail $Count -ErrorAction Stop)
        return ($tail -join "`n")
    } catch {
        return "<unreadable: $($_.Exception.Message)>"
    }
}

function Get-TestBridgeDetail([int]$Generation) {
    $run = Join-Path $markers "bridge-$Generation"
    $parts = [System.Collections.Generic.List[string]]::new()
    $problem = Join-Path $run 'error'
    if (Test-Path -LiteralPath $problem -PathType Leaf) {
        $reason = (Get-TestTextTail $problem 10)
        $parts.Add("fixture error: $($reason.Trim())")
    } else {
        $parts.Add('fixture error: none')
    }
    foreach ($name in 'ready', 'heartbeat', 'shutdown', 'shutdown-before-ready') {
        $path = Join-Path $run $name
        if (Test-Path -LiteralPath $path -PathType Leaf) {
            $when = (Get-Item -LiteralPath $path).LastWriteTimeUtc.ToString('o')
            $parts.Add("${name}=present@$when")
        } else {
            $parts.Add("${name}=absent")
        }
    }
    return ($parts -join ', ')
}

function Get-TestDiagnostics {
    $out = [System.Collections.Generic.List[string]]::new()
    if ($app) {
        try {
            $app.Refresh()
            $exited = $app.HasExited
            $code = 'running'
            if ($exited) { $code = $app.ExitCode }
            $elapsed = -1
            try { $elapsed = [int]([DateTime]::Now - $app.StartTime).TotalSeconds } catch {}
            $window = 'n/a'
            $responding = 'n/a'
            if (!$exited) {
                $window = $app.MainWindowHandle
                $responding = $app.Responding
            }
            $out.Add("app: exited=$exited exitCode=$code elapsedSeconds=$elapsed mainWindowHandle=$window responding=$responding")
        } catch {
            $out.Add("app: unavailable ($($_.Exception.Message))")
        }
    } else {
        $out.Add('app: not started')
    }
    if ($bridge) {
        try {
            $bridge.Refresh()
            $state = 'running'
            if ($bridge.HasExited) { $state = "exited code=$($bridge.ExitCode)" }
            $out.Add("tracked bridge: $state pid=$($bridge.Id)")
        } catch {
            $out.Add("tracked bridge: unavailable ($($_.Exception.Message))")
        }
    } else {
        $out.Add('tracked bridge: none')
    }
    if ($generation -gt 0) {
        $replacement = Test-Path -LiteralPath (Join-Path $markers "bridge-$($generation + 1)")
        $out.Add("current bridge ${generation}: $(Get-TestBridgeDetail $generation); replacementDirectory=$replacement")
    }
    $runs = @(Get-ChildItem -LiteralPath $markers -Directory -ErrorAction SilentlyContinue | Sort-Object Name)
    $out.Add('bridge marker directories: ' + (($runs | ForEach-Object { $_.Name }) -join ', '))
    foreach ($run in $runs) {
        $problem = Join-Path $run.FullName 'error'
        if (Test-Path -LiteralPath $problem -PathType Leaf) {
            $reason = ((Get-TestTextTail $problem 10) -replace "`r?`n", ' | ')
            $out.Add("$($run.Name) error: $reason")
        }
        $trace = Get-TestTextTail (Join-Path $run.FullName 'trace.log') 30
        if ($trace) { $out.Add("$($run.Name) trace tail:`n$trace") }
    }
    foreach ($name in 'panic.log', 'whats-rs.log') {
        $path = Join-Path $profile "whats-rs-preview/state/$name"
        $tail = Get-TestTextTail $path 40
        if ($null -ne $tail -and $tail.Length -gt 0) {
            $out.Add("${name} tail:`n$tail")
        } elseif (Test-Path -LiteralPath $path -PathType Leaf) {
            $out.Add("${name}: empty")
        } else {
            $out.Add("${name}: absent")
        }
    }
    return ($out -join "`n")
}

function Assert-TestPreviewAlive {
    if ($app.HasExited) {
        $elapsed = [int]([DateTime]::Now - $app.StartTime).TotalSeconds
        $shutdown = Test-Path -LiteralPath (Join-Path $markers "bridge-$generation/shutdown")
        throw "Preview exited early (code $($app.ExitCode), ${elapsed}s, bridge $generation, graceful bridge shutdown: $shutdown; $(Get-TestBridgeDetail $generation))."
    }
    if (Test-Path -LiteralPath (Join-Path $profile 'whats-rs-preview/state/panic.log')) {
        throw 'The isolated preview recorded a panic.'
    }
}

function Wait-TestConnection([int]$Generation) {
    $run = Join-Path $markers "bridge-$Generation"
    $timer = [Diagnostics.Stopwatch]::StartNew()
    do {
        Assert-TestPreviewAlive
        $problem = Join-Path $run 'error'
        if (Test-Path -LiteralPath $problem) {
            throw "Bridge ${Generation} fixture failed: $((Get-TestTextTail $problem 10).Trim())"
        }
        if (Test-Path -LiteralPath (Join-Path $markers "bridge-$($Generation + 1)")) {
            throw "Bridge ${Generation} restarted unexpectedly ($(Get-TestBridgeDetail $Generation))."
        }
        if (Test-Path -LiteralPath (Join-Path $run 'ready')) {
            $app.Refresh()
            if ($app.MainWindowHandle -ne [IntPtr]::Zero -and $app.Responding) {
                $process = Get-TestBridge $run
                $shutdown = Test-Path -LiteralPath (Join-Path $run 'shutdown')
                if (!$process) {
                    if ($shutdown -and $app.WaitForExit(1000)) { Assert-TestPreviewAlive }
                    throw "Fixture ${Generation} is not running from the bundled Node path ($(Get-TestBridgeDetail $Generation))."
                }
                if ($process.HasExited) {
                    $code = '<unavailable>'
                    try { $code = $process.ExitCode } catch {}
                    $process.Dispose()
                    if ($shutdown -and $app.WaitForExit(1000)) { Assert-TestPreviewAlive }
                    throw "Fixture ${Generation} exited before the connection was accepted (code $code; $(Get-TestBridgeDetail $Generation))."
                }
                return $process
            }
        }
        Start-Sleep -Milliseconds 100
    } while ($timer.Elapsed.TotalSeconds -lt 45)
    $app.Refresh()
    throw "Timed out waiting for the preview window and synthetic connection ${Generation} (window handle $($app.MainWindowHandle), responding $($app.Responding), $(Get-TestBridgeDetail $Generation))."
}

function Protect-TestPreviewWindow {
    $app.Refresh()
    $handle = $app.MainWindowHandle
    if ($handle -eq [IntPtr]::Zero) { throw 'The preview window has no handle to protect from stray input.' }
    if (!('PreviewSoakWindow' -as [type])) {
        Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;

public static class PreviewSoakWindow
{
    [DllImport("user32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool EnableWindow(IntPtr window, [MarshalAs(UnmanagedType.Bool)] bool enable);

    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool IsWindowEnabled(IntPtr window);

    public static bool DisableInput(IntPtr window)
    {
        if (window == IntPtr.Zero) return false;
        EnableWindow(window, false);
        return !IsWindowEnabled(window);
    }

    public static bool EnableInput(IntPtr window)
    {
        if (window == IntPtr.Zero) return false;
        EnableWindow(window, true);
        return IsWindowEnabled(window);
    }
}
'@
    }
    # The preview is shown and stays responsive; only keyboard and mouse
    # input is disabled so another window cannot quit or drive it mid-soak.
    if (![PreviewSoakWindow]::DisableInput($handle)) {
        throw "Could not disable stray input on the preview window (handle $handle)."
    }
    return $handle
}

function Restore-TestPreviewWindow([IntPtr]$Window) {
    if ($Window -eq [IntPtr]::Zero) { return }
    if (![PreviewSoakWindow]::EnableInput($Window)) {
        throw "Could not re-enable the preview window for its final close (handle $Window)."
    }
}

function Stop-TestProcess($Process) {
    if ($Process -and !$Process.HasExited) {
        $Process.Kill($true)
        if (!$Process.WaitForExit(5000)) { throw 'Timed out cleaning up a test process.' }
    }
}

try {
    New-Item -ItemType Directory -Path $settings, $archive, $markers | Out-Null
    foreach ($file in 'accounts.json', 'settings.json') {
        Copy-Item -LiteralPath (Join-Path $fixtures $file) -Destination $settings
    }

    if ($FixtureOnly) {
        $info = New-TestProcessInfo (Get-Command node -CommandType Application | Select-Object -First 1).Source
        $info.ArgumentList.Add((Join-Path $fixtures 'check.mjs'))
        $info.RedirectStandardOutput = $true
        $info.RedirectStandardError = $true
        $app = [Diagnostics.Process]::Start($info)
        $finished = $app.WaitForExit(20000)
        if (!$finished) { Stop-TestProcess $app }
        $stdout = $app.StandardOutput.ReadToEnd()
        $stderr = $app.StandardError.ReadToEnd()
        if (!$finished -or $app.ExitCode -ne 0) {
            throw "Offline fixture check failed (finished=$finished, exit=$($app.ExitCode), stdout=$($stdout.Trim()), stderr=$($stderr.Trim()))."
        }
        if ($stdout.Trim()) { Write-Output $stdout.TrimEnd() }
        if ($stderr.Trim()) { [Console]::Error.WriteLine($stderr.TrimEnd()) }
    } else {
        if (!$IsWindows -or ![Environment]::UserInteractive) {
            throw 'The packaged soak needs an interactive Windows session. Use -FixtureOnly for headless CI.'
        }
        $zip = Join-Path $root 'preview.zip'
        Copy-Item -LiteralPath $ZipPath -Destination $zip
        $hash = (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash.ToLowerInvariant()
        if ($hash -ne $ExpectedSha256) { throw 'Preview ZIP SHA-256 does not match the supplied hash.' }
        [IO.Compression.ZipFile]::ExtractToDirectory($zip, $stage)
        $exe = Join-Path $stage 'whats-rs.exe'
        foreach ($file in $exe, $node, $bridgeFile) {
            if (!(Test-Path -LiteralPath $file -PathType Leaf)) { throw "Preview ZIP is missing $file." }
        }

        # Replace the staged bridge as well as setting the override: even the
        # bundled fallback must only be able to run the offline fixture.
        Copy-Item -LiteralPath (Join-Path $fixtures 'bridge.mjs') -Destination $bridgeFile -Force
        if (!('PreviewSoakCredential' -as [type])) {
            Add-Type -LiteralPath (Join-Path $fixtures 'ArchiveCredential.cs')
        }
        $credential = [PreviewSoakCredential]::Target($profile, $archive)
        $info = New-TestProcessInfo $exe
        $info.WorkingDirectory = $stage
        $info.Environment['DAK_BRIDGE'] = $bridgeFile
        $info.Environment['DAK_PREVIEW_TEST_NODE'] = $node
        $info.Environment['RUST_LOG'] = 'warn'
        $app = [Diagnostics.Process]::Start($info)

        $generation = 1
        $bridge = Wait-TestConnection $generation
        $previewWindow = Protect-TestPreviewWindow
        $app.Refresh()
        $bridge.Refresh()
        $initial = $app.WorkingSet64 + $bridge.WorkingSet64
        $peak = $initial
        $duration = if ($TwoHours) { 7200 } else { 5 }
        $timer = [Diagnostics.Stopwatch]::StartNew()
        $nextDrop = 0
        do {
            if ($timer.Elapsed.TotalSeconds -ge $nextDrop) {
                # Abruptly end only the verified child so the app has to
                # reconnect on its own. No UI input or real transport link.
                if ($bridge.HasExited) {
                    $code = '<unavailable>'
                    try { $code = $bridge.ExitCode } catch {}
                    throw "Fixture exited before the planned disconnect (code $code; $(Get-TestBridgeDetail $generation))."
                }
                $bridge.Kill()
                if (!$bridge.WaitForExit(5000)) { throw 'Timed out simulating a bridge disconnect.' }
                $bridge.Dispose()
                $bridge = $null
                $generation++
                $bridge = Wait-TestConnection $generation
                $nextDrop = $timer.Elapsed.TotalSeconds + 300
                $seen = [Diagnostics.Stopwatch]::StartNew()
                $heartbeatTime = $null
                $heartbeat = Join-Path (Join-Path $markers "bridge-$generation") 'heartbeat'
            }
            Assert-TestPreviewAlive
            $app.Refresh()
            $bridge.Refresh()
            if ($bridge.HasExited) {
                $code = '<unavailable>'
                try { $code = $bridge.ExitCode } catch {}
                $detail = Get-TestBridgeDetail $generation
                $replacement = Test-Path -LiteralPath (Join-Path $markers "bridge-$($generation + 1)")
                $shutdown = Test-Path -LiteralPath (Join-Path (Join-Path $markers "bridge-$generation") 'shutdown')
                if ($shutdown -and !$replacement) {
                    # The fixture acknowledged the desktop's shutdown request.
                    # Give the preview process time to finish its exit so the
                    # real reason (an early window close) is reported first.
                    if ($app.WaitForExit(2000)) { Assert-TestPreviewAlive }
                    throw "Bridge ${generation} accepted shutdown and exited while the preview stayed running (code $code; $detail)."
                }
                if ($replacement) {
                    throw "Bridge ${generation} exited after the preview supervisor started replacement bridge $($generation + 1) (code $code; $detail)."
                }
                throw "Bridge ${generation} exited unexpectedly (code $code; $detail)."
            }
            if ($app.MainWindowHandle -eq [IntPtr]::Zero -or !$app.Responding) {
                throw 'The preview window stopped responding.'
            }
            $recentBeat = Get-Item -LiteralPath $heartbeat -ErrorAction SilentlyContinue
            if ($recentBeat -and $heartbeatTime -ne $recentBeat.LastWriteTimeUtc) {
                $heartbeatTime = $recentBeat.LastWriteTimeUtc
                $seen.Restart()
            }
            if ($seen.Elapsed.TotalSeconds -gt 45) { throw "Bridge $generation stopped receiving heartbeats." }
            $final = $app.WorkingSet64 + $bridge.WorkingSet64
            $peak = [Math]::Max($peak, $final)
            Start-Sleep -Seconds 1
        } while ($timer.Elapsed.TotalSeconds -lt $duration)

        Restore-TestPreviewWindow $previewWindow
        $closeRequested = $app.CloseMainWindow()
        $closeExited = $closeRequested -and $app.WaitForExit(15000)
        if (!$closeExited -or $app.ExitCode -ne 0) {
            $exitCode = 'running'
            if ($app.HasExited) { $exitCode = $app.ExitCode }
            throw "The preview did not exit cleanly when its window was closed (CloseMainWindow=$closeRequested, exited=$($app.HasExited), exitCode=$exitCode)."
        }
        $shutdown = Join-Path (Join-Path $markers "bridge-$generation") 'shutdown'
        $bridgeExited = $bridge.WaitForExit(5000)
        $bridgeCode = 'running'
        if ($bridgeExited) { $bridgeCode = $bridge.ExitCode }
        $shutdownPresent = Test-Path -LiteralPath $shutdown
        if (!$bridgeExited -or $bridgeCode -ne 0 -or !$shutdownPresent) {
            throw "The final fixture did not acknowledge shutdown and exit cleanly (exited=$bridgeExited, exitCode=$bridgeCode, shutdownMarker=$shutdownPresent; $(Get-TestBridgeDetail $generation))."
        }
        if (Test-Path -LiteralPath (Join-Path $markers "bridge-$($generation + 1)")) {
            throw 'An unexpected replacement bridge started before shutdown.'
        }
        if (Test-Path -LiteralPath (Join-Path $profile 'whats-rs-preview/state/panic.log')) {
            throw 'The isolated preview recorded a panic during shutdown.'
        }
        $result = [ordered]@{
            result = 'pass'
            mode = if ($TwoHours) { 'two-hour-soak' } else { 'smoke' }
            zipSha256 = $hash
            windowsVersion = [Environment]::OSVersion.Version.ToString()
            runSeconds = [Math]::Round($timer.Elapsed.TotalSeconds, 1)
            reconnects = $generation - 1
            combinedWorkingSetMiB = [ordered]@{
                initial = [Math]::Round($initial / 1MB, 1)
                peak = [Math]::Round($peak / 1MB, 1)
                final = [Math]::Round($final / 1MB, 1)
            }
            gracefulShutdown = $true
        }
    }
} catch {
    $failure = $_.Exception.Message
    try { $diagnostics = Get-TestDiagnostics } catch { $diagnostics = "diagnostics unavailable: $($_.Exception.Message)" }
} finally {
    foreach ($process in $app, $bridge) {
        try { Stop-TestProcess $process } catch { $cleanupErrors.Add($_.Exception.Message) }
        finally { if ($process) { $process.Dispose() } }
    }
    # If startup or recovery failed before obtaining a handle, find any
    # remaining children by PID marker and exact per-run executable path.
    foreach ($run in Get-ChildItem -LiteralPath $markers -Directory -ErrorAction SilentlyContinue) {
        $process = $null
        try {
            $process = Get-TestBridge $run.FullName
            Stop-TestProcess $process
        } catch { $cleanupErrors.Add($_.Exception.Message) }
        finally { if ($process) { $process.Dispose() } }
    }
    for ($i = 0; $i -lt 10 -and (Test-Path -LiteralPath $root); $i++) {
        Remove-Item -LiteralPath $root -Recurse -Force -ErrorAction SilentlyContinue
        if (Test-Path -LiteralPath $root) { Start-Sleep -Milliseconds 300 }
    }
    if (Test-Path -LiteralPath $root) {
        $cleanupErrors.Add("Could not remove temporary directory $root.")
    } elseif ($credential) {
        try { [PreviewSoakCredential]::Remove($credential) } catch { $cleanupErrors.Add($_.Exception.Message) }
    }
}
if ($failure) {
    $message = "Preview soak failed: $failure"
    if ($diagnostics) { $message += "`n$diagnostics" }
    if ($cleanupErrors.Count) { $message += "`nCleanup errors: " + ($cleanupErrors -join ' ') }
    throw $message
}
if ($cleanupErrors.Count) { throw ('Preview smoke cleanup failed: ' + ($cleanupErrors -join ' ')) }
if ($result) { $result | ConvertTo-Json -Depth 3 }
