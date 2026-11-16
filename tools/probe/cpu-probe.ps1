# Aurioun Core One - hardware probe. Works on a stock Windows 10/11 install (PowerShell 5.1),
# installs nothing, and writes a JSON report next to the benchmark results.
#
#   powershell -ExecutionPolicy Bypass -File tools\probe\cpu-probe.ps1 -Label machine-a
#
# Instruction-set flags come from the Windows API IsProcessorFeaturePresent, not from the
# CPU model name, so they describe what this machine can actually execute.
param([string]$Label = $env:COMPUTERNAME)

Add-Type -Namespace Aurioun -Name Cpu -MemberDefinition @'
[System.Runtime.InteropServices.DllImport("kernel32.dll")]
public static extern bool IsProcessorFeaturePresent(uint feature);
'@

$features = [ordered]@{
  'sse2'    = 10
  'sse3'    = 13
  'ssse3'   = 36
  'sse4.1'  = 37
  'sse4.2'  = 38
  'avx'     = 39
  'avx2'    = 40
  'avx512f' = 41
}
$flags = [ordered]@{}
foreach ($k in $features.Keys) { $flags[$k] = [Aurioun.Cpu]::IsProcessorFeaturePresent([uint32]$features[$k]) }

$cpu = Get-CimInstance Win32_Processor | Select-Object -First 1
$os  = Get-CimInstance Win32_OperatingSystem
$report = [ordered]@{
  label              = $Label
  when_utc           = (Get-Date).ToUniversalTime().ToString('s') + 'Z'
  cpu_name           = $cpu.Name.Trim()
  physical_cores     = $cpu.NumberOfCores
  logical_processors = $cpu.NumberOfLogicalProcessors
  max_clock_mhz      = $cpu.MaxClockSpeed
  ram_total_mb       = [math]::Round($os.TotalVisibleMemorySize / 1024)
  ram_free_mb        = [math]::Round($os.FreePhysicalMemory / 1024)
  os                 = $os.Caption + ' ' + $os.Version
  cpu_features       = $flags
}

$dir = Join-Path $PSScriptRoot "..\..\benchmarks\results\$Label"
New-Item -ItemType Directory -Force -Path $dir | Out-Null
$json = $report | ConvertTo-Json -Depth 4
[System.IO.File]::WriteAllText((Join-Path $dir 'hardware.json'), $json, (New-Object System.Text.UTF8Encoding($false)))
$json
