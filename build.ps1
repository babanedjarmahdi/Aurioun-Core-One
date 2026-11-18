# Build, test and (optionally) package Aurioun Core One.
#
#   powershell -ExecutionPolicy Bypass -File build.ps1            # build + all tests
#   powershell -ExecutionPolicy Bypass -File build.ps1 -Package   # ... + dist\aurioun-core-one.zip
#
# Needs: Rust (rustup, x86_64-pc-windows-gnu or -msvc). Node 18+ is optional: it is only
# used to test the JavaScript rule Expert versions (1.x) kept installed for rollback.
# The binaries target baseline x86-64 (SSE2); AVX/AVX2 code paths are selected at runtime
# from CPUID, so the same build runs on a 2nd-generation Core i3 and on current CPUs.
param([switch]$Package, [switch]$SkipTests)
$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot
$cargo = (Get-Command cargo -ErrorAction SilentlyContinue).Source
if (-not $cargo) { $cargo = Join-Path $env:USERPROFILE '.cargo\bin\cargo.exe' }

& $cargo build --release --workspace
if ($LASTEXITCODE) { throw 'cargo build failed' }

# Install each native Expert binary next to every installed version whose manifest starts
# it from bin\ (listing-classifier, listing-rules, text-encoder).
Get-ChildItem -Path experts -Filter component.json -Recurse -Depth 2 | ForEach-Object {
  $m = Get-Content -Raw -Encoding UTF8 $_.FullName | ConvertFrom-Json
  $cmd = $m.entrypoint.command
  if ($cmd -like 'bin/*') {
    $exe = "target\release\$($cmd.Substring(4)).exe"
    if (Test-Path $exe) {
      $bin = Join-Path $_.DirectoryName 'bin'
      New-Item -ItemType Directory -Force -Path $bin | Out-Null
      Copy-Item -Force $exe $bin\
    }
  }
}

if (-not $SkipTests) {
  & $cargo test --release --workspace
  if ($LASTEXITCODE) { throw 'cargo test failed' }
  if (Get-Command node -ErrorAction SilentlyContinue) {
    node --test experts/listing-rules/1.1.0/test/rules.test.mjs
    if ($LASTEXITCODE) { throw 'rule Expert (JavaScript) tests failed' }
  } else {
    Write-Host 'Node not found: skipping the JavaScript rule Expert tests (rollback versions only).'
  }
}

if ($Package) {
  $dist = 'dist\aurioun-core-one'
  if (Test-Path $dist) { Remove-Item -Recurse -Force $dist }
  New-Item -ItemType Directory -Force -Path "$dist\target\release" | Out-Null
  Copy-Item target\release\aurioun.exe "$dist\target\release\"
  foreach ($d in 'spec', 'experts', 'tools', 'benchmarks', 'docs', 'config') {
    Copy-Item -Recurse $d "$dist\$d"
  }
  Copy-Item README.md, STATUS.md "$dist\"
  Get-ChildItem -Recurse -Directory -Path $dist -Include '__pycache__', 'node_modules' | Remove-Item -Recurse -Force
  $zip = 'dist\aurioun-core-one.zip'
  if (Test-Path $zip) { Remove-Item -Force $zip }
  Compress-Archive -Path $dist -DestinationPath $zip
  Write-Host ("Packaged {0} ({1:N1} MB)" -f $zip, ((Get-Item $zip).Length / 1MB))
}
