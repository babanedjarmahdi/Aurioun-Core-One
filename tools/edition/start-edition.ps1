# Start a built edition with its network gateway (copied into dist\editions\<name>\start.ps1).
#
#   powershell -ExecutionPolicy Bypass -File start.ps1            # in a window, logs on screen
#   powershell -ExecutionPolicy Bypass -File start.ps1 -Background # no window, logs to data\logs
#
# 1. `aurioun.exe serve` on 127.0.0.1 (the port in config\aurioun.json, 7312 for TerraFlow);
# 2. `node gateway.mjs` on 127.0.0.1:7400 in front of it, with the token in data\gateway-token.
#    The first run creates that token. Give it to the caller (the CRM's ACO_TOKEN) through
#    its secret settings, never in a chat or a repository.
#
# A tunnel (Tailscale Funnel: `tailscale funnel --bg 7400`) exposes 127.0.0.1:7400, never 7312.
# If the edition is already running (its ports are taken), this script exits without
# starting a second copy. When the gateway stops, the core is stopped too.
param([int]$GatewayPort = 7400, [switch]$Background)
$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot

$cfg = Get-Content -Raw (Join-Path $PSScriptRoot 'config\aurioun.json') | ConvertFrom-Json
$corePort = [int]$cfg.api_port

function Test-PortInUse([int]$port) {
  return [bool](Get-NetTCPConnection -LocalAddress 127.0.0.1 -LocalPort $port -State Listen -ErrorAction SilentlyContinue)
}
if ((Test-PortInUse $corePort) -or (Test-PortInUse $GatewayPort)) {
  Write-Host "The edition is already running (port $corePort or $GatewayPort is in use); nothing started."
  exit 0
}

$logs = Join-Path $PSScriptRoot 'data\logs'
New-Item -ItemType Directory -Force -Path $logs | Out-Null

$tokenFile = Join-Path $PSScriptRoot 'data\gateway-token'
if (-not (Test-Path $tokenFile)) {
  node gateway.mjs --new-token $tokenFile | Out-Null
  Write-Host "Created a gateway token in $tokenFile"
}

$coreArgs = @{ FilePath = (Join-Path $PSScriptRoot 'aurioun.exe'); ArgumentList = 'serve'; PassThru = $true }
if ($Background) {
  $coreArgs['WindowStyle'] = 'Hidden'
  $coreArgs['RedirectStandardOutput'] = Join-Path $logs 'core.out.log'
  $coreArgs['RedirectStandardError'] = Join-Path $logs 'core.err.log'
} else {
  $coreArgs['NoNewWindow'] = $true
}
$core = Start-Process @coreArgs
try {
  Start-Sleep -Seconds 2
  $env:ACO_GATEWAY_TOKEN_FILE = $tokenFile
  $env:ACO_GATEWAY_PORT = "$GatewayPort"
  $env:ACO_GATEWAY_MANIFEST = Join-Path $PSScriptRoot 'edition.json'
  $env:ACO_UPSTREAM = "http://127.0.0.1:$corePort"
  if ($Background) {
    # One line per request, without bodies; appended across restarts. cmd does the
    # redirection so the file stays UTF-8 (Windows PowerShell 5.1 would write UTF-16).
    cmd /c "node gateway.mjs >> `"$(Join-Path $logs 'gateway.log')`" 2>&1"
  } else {
    node gateway.mjs
  }
} finally {
  if (-not $core.HasExited) { Stop-Process -Id $core.Id -Force }
}
