param(
    [ValidateRange(1, 99)]
    [int]$Samples = 3,
    [string]$GoExe = "",
    [string]$Out = "",
    [switch]$RequireGate
)

$ErrorActionPreference = "Stop"
$root = (Resolve-Path (Join-Path $PSScriptRoot "../..")).Path
if (-not $GoExe) {
    $found = Get-Command go -ErrorAction SilentlyContinue
    if (-not $found) {
        throw "Go is required; pass -GoExe or put go on PATH"
    }
    $GoExe = $found.Source
}

Push-Location $root
try {
    cargo build --release -p wizc --example memory_bench
    if ($LASTEXITCODE -ne 0) {
        throw "Wizzy benchmark runner did not build"
    }
    $target = Join-Path $root "target/memory-bench"
    New-Item -ItemType Directory -Path $target -Force | Out-Null
    $goRunner = Join-Path $target "go-reference.exe"
    & $GoExe build -trimpath "-ldflags=-s -w" -o $goRunner (Join-Path $PSScriptRoot "reference.go")
    if ($LASTEXITCODE -ne 0) {
        throw "Go reference runner did not build"
    }
    $wizzyRunner = Join-Path $root "target/release/examples/memory_bench.exe"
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
            $wizzy = (& $wizzyRunner $source | ConvertFrom-Json)
            if ($LASTEXITCODE -ne 0) {
                throw "Wizzy failed $case sample $sample"
            }
            $go = (& $goRunner $case | ConvertFrom-Json)
            if ($LASTEXITCODE -ne 0) {
                throw "Go failed $case sample $sample"
            }
            if ($wizzy.output -ne $go.output) {
                throw "$case disagreed: Wizzy '$($wizzy.output)' vs Go '$($go.output)'"
            }
            $measurements += [pscustomobject]@{
                case = $case
                sample = $sample
                wizzy_ns = [decimal]$wizzy.elapsed_ns
                go_ns = [decimal]$go.elapsed_ns
                counters = $wizzy.counters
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
        $wizzy = Get-Median @($caseSamples | ForEach-Object wizzy_ns)
        $go = Get-Median @($caseSamples | ForEach-Object go_ns)
        [pscustomobject]@{
            case = $case
            wizzy_median_ns = $wizzy
            go_median_ns = $go
            ratio = [Math]::Round([double]($wizzy / $go), 3)
            gate_1_5x = $wizzy -le 1.5 * $go
            counters = $caseSamples[-1].counters
        }
    }
    $cpu = Get-CimInstance Win32_Processor | Select-Object -First 1 -ExpandProperty Name
    $report = [pscustomobject]@{
        schema = 1
        measured_at_utc = [DateTime]::UtcNow.ToString("o")
        os = [System.Runtime.InteropServices.RuntimeInformation]::OSDescription
        architecture = [System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture.ToString()
        cpu = $cpu.Trim()
        rust = (rustc -V)
        go = (& $GoExe version)
        samples = $Samples
        results = @($results)
        gate_held = -not ($results | Where-Object { -not $_.gate_1_5x })
    }
    $json = $report | ConvertTo-Json -Depth 8
    if ($Out) {
        $destination = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Out)
        $json | Set-Content -Encoding utf8 -LiteralPath $destination
    }
    $json
    if ($RequireGate -and -not $report.gate_held) {
        exit 1
    }
}
finally {
    Pop-Location
}
