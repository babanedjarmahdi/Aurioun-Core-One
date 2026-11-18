# Reproducible benchmark run for one machine (Machine A: i5 6th gen HQ, Machine B: i3 2nd gen).
#
#   powershell -ExecutionPolicy Bypass -File benchmarks\run-on-this-machine.ps1 -Label machine-a
#   powershell -ExecutionPolicy Bypass -File benchmarks\run-on-this-machine.ps1 -Label machine-b -Quick
#
# Prerequisites on the laptop (no Rust, no compiler, no GPU needed):
#   - this folder, built on another machine with `build.ps1 -Package` (it ships aurioun.exe
#     and the native Experts' binaries)
#   - Windows 10 or 11 (the Rust toolchain used here does not support Windows 7/8)
#   - no Node: the active rule Expert (listing-rules 2.0.0) is native
#   - Python 3.10+ on PATH (benchmark scripts use only the standard library)
#   - optional, -IncludePython: pip access to install numpy/scipy/scikit-learn/onnxruntime
#     for the Python classifier 1.0.0 comparison
# Results land in benchmarks\results\<Label>\ as JSON. Copy that folder back.
param([Parameter(Mandatory = $true)][string]$Label, [switch]$Quick, [switch]$IncludePython)
$ErrorActionPreference = 'Stop'
$root = Resolve-Path (Join-Path $PSScriptRoot '..')
Set-Location $root
$out = "benchmarks\results\$Label"
New-Item -ItemType Directory -Force -Path $out | Out-Null
$aurioun = Join-Path $root 'target\release\aurioun.exe'
$env:PYTHONUTF8 = '1'

Write-Host '1/6 hardware: OS view and CPUID view of instruction sets'
powershell -NoProfile -ExecutionPolicy Bypass -File tools\probe\cpu-probe.ps1 -Label $Label | Out-Null
& $aurioun hardware | Out-File -Encoding utf8 "$out\cpuid.json"

Write-Host '2/6 component health'
& $aurioun diagnose | Out-File -Encoding utf8 "$out\diagnose.json"

Write-Host '3/6 per-Expert conformance + latency + memory'
python tools\conformance\acp_check.py experts\listing-rules\2.0.0 --out "$out\listing-rules-2.0.0.json"
# The two SIMD Experts at each kernel level (AVX2 is absent on the i3 2nd gen: 'auto' then
# picks AVX; forcing a level the CPU lacks falls back to the best one it has).
foreach ($e in @(@('listing-classifier', '2.1.0'), @('text-encoder', '1.1.0'))) {
  foreach ($k in @('auto', 'avx', 'baseline')) {
    $args_ = @('tools\conformance\acp_check.py', "experts\$($e[0])\$($e[1])", '--out', "$out\$($e[0])-$($e[1])-$k.json")
    if ($k -ne 'auto') { $args_ += @('--env', "AURIOUN_KERNELS=$k") }
    if ($Quick) { $args_ += @('--iterations', '50') }
    python @args_
  }
}

if ($IncludePython) {
  Write-Host '4/6 Python classifier 1.0.0 (comparison)'
  if (-not (Test-Path .venv-experts)) { python -m venv .venv-experts }
  $py = Join-Path $root '.venv-experts\Scripts\python.exe'
  & $py -m pip install --quiet numpy scipy scikit-learn joblib onnxruntime
  & $py tools\conformance\acp_check.py experts\listing-classifier\1.0.0 --python $py --out "$out\listing-classifier-python-int8.json"
  & $py tools\profile\profile_classifier.py experts\listing-classifier\1.0.0 | Out-File -Encoding utf8 "$out\classifier-profile.json"
} else {
  Write-Host '4/6 Python classifier comparison skipped (use -IncludePython)'
}

Write-Host '5/6 whole system (startup, idle, latency, concurrency, crash, soak, memory pressure)'
$sys = @('tools\bench\system_bench.py', '--label', $Label)
if ($Quick) { $sys += '--quick' }
python @sys

Write-Host '6/6 done'
Write-Host "Results: $out"
