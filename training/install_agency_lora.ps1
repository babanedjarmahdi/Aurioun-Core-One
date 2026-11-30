# Install a trained agency LoRA into the Core and the TerraFlow edition.
#
#   powershell -ExecutionPolicy Bypass -File training\install_agency_lora.ps1 `
#       -AdapterDir D:\aurioun-train\out\terraflow-agency-v3 -Name v3
#
# 1. converts the PEFT adapter to GGUF with llama.cpp's convert_lora_to_gguf.py;
# 2. writes it to models-src\terraflow-agency-<Name>-granite-1b-a400m.gguf;
# 3. points the `terraflow-agency` adapter at it in config\models.json and data\models\active.json,
#    and in the TerraFlow edition's copies;
# 4. leaves the previous adapter file on disk for rollback (the id stays `terraflow-agency`).
param(
  [Parameter(Mandatory = $true)][string]$AdapterDir,
  [string]$Name = "v3",
  [string]$Python = "D:\aurioun-train\venv\Scripts\python.exe",
  [string]$Converter = "D:\aurioun-train\llama.cpp-src\convert_lora_to_gguf.py",
  [string]$Base = "D:\aurioun-train\hf\granite-3.1-1b-a400m-instruct"
)
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$file = "terraflow-agency-$Name-granite-1b-a400m.gguf"
$out = Join-Path $root "models-src\$file"

if (-not (Test-Path (Join-Path $AdapterDir "adapter_model.safetensors"))) {
  throw "no adapter_model.safetensors in $AdapterDir"
}

& $Python $Converter $AdapterDir --base $Base --outfile $out --outtype f16
if (-not (Test-Path $out)) { throw "conversion produced no file at $out" }
Write-Host ("adapter: {0} ({1:N1} MB)" -f $out, ((Get-Item $out).Length / 1MB))

$description = "LoRA $Name (attention q/k/v/o, rank 16), trained 2026-11-29 on 487 agency Google Earth placemarks + 300 hand-labelled RE-Gold records: the full agency schema (deeds with their areas, total area, asking / bargain (atolo -> offered price) / estimated (qomolo -> valuation) prices, exchange with top-up, utilities). Previous adapter kept in models-src/ for rollback."

function Set-Adapter($path) {
  if (-not (Test-Path $path)) { Write-Host "skip (missing): $path"; return }
  $j = Get-Content -Raw $path | ConvertFrom-Json
  # data/models/active.json keeps adapters at the top level; config/models.json keeps them on
  # the model entry (`models[].adapters`). One id, `terraflow-agency`, in both shapes.
  if ($null -ne $j.adapters) {
    $a = $j.adapters | Where-Object { $_.id -eq "terraflow-agency" } | Select-Object -First 1
    if ($null -eq $a) {
      $j.adapters = @([pscustomobject]@{ id = "terraflow-agency"; description = $description; path = $out })
    } else {
      $a.path = $out
      $a.description = $description
      if ($null -ne $a.file) { $a.file.name = $file; $a.file.path = "models-src/$file" }
    }
  } elseif ($null -ne $j.models) {
    $m = $j.models | Where-Object { $_.id -eq "granite-3.1-1b-a400m" } | Select-Object -First 1
    if ($null -eq $m) { Write-Host "skip (no granite model): $path"; return }
    $a = $m.adapters | Where-Object { $_.id -eq "terraflow-agency" } | Select-Object -First 1
    if ($null -eq $a) {
      $m | Add-Member -NotePropertyName adapters -NotePropertyValue @(
        [pscustomobject]@{ id = "terraflow-agency"; description = $description; file = [pscustomobject]@{ name = $file; path = "models-src/$file" } }
      ) -Force
    } else {
      $a.description = $description
      if ($null -ne $a.file) { $a.file.name = $file; $a.file.path = "models-src/$file" }
    }
  } else {
    Write-Host "skip (unknown shape): $path"; return
  }
  # UTF-8 without BOM: serde_json rejects a BOM, and a rejected active.json hides the adapter.
  [System.IO.File]::WriteAllText($path, ($j | ConvertTo-Json -Depth 20),
    (New-Object System.Text.UTF8Encoding($false)))
  Write-Host "updated: $path"
}

Set-Adapter (Join-Path $root "data\models\active.json")
Set-Adapter (Join-Path $root "config\models.json")
Set-Adapter (Join-Path $root "dist\editions\terraflow\data\models\active.json")
Set-Adapter (Join-Path $root "dist\editions\terraflow\config\models.json")
Write-Host "done. Restart the edition, then: python training\acceptance_listing_read.py --url http://127.0.0.1:7312"
