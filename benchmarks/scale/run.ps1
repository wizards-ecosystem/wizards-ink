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
function Thresholds($record, [string]$tier) {
    $limits = if ($tier -eq "A") { [ordered]@{cold_open_ns=5000000000;warm_noop_edit_ns=10000000;function_edit_ns=1000000000;type_at_ns=10000000;fits_ns=5000000000;rename_ns=5000000000} } else { [ordered]@{cold_open_ns=60000000000;warm_noop_edit_ns=10000000;function_edit_ns=1000000000;type_at_ns=10000000;fits_ns=2000000000;rename_ns=5000000000} }
    $failures = @(); $operations = @{cold_open_ns="cold_open";warm_noop_edit_ns="no_op";function_edit_ns="implementation_edit";type_at_ns="hover";fits_ns="completion";rename_ns="rename"}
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
            $label = "$shape-$size"; $arguments = @("--lines", "$size", "--shape", $shape, "--repeats", "$Repeats", "--clients", "$Clients", "--repository", $root)
            if ($root.Contains('"') -or $root.Contains("`n") -or $root.EndsWith('\')) { throw "repository path cannot be represented by process argument encoder" }
            $start = New-Object System.Diagnostics.ProcessStartInfo
            $start.FileName = $binary; $start.Arguments = ($arguments | ForEach-Object { '"' + $_ + '"' }) -join " "
            $start.UseShellExecute = $false; $start.CreateNoWindow = $true; $start.RedirectStandardOutput = $true; $start.RedirectStandardError = $true
            $process = New-Object System.Diagnostics.Process; $process.StartInfo = $start
            $watch = [System.Diagnostics.Stopwatch]::StartNew(); if (-not $process.Start()) { throw "process start failed" }
            $stdout = $process.StandardOutput.ReadToEndAsync(); $stderr = $process.StandardError.ReadToEndAsync()
            $peak = [long]0; $sampledPeak = [long]0; $memorySamples = 0; $timedOut = $false
            while (-not $process.WaitForExit(20)) {
                $process.Refresh()
                try { $peak = [Math]::Max($peak, $process.PeakWorkingSet64); $sampledPeak = [Math]::Max($sampledPeak, $process.WorkingSet64); $memorySamples++ } catch [System.InvalidOperationException] {}
                if ($watch.Elapsed.TotalSeconds -ge $TimeoutSeconds) { $timedOut = $true; $process.Kill(); break }
            }
            $process.WaitForExit(); $watch.Stop(); $outText = $stdout.Result; $errText = $stderr.Result
            [System.IO.File]::WriteAllText((Join-Path $recordDir "$label.stdout.json"), $outText, $utf8)
            [System.IO.File]::WriteAllText((Join-Path $recordDir "$label.stderr.txt"), $errText, $utf8)
            $record = if ($timedOut) { [pscustomobject]@{status="timeout"} } elseif ($process.ExitCode -ne 0) { [pscustomobject]@{status="process-failure"} } else { try { $outText | ConvertFrom-Json } catch { [pscustomobject]@{status="invalid-report";message=$_.Exception.Message} } }
            if (-not $timedOut -and $process.ExitCode -eq 0 -and ($null -eq $record -or $record.schema -ne 2 -or $record.shape -ne $shape -or $record.target_lines -ne $size)) { $record = [pscustomobject]@{status="invalid-report";message="missing or mismatched report identity"} }
            $record | Add-Member -NotePropertyName process -NotePropertyValue ([ordered]@{exit_code=$process.ExitCode;timeout=$timedOut;wall_seconds=$watch.Elapsed.TotalSeconds;command=(@($binary)+$arguments);stdout_sha256=(Get-FileHash -LiteralPath (Join-Path $recordDir "$label.stdout.json") -Algorithm SHA256).Hash.ToLowerInvariant();stderr_sha256=(Get-FileHash -LiteralPath (Join-Path $recordDir "$label.stderr.txt") -Algorithm SHA256).Hash.ToLowerInvariant();peak_working_set_bytes=$peak;sampled_working_set_peak_bytes=$sampledPeak;memory_samples=$memorySamples;memory_status=if ($memorySamples) {"sampled"} else {"missing"};poll_interval_ms=20;memory_scope="Whole benchmark process; OS working set, not compiler cumulative logical storage; polling can miss short peaks"})
            if ($record.root -and (Test-Path -LiteralPath $record.root)) {
                $sources = [ordered]@{}
                Get-ChildItem -LiteralPath $record.root -Recurse -File -Filter "*.wzi" | ForEach-Object { $sources[$_.FullName.Substring($record.root.Length).TrimStart('\', '/').Replace('\', '/')] = (Get-FileHash -LiteralPath $_.FullName -Algorithm SHA256).Hash.ToLowerInvariant() }
                $record | Add-Member -NotePropertyName generated_source_sha256 -NotePropertyValue $sources
            }
            if ($shape -eq "regular" -and $size -eq 100000) { $record | Add-Member -NotePropertyName tier_A -NotePropertyValue (Thresholds $record "A") }
            if ($shape -eq "regular" -and $size -eq 1000000) { $record | Add-Member -NotePropertyName tier_B -NotePropertyValue (Thresholds $record "B") }
            $runs += $record; Write-Host "$label : $($record.status), $($watch.Elapsed.TotalSeconds) s, peak working set $peak bytes"; $process.Dispose()
        }
    }
    $unchanged = (($inputHashes | ConvertTo-Json -Compress) -ceq ((Input-Hashes) | ConvertTo-Json -Compress))
    $gate = [ordered]@{schema=2;commit=$commit;head_after=(Invoke-Native { git rev-parse HEAD }).Trim();tree=if ($tree) {"dirty"} else {"clean"};tree_porcelain_before=$tree;tree_porcelain_after=((Invoke-Native { git status --porcelain }) -join "`n");source_inputs_unchanged=$unchanged;source_sha256=$inputHashes;binary_sha256=$binaryHash;binary=$binary;build_profile="release";build_command=$buildCommand;rustc=(Invoke-Native { rustc --version }).Trim();os=[System.Environment]::OSVersion.VersionString;processors=[System.Environment]::ProcessorCount;recorded=(Get-Date).ToUniversalTime().ToString("yyyy-MM-ddTHH:mm:ssZ");artifacts=$recordDir;quiet_host="Not established by runner; coordinator retains host conditions";runs=$runs}
    $json = $gate | ConvertTo-Json -Depth 32
    if ($Out) { [System.IO.File]::WriteAllText([System.IO.Path]::GetFullPath($Out), $json + "`n", $utf8) } else { $json }
    if (-not $unchanged -or $gate.head_after -ne $commit) { throw "compiler source changed during measurement; retained run is unqualified" }
} finally { Pop-Location }
