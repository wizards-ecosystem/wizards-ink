[CmdletBinding()]
param(
    [ValidateNotNullOrEmpty()][ValidateScript({ $_ -gt 0 })][int[]]$Lines = @(10000, 100000, 1000000),
    [ValidateNotNullOrEmpty()][ValidateSet("regular", "irregular", "holes", "selfhost")][string[]]$Shapes = @("regular", "irregular", "holes", "selfhost"),
    [ValidateRange(1, 1000)][int]$Repeats = 8,
    [ValidateRange(1, 64)][int]$Clients = 4,
    [ValidateRange(1, 3600)][int]$TimeoutSeconds = 300,
    [ValidateRange(1, 64)][int]$Jobs = 3,
    [string]$TargetDir = "",
    [string]$Out = ""
)
$ErrorActionPreference = "Stop"
if (($Lines | Sort-Object -Unique).Count -ne $Lines.Count -or ($Shapes | Sort-Object -Unique).Count -ne $Shapes.Count) { throw "duplicate sizes or shapes would overwrite raw evidence" }
$root = (Resolve-Path (Join-Path $PSScriptRoot "../..")).Path
$utf8 = New-Object System.Text.UTF8Encoding $false
if (-not $TargetDir) { $TargetDir = Join-Path $root "target" }
$TargetDir = [System.IO.Path]::GetFullPath($TargetDir)
$recordDir = if ($Out) { [System.IO.Path]::GetFullPath($Out) + ".artifacts" } else { Join-Path ([System.IO.Path]::GetTempPath()) ("wizzy-scale-record-" + [guid]::NewGuid().ToString("N")) }
if (Test-Path -LiteralPath $recordDir) { throw "record artifacts already exist: $recordDir" }
if ($Out -and (Test-Path -LiteralPath $Out)) { throw "refusing to overwrite retained evidence: $Out" }
New-Item -ItemType Directory -Path $recordDir | Out-Null
function Invoke-Native([scriptblock]$Command) {
    $prior = $ErrorActionPreference; $ErrorActionPreference = "Continue"
    try { $output = & $Command; $script:NativeExit = $LASTEXITCODE; $output } finally { $ErrorActionPreference = $prior }
}
function Input-Hashes {
    $result = [ordered]@{}
    $paths = @(rg --files crates generated/selfhost -g "*.rs" -g "*.toml" -g "*.wzi") + @("Cargo.toml", "Cargo.lock", "rust-toolchain.toml", "benchmarks/scale/run.ps1")
    foreach ($path in ($paths | Sort-Object -Unique)) {
        if (Test-Path -LiteralPath $path -PathType Leaf) { $result[$path.Replace('\', '/')] = (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash.ToLowerInvariant() }
    }
    $result
}
Add-Type -TypeDefinition @'
using System;
using System.Diagnostics;
using System.IO;
using System.Threading;
using System.Threading.Tasks;
using System.Text;
using System.Globalization;
public sealed class ScalePipe {
    public readonly TaskCompletionSource<byte[]> Ready = new TaskCompletionSource<byte[]>();
    public readonly Task Done;
    public volatile bool DuplicateReadiness;
    private static bool ReadinessKind(byte[] bytes) {
        string text = Encoding.UTF8.GetString(bytes);
        int index = 0;
        while (index < text.Length && " \t\r\n".IndexOf(text[index]) >= 0) index++;
        if (index == text.Length || text[index++] != '[') return false;
        while (index < text.Length && " \t\r\n".IndexOf(text[index]) >= 0) index++;
        if (index == text.Length || text[index++] != '"') return false;
        var kind = new StringBuilder();
        while (index < text.Length) {
            char value = text[index++];
            if (value == '"') return kind.ToString() == "wizzy-scale-input-ready";
            if (value < 32) return false;
            if (value == '\\') {
                if (index == text.Length) return false;
                value = text[index++];
                switch (value) {
                    case '"': case '\\': case '/': break;
                    case 'b': value = '\b'; break;
                    case 'f': value = '\f'; break;
                    case 'n': value = '\n'; break;
                    case 'r': value = '\r'; break;
                    case 't': value = '\t'; break;
                    case 'u':
                        int scalar;
                        if (index + 4 > text.Length || !int.TryParse(text.Substring(index, 4), NumberStyles.AllowHexSpecifier, CultureInfo.InvariantCulture, out scalar)) return false;
                        value = (char)scalar; index += 4; break;
                    default: return false;
                }
            }
            kind.Append(value);
        }
        return false;
    }
    public ScalePipe(Stream source, string path, bool descriptor) {
        Done = Task.Run(async delegate {
            try {
                using (var output = new FileStream(path, FileMode.CreateNew, FileAccess.Write, FileShare.Read))
                using (var first = new MemoryStream()) {
                    var buffer = new byte[8192];
                    bool published = !descriptor;
                    bool truncated = false;
                    byte[] readyFrame = null;
                    int count;
                    while ((count = await source.ReadAsync(buffer, 0, buffer.Length)) != 0) {
                        await output.WriteAsync(buffer, 0, count);
                        await output.FlushAsync();
                        if (descriptor) {
                            for (int i = 0; i < count; i++) {
                                if (buffer[i] == 10) {
                                    if (!published) readyFrame = first.ToArray();
                                    else if (!truncated && ReadinessKind(first.ToArray())) DuplicateReadiness = true;
                                    published = true;
                                    first.SetLength(0); truncated = false;
                                    continue;
                                }
                                if (first.Length == 65536) {
                                    if (!published) Ready.TrySetException(new InvalidDataException("readiness exceeds 64 KiB"));
                                    else if (ReadinessKind(first.ToArray())) DuplicateReadiness = true;
                                    published = true;
                                    truncated = true;
                                }
                                if (!truncated) first.WriteByte(buffer[i]);
                            }
                        }
                        if (readyFrame != null) { Ready.TrySetResult(readyFrame); readyFrame = null; }
                    }
                    if (!published) Ready.TrySetException(new EndOfStreamException("EOF before readiness"));
                }
            } catch (Exception error) {
                Ready.TrySetException(error);
                throw;
            }
        });
    }
}
public sealed class ScaleMonitor {
    public readonly Stopwatch Watch;
    public readonly Task Done;
    public long Peak, SampledPeak, Samples;
    public volatile bool TimedOut;
    private volatile bool stopped;
    private readonly Process child;
    private readonly int seconds;
    private readonly object gate = new object();
    private Process worker;
    public ScaleMonitor(Process process, int timeout, Stopwatch watch) {
        child = process; seconds = timeout; Watch = watch;
        Done = Task.Run(delegate {
            while (!stopped) {
                try {
                    child.Refresh();
                    Peak = Math.Max(Peak, child.PeakWorkingSet64);
                    SampledPeak = Math.Max(SampledPeak, child.WorkingSet64);
                    Samples++;
                } catch (InvalidOperationException) {} catch (System.ComponentModel.Win32Exception) {}
                if (Watch.Elapsed.TotalSeconds >= seconds) {
                    TimedOut = true;
                    StopProcess(child);
                    Process captured;
                    lock (gate) { captured = worker; }
                    StopProcess(captured);
                    break;
                }
                Thread.Sleep(20);
            }
        });
    }
    public void SetWorker(Process process) {
        bool stop;
        lock (gate) {
            worker = process;
            stop = TimedOut;
        }
        if (stop) StopProcess(process);
    }
    public static void StopProcess(Process process) {
        if (process == null) return;
        try { if (!process.HasExited) process.Kill(); } catch (InvalidOperationException) {} catch (System.ComponentModel.Win32Exception) {}
    }
    public bool Finish() { stopped = true; bool finished = Done.Wait(2000); Watch.Stop(); return finished; }
}
'@
$snapshotScript = @'
param([string]$Descriptor, [string]$Destination, [string]$Manifest, [string]$Before = "")
$ErrorActionPreference = "Stop"
$utf8 = New-Object System.Text.UTF8Encoding $false, $true
try {
    $ready = [System.IO.File]::ReadAllText($Descriptor, $utf8) | ConvertFrom-Json
    $root = [System.IO.Path]::GetFullPath($ready[2])
    if ((Get-Item -LiteralPath $root -Force).Attributes -band [System.IO.FileAttributes]::ReparsePoint) { throw "input root is a reparse point" }
    $items = @(Get-ChildItem -LiteralPath $root -Force -Recurse)
    if (@($items | Where-Object { $_.Attributes -band [System.IO.FileAttributes]::ReparsePoint }).Count) { throw "input tree contains a reparse point" }
    $paths = [string[]]@($items | Where-Object { -not $_.PSIsContainer } | ForEach-Object { $_.FullName })
    [Array]::Sort($paths, [StringComparer]::Ordinal)
    if (-not $paths.Length) { throw "empty input tree" }
    if ($Destination) {
        if (Test-Path -LiteralPath $Destination) { throw "copy destination already exists" }
        New-Item -ItemType Directory -Path $Destination | Out-Null
    }
    $files = @(); $modules = [long]0; $lines = [long]0; $sourceBytes = [long]0
    $seen = New-Object 'System.Collections.Generic.HashSet[string]' ([StringComparer]::Ordinal)
    foreach ($path in $paths) {
        $relative = $path.Substring($root.Length + 1).Replace('\', '/')
        if (-not $path.StartsWith($root + [System.IO.Path]::DirectorySeparatorChar, [StringComparison]::Ordinal) -or -not $seen.Add($relative)) { throw "duplicate or escaped input path" }
        $stream = [System.IO.File]::Open($path, [System.IO.FileMode]::Open, [System.IO.FileAccess]::Read, [System.IO.FileShare]::Read)
        try {
            $length = $stream.Length
            $sha = [System.Security.Cryptography.SHA256]::Create()
            try { $hash = ([BitConverter]::ToString($sha.ComputeHash($stream))).Replace('-', '').ToLowerInvariant() } finally { $sha.Dispose() }
            if ($Destination) {
                $copy = Join-Path $Destination $relative
                [System.IO.Directory]::CreateDirectory([System.IO.Path]::GetDirectoryName($copy)) | Out-Null
                $output = [System.IO.File]::Open($copy, [System.IO.FileMode]::CreateNew, [System.IO.FileAccess]::Write, [System.IO.FileShare]::None)
                try { $stream.Position = 0; $stream.CopyTo($output); $output.Flush() } finally { $output.Dispose() }
                if ((Get-Item -LiteralPath $copy).Length -ne $length -or (Get-FileHash -LiteralPath $copy -Algorithm SHA256).Hash.ToLowerInvariant() -cne $hash) { throw "retained copy mismatch" }
            }
            if ([System.IO.Path]::GetExtension($path) -ceq '.wzi') {
                $modules++; $sourceBytes += $length; $stream.Position = 0
                $reader = [System.IO.StreamReader]::new($stream, $utf8, $false, 65536, $true)
                try { $text = $reader.ReadToEnd() } finally { $reader.Dispose() }
                $lines += $text.Length - $text.Replace("`n", '').Length
                if ($text.Length -gt 0 -and -not $text.EndsWith("`n")) { $lines++ }
            }
            $stream.Position = 0; $sha = [System.Security.Cryptography.SHA256]::Create()
            try { $verified = ([BitConverter]::ToString($sha.ComputeHash($stream))).Replace('-', '').ToLowerInvariant() } finally { $sha.Dispose() }
            if ($stream.Length -ne $length -or $verified -cne $hash) { throw "input changed during snapshot" }
            $files += [ordered]@{path=$relative;bytes=$length;sha256=$hash}
        } finally { $stream.Dispose() }
    }
    $afterItems = @(Get-ChildItem -LiteralPath $root -Force -Recurse)
    if (@($afterItems | Where-Object { $_.Attributes -band [System.IO.FileAttributes]::ReparsePoint }).Count) { throw "input tree gained a reparse point" }
    $afterPaths = [string[]]@($afterItems | Where-Object { -not $_.PSIsContainer } | ForEach-Object { $_.FullName })
    [Array]::Sort($afterPaths, [StringComparer]::Ordinal)
    if (($paths | ConvertTo-Json -Compress) -cne ($afterPaths | ConvertTo-Json -Compress)) { throw "input path set changed during snapshot" }
    if ($modules -ne $ready[5] -or $lines -ne $ready[6] -or $sourceBytes -ne $ready[7]) { throw "actual source totals do not match readiness" }
    if ($Before) {
        $beforeRecord = [System.IO.File]::ReadAllText($Before, $utf8) | ConvertFrom-Json
        if (($files | ConvertTo-Json -Depth 8 -Compress) -cne ($beforeRecord.files | ConvertTo-Json -Depth 8 -Compress)) { throw "missing, extra, or changed input after measurement" }
    }
    $record = [ordered]@{schema=1;root=$root;files=$files;modules=$modules;lines=$lines;source_bytes=$sourceBytes;retained_copies=$Destination}
    [System.IO.File]::WriteAllText($Manifest, ($record | ConvertTo-Json -Depth 8) + "`n", $utf8)
    [ordered]@{status="verified";manifest_sha256=(Get-FileHash -LiteralPath $Manifest -Algorithm SHA256).Hash.ToLowerInvariant()} | ConvertTo-Json -Compress
} catch { [Console]::Error.WriteLine($_.Exception.ToString()); exit 1 }
'@
$snapshotPath = Join-Path $recordDir "input-snapshot.ps1"
[System.IO.File]::WriteAllText($snapshotPath, $snapshotScript, $utf8)
function Process-Start([string]$Executable, [string[]]$Arguments, [bool]$InputPipe = $false) {
    foreach ($argument in $Arguments) { if ($argument.Contains('"') -or $argument.Contains("`n") -or $argument.Contains("`r") -or $argument.EndsWith('\')) { throw "argument cannot be represented by process argument encoder" } }
    $start = New-Object System.Diagnostics.ProcessStartInfo
    $start.FileName = $Executable; $start.Arguments = ($Arguments | ForEach-Object { '"' + $_ + '"' }) -join " "
    $start.UseShellExecute = $false; $start.CreateNoWindow = $true
    $start.RedirectStandardOutput = $true; $start.RedirectStandardError = $true; $start.RedirectStandardInput = $InputPipe
    $process = New-Object System.Diagnostics.Process; $process.StartInfo = $start
    try { if (-not $process.Start()) { throw "process start failed" } } catch { $process.Dispose(); throw }
    $process
}
function Await-Capture($Pipe) {
    if (-not $Pipe.Done.Wait(2000)) { throw "raw pipe drain did not finish within cleanup bound" }
    $null = $Pipe.Done.GetAwaiter().GetResult()
}
function Input-Snapshot($Monitor, [string]$Label, [string]$Descriptor, [string]$Before = "") {
    if ($Monitor.TimedOut) { throw "launch deadline exceeded" }
    $manifest = Join-Path $recordDir "$Label.inputs.json"
    $destination = if ($Before) { "" } else { Join-Path $recordDir "$Label.inputs" }
    $shell = [System.Diagnostics.Process]::GetCurrentProcess().MainModule.FileName
    $outPath = Join-Path $recordDir "$Label.worker.stdout.json"; $errPath = Join-Path $recordDir "$Label.worker.stderr.txt"
    $worker = $null; $output = $null; $errorOutput = $null; $primary = $null
    try {
        $workerArguments = @("-NoProfile", "-NonInteractive", "-File", $snapshotPath, "-Descriptor", $Descriptor, "-Manifest", $manifest)
        if ($destination) { $workerArguments += @("-Destination", $destination) }
        if ($Before) { $workerArguments += @("-Before", $Before) }
        $worker = Process-Start $shell $workerArguments
        $Monitor.SetWorker($worker)
        $output = [ScalePipe]::new($worker.StandardOutput.BaseStream, $outPath, $false)
        $errorOutput = [ScalePipe]::new($worker.StandardError.BaseStream, $errPath, $false)
        while (-not $worker.WaitForExit(20)) {
            if ($Monitor.TimedOut) { throw "launch deadline exceeded during input snapshot" }
            if ($output.Done.IsFaulted -or $errorOutput.Done.IsFaulted) { throw "input worker raw pipe failed" }
        }
        Await-Capture $output; Await-Capture $errorOutput
        if ($Monitor.TimedOut -or $worker.ExitCode -ne 0) { throw "input snapshot worker refused" }
        $result = [System.IO.File]::ReadAllText($outPath, $utf8) | ConvertFrom-Json
        if ($result.status -cne "verified" -or $result.manifest_sha256 -cne (Get-FileHash -LiteralPath $manifest -Algorithm SHA256).Hash.ToLowerInvariant()) { throw "input snapshot manifest binding failed" }
        [ordered]@{path=$manifest;sha256=$result.manifest_sha256;copies=$destination;worker_stdout=$outPath;worker_stderr=$errPath}
    } catch { $primary = $_.Exception; throw } finally {
        $cleanupErrors = @(); $drains = @(); $exited = $true; $workerId = $null
        try {
            if ($worker) {
                $workerId = $worker.Id
                [ScaleMonitor]::StopProcess($worker)
                $exited = $worker.WaitForExit(2000)
                if (-not $exited) { $cleanupErrors += [TimeoutException]::new("input worker did not exit within cleanup bound") }
                foreach ($entry in @(@{name="stdout";pipe=$output}, @{name="stderr";pipe=$errorOutput})) {
                    if ($entry.pipe) {
                        try { Await-Capture $entry.pipe; $drains += @{pipe=$entry.name;status="completed"} }
                        catch { $cleanupErrors += $_.Exception; $drains += @{pipe=$entry.name;status="refused";message=$_.Exception.ToString()} }
                    } else { $drains += @{pipe=$entry.name;status="not-started"} }
                }
            }
            $cleanup = [ordered]@{worker_pid=$workerId;worker_exited=$exited;readers=$drains;primary_failure=if ($primary) {$primary.ToString()} else {$null}}
            try { [System.IO.File]::WriteAllText((Join-Path $recordDir "$Label.worker.cleanup.json"), ($cleanup | ConvertTo-Json -Depth 8) + "`n", $utf8) }
            catch { $cleanupErrors += $_.Exception }
        } finally { if ($exited) { if ($worker) { $worker.Dispose() }; $Monitor.SetWorker($null) } }
        if ($cleanupErrors.Count) {
            if ($primary) { $cleanupErrors = @($primary) + $cleanupErrors }
            $outcomes = ($drains | ForEach-Object { "$($_.pipe)=$($_.status)" }) -join "; "
            throw [AggregateException]::new("input snapshot and reader cleanup refused ($outcomes)", [Exception[]]$cleanupErrors)
        }
    }
}
function Readiness([byte[]]$Bytes, [string]$Shape, [long]$Target) {
    $strictUtf8 = New-Object System.Text.UTF8Encoding $false, $true
    $text = $strictUtf8.GetString($Bytes)
    if (-not $text.StartsWith('[') -or -not $text.EndsWith(']') -or $text.Contains("`r")) { throw "invalid readiness framing" }
    $ready = $text | ConvertFrom-Json
    if ($ready -isnot [array] -or $ready.Count -ne 8 -or $ready[0] -isnot [string] -or $ready[0] -cne 'wizzy-scale-input-ready' -or $ready[2] -isnot [string] -or $ready[3] -isnot [string] -or $ready[3] -cne $Shape) { throw "invalid readiness schema" }
    foreach ($index in @(1, 4, 5, 6, 7)) {
        if (($ready[$index] -isnot [int] -and $ready[$index] -isnot [long]) -or $ready[$index] -le 0) { throw "readiness requires positive integer fields" }
    }
    if ($ready[1] -ne 1 -or $ready[4] -ne $Target -or -not [System.IO.Path]::IsPathRooted($ready[2]) -or [System.IO.Path]::GetFullPath($ready[2]) -cne $ready[2] -or -not (Test-Path -LiteralPath $ready[2] -PathType Container)) { throw "mismatched readiness identity" }
    ,$ready
}
function Check-Readiness-Count([string]$Path) {
    $strictUtf8 = New-Object System.Text.UTF8Encoding $false, $true
    $count = 0
    foreach ($line in [System.IO.File]::ReadLines($Path, $strictUtf8)) {
        try { $value = $line | ConvertFrom-Json } catch { continue }
        if ($value -is [array] -and $value.Count -gt 0 -and $value[0] -is [string] -and $value[0] -ceq 'wizzy-scale-input-ready') { $count++ }
    }
    if ($count -ne 1) { throw "missing or duplicate readiness descriptor" }
}
function Thresholds($record, [string]$tier) {
    $limits = if ($tier -eq "A") { [ordered]@{cold_open_ns=7410000000;warm_noop_edit_ns=10000000;function_edit_ns=1000000000;type_at_ns=10000000;fits_ns=5000000000;rename_ns=5000000000} } else { [ordered]@{cold_open_ns=60000000000;warm_noop_edit_ns=10000000;function_edit_ns=1000000000;type_at_ns=10000000;fits_ns=2000000000;rename_ns=5000000000} }
    $failures = @(); $operations = @{cold_open_ns="cold_open";warm_noop_edit_ns="no_op";function_edit_ns="implementation_edit";type_at_ns="hover";fits_ns="completion";rename_ns="rename"}
    if ($record.input_binding.status -cne "verified" -or -not $record.input_binding.acknowledged) { $failures += "input_binding" }
    foreach ($name in $limits.Keys) {
        $operation = $record.($operations[$name])
        if ($name -in @("warm_noop_edit_ns", "function_edit_ns")) { $operation = $operation.outcome }
        if ($null -eq $record.$name -or $operation.status -ne "completed" -or ($null -ne $operation.errors -and $operation.errors -ne 0) -or [decimal]$record.$name -ge $limits[$name]) { $failures += $name }
    }
    $semantic = $record.implementation_edit.semantic_query_counts
    $identity = $record.implementation_edit.result_identities
    foreach ($phase in @("inference", "linearity", "effect", "reach", "determinism", "channel_shape")) {
        $executions = $semantic.("${phase}_executions")
        $reuses = $semantic.("${phase}_reuses")
        $owners = $identity.phases.$phase
        $complete = $true
        foreach ($field in @("before", "after", "same_immutable_result", "unmatched_before", "unmatched_after", "absent_before", "absent_after")) {
            if ($null -eq $owners.$field -or $owners.$field -lt 0) { $complete = $false }
        }
        $changed = if ($phase -eq "channel_shape") { $executions -eq 0 -and $owners.unmatched_after -eq 0 -and $owners.unmatched_before -eq 0 } else { $executions -gt 0 -and $owners.unmatched_after -gt 0 }
        if ($null -eq $executions -or $null -eq $reuses -or -not $changed -or $reuses -le 0 -or $identity.status -ne "completed" -or $owners.status -ne "completed" -or -not $complete -or $owners.before -le 0 -or $owners.after -le 0 -or $owners.same_immutable_result -le 0 -or $owners.before -ne ($owners.same_immutable_result + $owners.unmatched_before) -or $owners.after -ne ($owners.same_immutable_result + $owners.unmatched_after)) { $failures += "semantic_reuse_evidence_$phase" }
    }
    $shapeChanged = $record.exported_type.edit
    $shapeOwners = $shapeChanged.result_identities.phases.channel_shape
    if ($null -eq $shapeChanged.semantic_query_counts.channel_shape_executions -or $shapeChanged.semantic_query_counts.channel_shape_executions -le 0 -or $shapeChanged.result_identities.status -ne "completed" -or $shapeOwners.status -ne "completed" -or $null -eq $shapeOwners.unmatched_after -or $shapeOwners.unmatched_after -le 0 -or $null -eq $shapeOwners.after -or $null -eq $shapeOwners.same_immutable_result -or $shapeOwners.same_immutable_result -lt 0 -or $shapeOwners.after -ne ($shapeOwners.same_immutable_result + $shapeOwners.unmatched_after)) { $failures += "channel_shape_change_evidence" }
    if ($null -eq $semantic.effect_iterations -or $null -eq $semantic.effect_component_solves -or $semantic.effect_component_solves -le 0 -or $semantic.effect_iterations -lt $semantic.effect_executions -or $semantic.effect_component_solves -gt $semantic.effect_iterations) { $failures += "effect_work_evidence" }
    if ($record.cancellation.outcome -ne "compiler-cancelled" -or -not $record.cancellation.signalled -or $null -eq $record.cancellation.answer_after_cancel_ns -or [decimal]$record.cancellation.answer_after_cancel_ns -ge 5000000) { $failures += "cancellation" }
    if ($tier -eq "B") {
        if ($record.process.memory_status -ne "sampled" -or $record.process.memory_samples -le 0 -or $record.process.peak_working_set_bytes -le 0) { $failures += "resident_memory" }
        $clients = $record.concurrent_clients
        $complete = $clients.clients -gt 0 -and $clients.repeats -gt 0 -and @($clients.samples).Count -eq ($clients.clients * $clients.repeats)
        if ($complete) {
            foreach ($client in 0..($clients.clients - 1)) {
                $responses = @($clients.samples | Where-Object { $_.client -eq $client })
                if ($responses.Count -ne $clients.repeats -or @($responses | Where-Object { $_.outcome.status -ne "completed" -or $null -eq $_.queue_ns -or $null -eq $_.service_ns -or $null -eq $_.end_to_end_ns }).Count -ne 0) { $complete = $false }
                foreach ($repeat in 0..($clients.repeats - 1)) {
                    if (@($responses | Where-Object { $null -ne $_.repeat -and $_.repeat -eq $repeat }).Count -ne 1) { $complete = $false }
                }
            }
        }
        if (-not $complete) { $failures += "concurrent_clients" }
    }
    [ordered]@{tier=$tier;strict_bounds_ns=$limits;cancellation_strict_bound_ns=5000000;failures=$failures;met=($failures.Count -eq 0);row_declaration="owner only"}
}
Push-Location $root
try {
    $commit = (Invoke-Native { git rev-parse HEAD }).Trim(); $tree = (Invoke-Native { git status --porcelain }) -join "`n"
    $inputHashes = Input-Hashes
    $buildCommand = @("cargo", "build", "--release", "--locked", "-p", "wizc", "--example", "scale_bench", "--target-dir", $TargetDir, "--jobs", "$Jobs")
    Invoke-Native { cargo build --release --locked -p wizc --example scale_bench --target-dir $TargetDir --jobs $Jobs } | Out-Null
    if ($script:NativeExit -ne 0) { throw "the scale benchmark did not build" }
    $binary = Join-Path $TargetDir "release/examples/scale_bench.exe"
    if ([System.Environment]::OSVersion.Platform -ne [System.PlatformID]::Win32NT) { $binary = Join-Path $TargetDir "release/examples/scale_bench" }
    $binaryHash = (Get-FileHash -LiteralPath $binary -Algorithm SHA256).Hash.ToLowerInvariant(); $runs = @()
    foreach ($shape in $Shapes) {
        $sizes = if ($shape -eq "selfhost") { @($Lines[0]) } else { $Lines }
        foreach ($size in $sizes) {
            $label = "$shape-$size"; $arguments = @("--lines", "$size", "--shape", $shape, "--repeats", "$Repeats", "--clients", "$Clients", "--repository", $root, "--input-checkpoint")
            $outPath = Join-Path $recordDir "$label.stdout.json"; $errPath = Join-Path $recordDir "$label.stderr.txt"
            $binding = [ordered]@{status="refused";acknowledged=$false;snapshot_worker_sha256=(Get-FileHash -LiteralPath $snapshotPath -Algorithm SHA256).Hash.ToLowerInvariant()}
            $exitCode = $null; $cleanupErrors = @()
            $process = $null; $monitor = $null; $stdout = $null; $stderr = $null
            $watch = [System.Diagnostics.Stopwatch]::StartNew()
            try {
                $process = Process-Start $binary $arguments $true
                $monitor = [ScaleMonitor]::new($process, $TimeoutSeconds, $watch)
                $stdout = [ScalePipe]::new($process.StandardOutput.BaseStream, $outPath, $false)
                $stderr = [ScalePipe]::new($process.StandardError.BaseStream, $errPath, $true)
                while (-not $stderr.Ready.Task.IsCompleted) {
                    if ($monitor.TimedOut) { throw "launch deadline exceeded before readiness" }
                    if ($stdout.Done.IsFaulted -or $stderr.Done.IsFaulted) { throw "raw pipe reader failed" }
                    [System.Threading.Thread]::Sleep(20)
                }
                $descriptorBytes = $stderr.Ready.Task.GetAwaiter().GetResult()
                $ready = Readiness $descriptorBytes $shape $size
                $descriptorPath = Join-Path $recordDir "$label.readiness.json"
                [System.IO.File]::WriteAllBytes($descriptorPath, $descriptorBytes)
                $binding.readiness = $descriptorPath; $binding.root = $ready[2]
                $binding.before = Input-Snapshot $monitor "$label.before" $descriptorPath
                if ($monitor.TimedOut -or $stdout.Done.IsFaulted -or $stderr.Done.IsFaulted -or $stderr.DuplicateReadiness -or $process.HasExited) { throw "child, descriptor, or raw reader failed before acknowledgment" }
                $process.StandardInput.Write("start`n"); $process.StandardInput.Flush(); $process.StandardInput.Close()
                $binding.acknowledged = $true
                while (-not $process.WaitForExit(20)) {
                    if ($monitor.TimedOut) { throw "launch deadline exceeded during measurement" }
                    if ($stdout.Done.IsFaulted -or $stderr.Done.IsFaulted -or $stderr.DuplicateReadiness) { throw "raw pipe or descriptor failed" }
                }
                Await-Capture $stdout; Await-Capture $stderr
                Check-Readiness-Count $errPath
                $exitCode = $process.ExitCode
                if ($monitor.TimedOut -or $exitCode -ne 0) { throw "child did not complete normally" }
                $record = [System.IO.File]::ReadAllText($outPath, $utf8) | ConvertFrom-Json
                if ($null -eq $record -or $record.schema -ne 2 -or $record.shape -cne $shape -or $record.target_lines -ne $size -or $record.root -cne $ready[2] -or $record.modules -ne $ready[5] -or $record.lines -ne $ready[6] -or $record.source_bytes -ne $ready[7] -or $record.status -ceq "input-checkpoint-refused") { throw "final report does not match readiness" }
                $binding.after = Input-Snapshot $monitor "$label.after" $descriptorPath $binding.before.path
                if ($monitor.TimedOut) { throw "launch deadline exceeded before input binding completed" }
                $binding.status = "verified"
            } catch {
                $binding.message = $_.Exception.ToString()
                $record = [pscustomobject]@{status=if ($monitor.TimedOut) {"timeout"} else {"input-binding-refused"};message=$_.Exception.Message}
            } finally {
                if ($process) {
                    try { $process.StandardInput.Close() } catch { $cleanupErrors += $_.Exception.Message }
                    [ScaleMonitor]::StopProcess($process)
                    if (-not $process.WaitForExit(2000)) { $cleanupErrors += "child did not exit within cleanup bound" } else { $exitCode = $process.ExitCode }
                }
                if ($binding.root -and (Split-Path -Leaf $binding.root) -cmatch '^wizzy-scale-\d+-\d+$' -and [System.IO.Path]::GetFullPath((Split-Path -Parent $binding.root)).TrimEnd('\', '/') -ieq [System.IO.Path]::GetTempPath().TrimEnd('\', '/')) {
                    try { Remove-Item -LiteralPath $binding.root -Recurse -Force -ErrorAction Stop } catch { $cleanupErrors += $_.Exception.Message }
                }
                foreach ($pipe in @($stdout, $stderr)) { if ($pipe) { try { Await-Capture $pipe } catch { $cleanupErrors += $_.Exception.Message } } }
                if ($monitor) { if (-not $monitor.Finish()) { $cleanupErrors += "process sampler did not finish within cleanup bound" } } else { $watch.Stop() }
                if ($cleanupErrors.Count) { $binding.status = "refused"; $record = [pscustomobject]@{status="cleanup-refused"} }
            }
            $binding.cleanup_errors = $cleanupErrors
            $record | Add-Member -NotePropertyName input_binding -NotePropertyValue $binding
            $record | Add-Member -NotePropertyName process -NotePropertyValue ([ordered]@{exit_code=$exitCode;timeout=$monitor.TimedOut;wall_seconds=$watch.Elapsed.TotalSeconds;command=(@($binary)+$arguments);stdout_sha256=if (Test-Path -LiteralPath $outPath -PathType Leaf) {(Get-FileHash -LiteralPath $outPath -Algorithm SHA256).Hash.ToLowerInvariant()} else {$null};stderr_sha256=if (Test-Path -LiteralPath $errPath -PathType Leaf) {(Get-FileHash -LiteralPath $errPath -Algorithm SHA256).Hash.ToLowerInvariant()} else {$null};peak_working_set_bytes=$monitor.Peak;sampled_working_set_peak_bytes=$monitor.SampledPeak;memory_samples=$monitor.Samples;memory_status=if ($monitor.Samples) {"sampled"} else {"missing"};poll_interval_ms=20;memory_scope="Whole benchmark process; OS working set, not compiler cumulative logical storage; polling can miss short peaks"})
            if ($shape -eq "regular" -and $size -eq 100000) { $record | Add-Member -NotePropertyName tier_A -NotePropertyValue (Thresholds $record "A") }
            if ($shape -eq "regular" -and $size -eq 1000000) { $record | Add-Member -NotePropertyName tier_B -NotePropertyValue (Thresholds $record "B") }
            $runs += $record; Write-Host "$label : $($record.status), $($watch.Elapsed.TotalSeconds) s, peak working set $($monitor.Peak) bytes"; if ($process) { $process.Dispose() }
        }
    }
    $unchanged = (($inputHashes | ConvertTo-Json -Compress) -ceq ((Input-Hashes) | ConvertTo-Json -Compress))
    $gate = [ordered]@{schema=2;commit=$commit;head_after=(Invoke-Native { git rev-parse HEAD }).Trim();tree=if ($tree) {"dirty"} else {"clean"};tree_porcelain_before=$tree;tree_porcelain_after=((Invoke-Native { git status --porcelain }) -join "`n");source_inputs_unchanged=$unchanged;source_sha256=$inputHashes;binary_sha256=$binaryHash;binary=$binary;build_profile="release";build_command=$buildCommand;rustc=(Invoke-Native { rustc --version }).Trim();os=[System.Environment]::OSVersion.VersionString;processors=[System.Environment]::ProcessorCount;recorded=(Get-Date).ToUniversalTime().ToString("yyyy-MM-ddTHH:mm:ssZ");artifacts=$recordDir;quiet_host="Not established by runner; coordinator retains host conditions";runs=$runs}
    $json = $gate | ConvertTo-Json -Depth 32
    if ($Out) { [System.IO.File]::WriteAllText([System.IO.Path]::GetFullPath($Out), $json + "`n", $utf8) } else { $json }
    if (-not $unchanged -or $gate.head_after -ne $commit) { throw "compiler source changed during measurement; retained run is unqualified" }
    if (@($runs | Where-Object { $_.input_binding.status -cne "verified" }).Count) { throw "input binding refused; partial evidence retained" }
} finally { Pop-Location }
