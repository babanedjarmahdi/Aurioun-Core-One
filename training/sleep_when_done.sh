#!/usr/bin/env bash
# Put the machine to sleep once the v3 installation has finished (finish_v3.sh writes DONE).
# Waits at most 3 hours; logs what it saw next to the install log.
set -u
LOG=/d/aurioun-train/out/finish.log
SLEEPLOG=/d/aurioun-train/out/sleep.log
: > "$SLEEPLOG"
say() { echo "[$(date +%H:%M:%S)] $*" >> "$SLEEPLOG"; }

say "waiting for DONE in $LOG"
for _ in $(seq 1 2160); do            # 3 h at 5 s
  if grep -q "DONE" "$LOG" 2>/dev/null; then
    say "DONE seen"
    break
  fi
  sleep 5
done

if ! grep -q "DONE" "$LOG" 2>/dev/null; then
  # Do not sleep on a timeout: a failed install should stay visible on screen.
  say "no DONE after 3 h; not sleeping"
  exit 1
fi

say "acceptance result:"
tail -40 "$LOG" | grep -E "case [0-9]|case\(s\) failed|mean_field_accuracy|json_parse_rate" >> "$SLEEPLOG" 2>/dev/null || true

# Let the final writes flush, then sleep.
sleep 120
say "sleeping the machine"
powershell -NoProfile -Command "Add-Type -AssemblyName System.Windows.Forms; [System.Windows.Forms.Application]::SetSuspendState('Suspend', \$false, \$false)" >> "$SLEEPLOG" 2>&1
say "sleep command returned: $?"
