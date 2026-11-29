# Assemble a dedicated edition of Aurioun Core One from editions/<name>/edition.json.
#
#   powershell -ExecutionPolicy Bypass -File tools/edition/build-edition.ps1 -Edition terraflow
#   powershell -ExecutionPolicy Bypass -File tools/edition/build-edition.ps1 -Edition terraflow -Zip
#   powershell -ExecutionPolicy Bypass -File tools/edition/build-edition.ps1 -Edition terraflow -OutDir "$env:TEMP\aco-tf-stage" -Zip
#
# An edition is not a fork: it is the same Core and the same Experts, filtered by the
# manifest. Run `build.ps1` first (so target\release and experts\*\*\bin are current), then
# this script. Every ACO update reaches the edition on its next build; the manifest decides
# which Experts (and which versions: "active" follows ACO, "x.y.z" pins) are in it.
#
# Output: dist\editions\<name>\ (or -OutDir) — a self-contained root (spec\PROTOCOL.md marks it), run with
#   dist\editions\<name>\aurioun.exe serve
param(
  [Parameter(Mandatory = $true)][string]$Edition,
  [string]$OutDir = "",
  [switch]$Zip
)
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path
Set-Location $root

$manifestPath = "editions\$Edition\edition.json"
if (-not (Test-Path $manifestPath)) { throw "No edition manifest at $manifestPath" }
$manifest = Get-Content -Raw -Encoding UTF8 $manifestPath | ConvertFrom-Json

$exe = 'target\release\aurioun.exe'
if (-not (Test-Path $exe)) { throw "Missing ${exe}: run build.ps1 first" }

$out = if ($OutDir) { $OutDir } else { Join-Path $root "dist\editions\$Edition" }
if (-not [IO.Path]::IsPathRooted($out)) { $out = Join-Path $root $out }
# The edition's data (its gateway token, memory, feedback, logs) belongs to the running
# installation, not to the build: keep it across rebuilds, or a rebuild would issue a new
# token and lock out every caller configured with the old one.
$keptData = $null
if (Test-Path "$out\data") {
  $keptData = Join-Path ([IO.Path]::GetTempPath()) ("aurioun-$Edition-data-" + [Guid]::NewGuid().ToString('N'))
  Move-Item "$out\data" $keptData
}
if (Test-Path $out) { Remove-Item -Recurse -Force $out }
New-Item -ItemType Directory -Force -Path "$out\experts", "$out\config" | Out-Null
if ($keptData) { Move-Item $keptData "$out\data" } else { New-Item -ItemType Directory -Force -Path "$out\data" | Out-Null }

Copy-Item $exe "$out\aurioun.exe"
Copy-Item -Recurse spec "$out\spec"
Copy-Item config\models.json "$out\config\models.json"

# Experts: copy only the selected version of each, and mark it active.
$stampExperts = [ordered]@{}
foreach ($p in $manifest.experts.PSObject.Properties) {
  $id = $p.Name
  $want = [string]$p.Value
  $dir = "experts\$id"
  if (-not (Test-Path $dir)) { throw "Expert '$id' is not installed in ACO" }
  if ($want -eq 'active') {
    $version = (Get-Content -Raw "$dir\ACTIVE").Trim()
  } else {
    $version = $want
  }
  $src = "$dir\$version"
  if (-not (Test-Path "$src\component.json")) { throw "Expert '$id' has no version $version" }
  $entry = (Get-Content -Raw -Encoding UTF8 "$src\component.json" | ConvertFrom-Json).entrypoint.command
  if ($entry -like 'bin/*' -and -not (Test-Path ("$src\" + $entry.Replace('/', '\') + '.exe'))) {
    throw "Expert '$id' $version has no built binary ($entry): run build.ps1 first"
  }
  New-Item -ItemType Directory -Force -Path "$out\experts\$id" | Out-Null
  Copy-Item -Recurse $src "$out\experts\$id\$version"
  [IO.File]::WriteAllText((Join-Path $out "experts\$id\ACTIVE"), $version)
  $stampExperts[$id] = $version
}

# Configuration: the edition's overlay is the whole config (the Core rejects unknown keys
# and gives every missing key a default). Ensure config.edition matches $manifest.edition.
if (-not $manifest.config.PSObject.Properties['edition']) {
  $manifest.config | Add-Member -NotePropertyName edition -NotePropertyValue $manifest.edition
}
if ($stampExperts.Contains('llm-local') -and $manifest.config.permissions.net -and (-not $manifest.config.permissions.net.enabled)) {
  Write-Host "Note: '$Edition' includes 'llm-local' with net.enabled=false; place downloaded GGUF models in $out\data\models\ for offline local LLM operation."
}
$cfgJson = $manifest.config | ConvertTo-Json -Depth 20
[IO.File]::WriteAllText((Join-Path $out "config\aurioun.json"), $cfgJson, (New-Object Text.UTF8Encoding $false))

# Stamp: which ACO commit and which Expert versions this build was made from.
$commit = (git rev-parse --short HEAD 2>$null)
$dirty = [bool](git status --porcelain 2>$null)
$stamp = [ordered]@{
  edition    = $manifest.edition
  title      = $manifest.title
  aco_commit = $commit
  aco_dirty  = $dirty
  built_at   = (Get-Date).ToUniversalTime().ToString('o')
  experts    = $stampExperts
}
if ($manifest.gateway) { $stamp['gateway'] = $manifest.gateway }
[IO.File]::WriteAllText((Join-Path $out "edition.json"), ($stamp | ConvertTo-Json -Depth 5), (New-Object Text.UTF8Encoding $false))

# Network access: the token gateway and a start script (tools/edition/gateway.mjs).
if ($manifest.gateway) {
  Copy-Item tools\edition\gateway.mjs "$out\gateway.mjs"
  Copy-Item tools\edition\start-edition.ps1 "$out\start.ps1"
}

Write-Host ("Edition '{0}' built in {1} from ACO {2}{3}: {4}" -f $Edition, $out, $commit, $(if ($dirty) { ' (uncommitted changes)' } else { '' }), (($stampExperts.GetEnumerator() | ForEach-Object { "$($_.Key) $($_.Value)" }) -join ', '))

if ($Zip) {
  $distDir = Join-Path $root 'dist'
  New-Item -ItemType Directory -Force -Path $distDir | Out-Null
  $zipPath = Join-Path $distDir "aurioun-$Edition.zip"
  if (Test-Path $zipPath) { Remove-Item -Force $zipPath }
  # Stage a clean copy without the runtime data/ directory (data/gateway-token, data/logs/,
  # memory, feedback, runtime state) so the redistributable archive never leaks local secrets
  # while keeping the unpacked local edition directory ($out\data) intact.
  $zipStageParent = Join-Path ([IO.Path]::GetTempPath()) ("aurioun-$Edition-zip-" + [Guid]::NewGuid().ToString('N'))
  $zipStage = Join-Path $zipStageParent $Edition
  try {
    New-Item -ItemType Directory -Force -Path $zipStage | Out-Null
    Get-ChildItem -LiteralPath $out -Force | Where-Object { $_.Name -ne 'data' } | ForEach-Object {
      Copy-Item -LiteralPath $_.FullName -Destination (Join-Path $zipStage $_.Name) -Recurse -Force
    }
    Write-Host "Packaging $zipPath (excluding runtime data/: gateway-token, logs/, and runtime state)"
    Compress-Archive -Path $zipStage -DestinationPath $zipPath
    Write-Host ("Packaged {0} ({1:N1} MB)" -f $zipPath, ((Get-Item $zipPath).Length / 1MB))
  } finally {
    if (Test-Path $zipStageParent) { Remove-Item -Recurse -Force $zipStageParent }
  }
}
