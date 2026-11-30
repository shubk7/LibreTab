#!/usr/bin/env bash
# Shared by the stub scripts. Prints a harness-level error as the JSON contract requires.
# Replace the stub scripts with real implementations following docs/TESTING.md ("VM setup runbook").
vm="${1:-unknown}"; suite="${2:-unknown}"
printf '{"vm":"%s","suite":"%s","status":"error","passed":0,"failed":0,"failures":[],"error":"VM harness not set up yet. Follow the VM setup runbook in docs/TESTING.md, then replace this stub.","logs":""}\n' "$vm" "$suite"
exit 2
