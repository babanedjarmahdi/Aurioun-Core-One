# Reproducible benchmark run for one machine (use it on Machine A and Machine B).
#
#   powershell -ExecutionPolicy Bypass -File benchmarks\run-on-this-machine.ps1 -Label machine-a
#
# Prerequisites on the machine: Python 3.10+ and Node 18+ on PATH. Nothing else.
# Results land in benchmarks\results\<Label>\ as JSON; commit that folder.
param([Parameter(Mandatory = $true)][string]$Label)
$ErrorActionPreference = 'Stop'
$root = Resolve-Path (Join-Path $PSScriptRoot '..')
Set-Location $root
$out = "benchmarks\results\$Label"

# 1. Hardware and instruction sets, read from the OS (not assumed from the CPU name).
powershell -NoProfile -ExecutionPolicy Bypass -File tools\probe\cpu-probe.ps1 -Label $Label | Out-Null

# 2. Environment for the Python Expert.
if (-not (Test-Path .venv-experts)) { python -m venv .venv-experts }
$py = Join-Path $root '.venv-experts\Scripts\python.exe'
& $py -m pip install --quiet numpy scipy scikit-learn joblib onnxruntime
$env:PYTHONUTF8 = '1'

# 3. Conformance + latency + memory for each Expert and configuration.
& $py tools\conformance\acp_check.py experts\listing-rules\1.0.0 --out "$out\listing-rules.json"
foreach ($cfg in @(@('int8', '1'), @('fp32', '1'), @('int8', '2'))) {
  & $py tools\conformance\acp_check.py experts\listing-classifier\1.0.0 --python $py `
    --env "AURIOUN_PRECISION=$($cfg[0])" --env "AURIOUN_THREADS=$($cfg[1])" `
    --out "$out\listing-classifier-$($cfg[0])-t$($cfg[1]).json"
}
Write-Host "Done. Reports are in $out"
