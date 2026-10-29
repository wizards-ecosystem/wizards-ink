param(
    [ValidateRange(1, 99)]
    [int]$Samples = 3,
    [string]$GoExe = "",
    [string]$PrebuiltGoRunner = "",
    [string]$PrebuiltGoSha256 = "",
    [string]$PrebuiltGoVersion = "",
    [string]$Out = "",
    [switch]$RequireGate
)

$ErrorActionPreference = "Stop"
$root = (Resolve-Path (Join-Path $PSScriptRoot "../..")).Path

function Get-Sha256([string]$Path) {
    (Get-FileHash -Algorithm SHA256 -LiteralPath $Path).Hash.ToLowerInvariant()
}

# Runs a native command for its standard output, leaving its exit code in
# `$script:NativeExit`. Callers check that code: a tool writing to stderr is
# not the same as a tool failing, and Windows PowerShell cannot tell them
# apart on its own.
function Invoke-Native([scriptblock]$Command) {
    $prior = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    try {
        $output = & $Command
        $script:NativeExit = $LASTEXITCODE
        $output
    } finally {
        $ErrorActionPreference = $prior
    }
}

if ($RequireGate -and -not $Out) {
    throw "-RequireGate requires -Out so the raw gate record is retained"
}
if ($PrebuiltGoRunner) {
    if ($GoExe) {
        throw "pass either -GoExe or -PrebuiltGoRunner, not both"
    }
    if (-not $PrebuiltGoSha256 -or -not $PrebuiltGoVersion) {
        throw "-PrebuiltGoRunner requires -PrebuiltGoSha256 and -PrebuiltGoVersion"
    }
    if ($PrebuiltGoSha256 -notmatch "^[0-9a-fA-F]{64}$") {
        throw "-PrebuiltGoSha256 must be a 64-digit SHA-256 hash"
    }
    $PrebuiltGoRunner = (Resolve-Path -LiteralPath $PrebuiltGoRunner).Path
    $actualHash = Get-Sha256 $PrebuiltGoRunner
    if ($actualHash -ne $PrebuiltGoSha256.ToLowerInvariant()) {
        throw "prebuilt Go runner hash is $actualHash, not $($PrebuiltGoSha256.ToLowerInvariant())"
    }
} elseif ($PrebuiltGoSha256 -or $PrebuiltGoVersion) {
    throw "-PrebuiltGoSha256 and -PrebuiltGoVersion require -PrebuiltGoRunner"
} else {
    $found = if ($GoExe) {
        Get-Command $GoExe -ErrorAction SilentlyContinue
    } else {
        Get-Command go -ErrorAction SilentlyContinue
    }
    if (-not $found) {
        throw "Go is required; put it on PATH, pass -GoExe, or identify a prebuilt runner"
    }
    $GoExe = $found.Source
}

Push-Location $root
try {
    $repositoryCommit = (Invoke-Native { git rev-parse --verify HEAD } | Out-String).Trim()
    if ($script:NativeExit -ne 0 -or $repositoryCommit -notmatch "^[0-9a-f]{40}$") {
        throw "Git did not report the source commit"
    }
    $repositoryTree = (Invoke-Native { git rev-parse "HEAD^{tree}" } | Out-String).Trim()
    if ($script:NativeExit -ne 0 -or $repositoryTree -notmatch "^[0-9a-f]{40}$") {
        throw "Git did not report the source tree"
    }
    $repositoryChanges = @(Invoke-Native { git status --porcelain=v1 --untracked-files=all })
    if ($script:NativeExit -ne 0) {
        throw "Git did not report the source status"
    }
    if ($RequireGate -and $repositoryChanges.Count -ne 0) {
        throw "-RequireGate requires a clean source checkout"
    }

    $cpu = if ($IsWindows) {
        Get-CimInstance Win32_Processor | Select-Object -First 1 -ExpandProperty Name
    } elseif ($IsLinux) {
        $model = Select-String -Path /proc/cpuinfo -Pattern '^model name\s*:\s*(.+)$' |
            Select-Object -First 1
        if (-not $model) {
            throw "/proc/cpuinfo has no model name line, so the processor name is unknown"
        }
        $model.Matches[0].Groups[1].Value
    } else {
        throw "the processor name is read only on Windows and Linux"
    }

    # Windows PowerShell turns anything a native command writes to stderr into
    # a terminating error while `Stop` is in force, and cargo reports progress
    # there, so a clean build looked like a failed one. The build is judged by
    # its exit code, which is what the next line reads.
    $buildOutput = Invoke-Native { cargo build --release -p wizc --example memory_bench --message-format json }
    $buildExit = $script:NativeExit
    if ($buildExit -ne 0) {
        throw "Wizzy benchmark runner did not build"
    }
    $wizzyRunner = $buildOutput |
        ForEach-Object { $_ | ConvertFrom-Json } |
        Where-Object {
            $_.reason -eq "compiler-artifact" -and
            $_.target.name -eq "memory_bench" -and
            $_.executable
        } |
        Select-Object -Last 1 -ExpandProperty executable
    if (-not $wizzyRunner -or -not (Test-Path -LiteralPath $wizzyRunner)) {
        throw "Cargo did not report the built Wizzy benchmark executable"
    }
    if ($PrebuiltGoRunner) {
        $goRunner = $PrebuiltGoRunner
        $goVersion = $PrebuiltGoVersion
        $goOrigin = "prebuilt"
        $goCompilerSha256 = $null
    } else {
        $target = Join-Path $root "target/memory-bench"
        New-Item -ItemType Directory -Path $target -Force | Out-Null
        $goRunner = Join-Path $target "go-reference.exe"
        $goSource = Join-Path $PSScriptRoot "reference.go"
        Invoke-Native { & $GoExe build -trimpath "-ldflags=-s -w" -o $goRunner $goSource } | Out-Null
        if ($script:NativeExit -ne 0) {
            throw "Go reference runner did not build"
        }
        $goVersion = (Invoke-Native { & $GoExe version } | Out-String).Trim()
        if ($script:NativeExit -ne 0) {
            throw "Go compiler did not report its version"
        }
        $goOrigin = "built"
        $goCompilerSha256 = Get-Sha256 $GoExe
    }
    $goRunnerSha256 = Get-Sha256 $goRunner
    $wizzyRunnerSha256 = Get-Sha256 $wizzyRunner
    $cases = @(
        "alloc_churn",
        "cow_unique",
        "cow_shared",
        "green_fanout",
        "deep_drop",
        "frame_reuse",
        "list_map_churn"
    )
    $measurements = @()
    foreach ($case in $cases) {
        $source = Join-Path $PSScriptRoot "$case.wzi"
        foreach ($sample in 1..$Samples) {
            $wizzy = (Invoke-Native { & $wizzyRunner $source } | ConvertFrom-Json)
            if ($script:NativeExit -ne 0) {
                throw "Wizzy failed $case sample $sample"
            }
            $go = (Invoke-Native { & $goRunner $case } | ConvertFrom-Json)
            if ($script:NativeExit -ne 0) {
                throw "Go failed $case sample $sample"
            }
            if ($wizzy.output -ne $go.output) {
                throw "$case disagreed: Wizzy '$($wizzy.output)' vs Go '$($go.output)'"
            }
            $measurements += [pscustomobject]@{
                case = $case
                sample = $sample
                wizzy = $wizzy
                go = $go
            }
        }
    }

    function Get-Median([decimal[]]$Values) {
        $ordered = @($Values | Sort-Object)
        $middle = [int][Math]::Floor($ordered.Count / 2)
        if ($ordered.Count % 2 -eq 1) {
            return $ordered[$middle]
        }
        return ($ordered[$middle - 1] + $ordered[$middle]) / 2
    }

    $results = foreach ($case in $cases) {
        $caseSamples = @($measurements | Where-Object case -eq $case)
        $wizzy = Get-Median @($caseSamples | ForEach-Object { [decimal]$_.wizzy.elapsed_ns })
        $go = Get-Median @($caseSamples | ForEach-Object { [decimal]$_.go.elapsed_ns })
        [pscustomobject]@{
            case = $case
            wizzy_median_ns = $wizzy
            go_median_ns = $go
            ratio = [Math]::Round([double]($wizzy / $go), 3)
            gate_1_5x = $wizzy -le 1.5 * $go
            counters = $caseSamples[-1].wizzy.counters
        }
    }
    $workloads = foreach ($case in $cases) {
        [pscustomobject]@{
            case = $case
            sha256 = Get-Sha256 (Join-Path $PSScriptRoot "$case.wzi")
        }
    }
    $report = [pscustomobject]@{
        schema = 3
        measured_at_utc = [DateTime]::UtcNow.ToString("o")
        repository = [pscustomobject]@{
            commit = $repositoryCommit
            tree = $repositoryTree
            clean = $repositoryChanges.Count -eq 0
        }
        os = [System.Runtime.InteropServices.RuntimeInformation]::OSDescription
        architecture = [System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture.ToString()
        cpu = $cpu.Trim()
        toolchains = [pscustomobject]@{
            rustc = (Invoke-Native { rustc -V })
            cargo = (Invoke-Native { cargo -V })
            go = $goVersion
        }
        artifacts = [pscustomobject]@{
            wizzy_runner = [pscustomobject]@{
                cargo_target = "wizc example memory_bench"
                sha256 = $wizzyRunnerSha256
            }
            go_runner = [pscustomobject]@{
                origin = $goOrigin
                sha256 = $goRunnerSha256
                compiler_sha256 = $goCompilerSha256
            }
        }
        sources = [pscustomobject]@{
            reference_go_sha256 = Get-Sha256 (Join-Path $PSScriptRoot "reference.go")
            run_ps1_sha256 = Get-Sha256 $PSCommandPath
            workloads = @($workloads)
        }
        samples = $Samples
        measurements = @($measurements)
        results = @($results)
        gate_held = -not ($results | Where-Object { -not $_.gate_1_5x })
    }
    $json = ($report | ConvertTo-Json -Depth 12) -replace "`r`n?", "`n"
    if ($Out) {
        $destination = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Out)
        [System.IO.File]::WriteAllText(
            $destination,
            "$json`n",
            [System.Text.UTF8Encoding]::new($false)
        )
    }
    $json
    if ($RequireGate -and -not $report.gate_held) {
        exit 1
    }
}
finally {
    Pop-Location
}
