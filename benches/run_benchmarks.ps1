# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# PowerShell 5.1 / pwsh 7+ differential benchmark runner comparing release-optimized `rook`
# (-O2 / -O3) on Windows MSVC against official GNU R 4.x (`compiler::cmpfile` / `loadcmp`)
# and surgically updating ONLY the marker-delimited table in `BENCHMARKS.md`.
#
# Usage:
#   .\benches\run_benchmarks.ps1 [--warmup <N>] [--runs <N>] [--filter <substr>]

$ErrorActionPreference = 'Stop'

$ScriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$RepoRoot = (Resolve-Path (Join-Path $ScriptDir '..')).Path
Set-Location $RepoRoot

$RscriptCmd = Get-Command Rscript.exe -ErrorAction SilentlyContinue
if (-not $RscriptCmd) {
    $ProgramFilesR = Join-Path $env:ProgramFiles 'R'
    if (Test-Path $ProgramFilesR) {
        $Candidate = Get-ChildItem -Path $ProgramFilesR -Filter 'Rscript.exe' -Recurse -ErrorAction SilentlyContinue |
            Sort-Object FullName -Descending |
            Select-Object -First 1
        if ($Candidate) {
            $RscriptBin = $Candidate.FullName
        }
    }
} else {
    $RscriptBin = $RscriptCmd.Source
}

if (-not $RscriptBin) {
    Write-Error "error: 'Rscript.exe' (official GNU R 4.x) is required on PATH or under '$env:ProgramFiles\R'."
    exit 1
}

$HyperfineCmd = Get-Command hyperfine -ErrorAction SilentlyContinue
if (-not $HyperfineCmd) {
    Write-Error "error: 'hyperfine' is required on PATH (e.g. 'cargo install hyperfine' or 'winget install sharkdp.hyperfine')."
    exit 1
}

$TargetDir = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $RepoRoot 'target' }
$env:CARGO_TARGET_DIR = $TargetDir

Write-Host "==> Building release-optimized rook and rook-bench (MSVC ThinLTO)..."
& cargo build --release --locked -p rook-driver -p rook-bench
if ($LASTEXITCODE -ne 0) {
    exit $LASTEXITCODE
}

$RookBenchExe = Join-Path $TargetDir 'release\rook-bench.exe'
$RookExe = Join-Path $TargetDir 'release\rook.exe'
$SuiteDir = Join-Path $RepoRoot 'benches'
$MarkdownOut = Join-Path $RepoRoot 'BENCHMARKS.md'
$WorkDir = Join-Path $TargetDir 'benchmarks-work'

Write-Host "==> Running differential benchmark suite against official GNU R and updating BENCHMARKS.md..."
& $RookBenchExe compare `
    --rook-bin $RookExe `
    --rscript-bin $RscriptBin `
    --suite-dir $SuiteDir `
    --markdown-out $MarkdownOut `
    --work-dir $WorkDir `
    @args
exit $LASTEXITCODE
