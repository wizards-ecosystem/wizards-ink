param(
    [int[]]$Lines = @(10000, 100000, 1000000),
    [string]$Out = ""
)

$ErrorActionPreference = "Stop"
$root = (Resolve-Path (Join-Path $PSScriptRoot "../..")).Path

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

Push-Location $root
try {
    Invoke-Native { cargo build --release --locked -p wizc --example scale_bench } | Out-Null
    if ($script:NativeExit -ne 0) { throw "the scale benchmark did not build" }
    $binary = Join-Path $root "target/release/examples/scale_bench.exe"
    $commit = (Invoke-Native { git rev-parse HEAD }).Trim()
    $tree = (Invoke-Native { git status --porcelain }) -join "`n"
    $rustc = (Invoke-Native { rustc --version }).Trim()
    $runs = @()
    foreach ($size in $Lines) {
        $started = Get-Date
        $line = Invoke-Native { & $binary $size }
        if ($script:NativeExit -ne 0) { throw "the scale benchmark failed at $size lines" }
        $record = $line | ConvertFrom-Json
        $record | Add-Member -NotePropertyName wall_seconds -NotePropertyValue ((Get-Date) - $started).TotalSeconds
        $runs += $record
        Write-Host ("{0,9} lines: cold {1:N3} s, warm no-op {2:N3} s" -f $record.lines, ($record.cold_open_ns / 1e9), ($record.warm_noop_edit_ns / 1e9))
    }
    $gate = [ordered]@{
        commit = $commit
        tree = if ($tree) { "dirty" } else { "clean" }
        rustc = $rustc
        os = [System.Environment]::OSVersion.VersionString
        processors = [System.Environment]::ProcessorCount
        recorded = (Get-Date).ToUniversalTime().ToString("yyyy-MM-ddTHH:mm:ssZ")
        runs = $runs
    }
    $json = $gate | ConvertTo-Json -Depth 8
    if ($Out) {
        [System.IO.File]::WriteAllText($Out, $json + "`n", (New-Object System.Text.UTF8Encoding $false))
    } else {
        $json
    }
} finally {
    Pop-Location
}
