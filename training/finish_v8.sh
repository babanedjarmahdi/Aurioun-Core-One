#!/usr/bin/env bash
# Finish the v3 installation the moment the adapter is saved:
#   convert -> install -> restart the TerraFlow edition -> acceptance test -> evaluation.
# Everything is appended to D:/aurioun-train/out/finish-v8.log so the result can be read even if
# this shell is torn down.
set -u
LOG=/d/aurioun-train/out/finish-v8.log
ROOT="E:/New folder (3)/TRF Project/Aurioun Core One"
OUT=/d/aurioun-train/out/terraflow-agency-v8
: > "$LOG"
say() { echo "[$(date +%H:%M:%S)] $*" >> "$LOG"; }

say "waiting for the adapter"
for _ in $(seq 1 720); do
  [ -f "$OUT/adapter_model.safetensors" ] && break
  sleep 5
done
if [ ! -f "$OUT/adapter_model.safetensors" ]; then say "TIMEOUT: no adapter after 60 min"; exit 1; fi
say "adapter present ($(ls -l "$OUT/adapter_model.safetensors" | awk '{print $5}') bytes)"

# train_log.json is written right after save_pretrained, before the (hours-long, 2 tok/s)
# transformers evaluation; the adapter is complete at that point.
for _ in $(seq 1 240); do
  [ -f "$OUT/train_log.json" ] && break
  sleep 5
done
say "adapter saved (train_log.json: $([ -f "$OUT/train_log.json" ] && echo yes || echo no))"
powershell -NoProfile -Command "Get-Process python -EA SilentlyContinue | Stop-Process -Force" >> "$LOG" 2>&1
say "stopped the training process (frees the GPU for llama.cpp)"

cd "$ROOT" || { say "repo missing"; exit 1; }
say "converting + wiring the adapter"
powershell -NoProfile -ExecutionPolicy Bypass -File training/install_agency_lora.ps1 \
  -AdapterDir 'D:\aurioun-train\out\terraflow-agency-v8' -Name v8 >> "$LOG" 2>&1
say "install exit: $?"

say "restarting the TerraFlow edition"
powershell -NoProfile -Command "Get-Process aurioun -EA SilentlyContinue | Where-Object { \$_.Path -like '*dist\editions*' } | Stop-Process -Force" >> "$LOG" 2>&1
sleep 3
powershell -NoProfile -Command "Start-Process powershell -ArgumentList '-NoProfile','-ExecutionPolicy','Bypass','-File','E:\New folder (3)\TRF Project\Aurioun Core One\dist\editions\terraflow\start.ps1','-Background' -WindowStyle Hidden" >> "$LOG" 2>&1

for _ in $(seq 1 120); do
  code=$(curl -s -m 2 -o /dev/null -w '%{http_code}' http://127.0.0.1:7312/v1/health || true)
  [ "$code" = "200" ] && break
  sleep 2
done
say "health: $code"

say "acceptance test on the agency listing"
export PYTHONUTF8=1 PYTHONIOENCODING=utf-8
/d/aurioun-train/venv/Scripts/python.exe training/acceptance_listing_read.py --url http://127.0.0.1:7312 >> "$LOG" 2>&1
say "acceptance exit: $?"

say "field accuracy through llama.cpp (80 val examples)"
/d/aurioun-train/venv/Scripts/python.exe training/eval_listing_lora.py --limit 120 --lora models-src/terraflow-agency-v8-granite-1b-a400m.gguf \
  --out /d/aurioun-train/out/eval-v8.json >> "$LOG" 2>&1
say "eval exit: $?"
say "DONE"
