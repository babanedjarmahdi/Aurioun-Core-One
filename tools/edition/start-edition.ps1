# Start a built edition with its network gateway (copied into dist\editions\<name>\start.ps1).
#
#   powershell -ExecutionPolicy Bypass -File start.ps1
#
# 1. `aurioun.exe serve` on 127.0.0.1 (the port in config\aurioun.json, 7312 for TerraFlow);
# 2. `node gateway.mjs` on 127.0.0.1:7400 in front of it, with the token in data\gateway-token.
#    The first run creates that token. Give it to the caller (the CRM's ACO_TOKEN) through
#    its secret settings, never in a chat or a repository.
#
# A tunnel or reverse proxy then exposes 127.0.0.1:7400 (never 7312) to the caller.
# Stop with Ctrl+C: both processes end.
param([int]$GatewayPort = 7400)
$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot

$tokenFile = Join-Path $PSScriptRoot 'data\gateway-token'
if (-not (Test-Path $tokenFile)) {
  New-Item -ItemType Directory -Force -Path (Split-Path $tokenFile) | Out-Null
  node gateway.mjs --new-token $tokenFile | Out-Null
  Write-Host "Created a gateway token in $tokenFile"
}

$core = Start-Process -FilePath (Join-Path $PSScriptRoot 'aurioun.exe') -ArgumentList 'serve' -PassThru -NoNewWindow
try {
  Start-Sleep -Seconds 2
  $env:ACO_GATEWAY_TOKEN_FILE = $tokenFile
  $env:ACO_GATEWAY_PORT = "$GatewayPort"
  $env:ACO_GATEWAY_MANIFEST = Join-Path $PSScriptRoot 'edition.json'
  $cfg = Get-Content -Raw (Join-Path $PSScriptRoot 'config\aurioun.json') | ConvertFrom-Json
  $env:ACO_UPSTREAM = "http://127.0.0.1:$($cfg.api_port)"
  node gateway.mjs
} finally {
  if (-not $core.HasExited) { Stop-Process -Id $core.Id -Force }
}
