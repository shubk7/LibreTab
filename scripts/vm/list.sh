#!/usr/bin/env bash
# List the VM base images and recent runs. Never fails when nothing is set up.
set -euo pipefail

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
# shellcheck source=lib.sh
. "$here/lib.sh"

load_env

shopt -s nullglob
bases=("$BASE_DIR"/*-base.qcow2)
shopt -u nullglob

if [ "${#bases[@]}" -eq 0 ]; then
    echo "No VM base images in $BASE_DIR"
    echo "Set up one with 'just vm-setup win11' (see docs/TESTING.md)."
    exit 0
fi

echo "Base images in $BASE_DIR:"
for disk in "${bases[@]}"; do
    name=$(basename "$disk" -base.qcow2)
    size=$(du -h "$disk" | cut -f1)
    meta=${disk%-base.qcow2}-base.meta
    created=
    [ -f "$meta" ] && created=$(sed -n 's/^created=//p' "$meta")
    printf '  %-8s %6s  %s\n' "$name" "$size" "${created:-unknown}"
done

shopt -s nullglob
devs=("$DEV_DIR"/*.qcow2)
shopt -u nullglob
if [ "${#devs[@]}" -gt 0 ]; then
    echo "Dev disks in $DEV_DIR (just vm-dev):"
    for disk in "${devs[@]}"; do
        printf '  %-8s %6s\n' "$(basename "$disk" .qcow2)" "$(du -h "$disk" | cut -f1)"
    done
fi

running=$(virsh_cmd list --name 2>/dev/null | grep '^libretab-' || true)
if [ -n "$running" ]; then
    echo "Running harness domains:"
    printf '%s\n' "$running" | sed 's/^/  /'
fi
