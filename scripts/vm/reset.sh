#!/usr/bin/env bash
# Stop every run of a VM and discard its overlays. The base image is untouched.
#
# Usage: reset.sh <vm>
set -euo pipefail

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
# shellcheck source=lib.sh
. "$here/lib.sh"

vm=${1:-}
[ -n "$vm" ] || vm_die "usage: reset.sh <vm>"

load_env
require_tools virsh

prefix=libretab-$vm-
for domain in $(virsh_cmd list --all --name 2>/dev/null | grep "^$prefix" || true); do
    vm_log "stopping and undefining $domain"
    virsh_cmd destroy "$domain" >/dev/null 2>&1 || true
    virsh_cmd undefine "$domain" --nvram --tpm >/dev/null 2>&1 ||
        virsh_cmd undefine "$domain" --nvram >/dev/null 2>&1 ||
        virsh_cmd undefine "$domain" >/dev/null 2>&1 || true
done

# Overlays and their NVRAM copies, but never the base image.
shopt -s nullglob
for file in "$OVERLAY_DIR/$vm-"*.qcow2 "$OVERLAY_DIR/$vm-"*.nvram; do
    rm -f "$file"
done
shopt -u nullglob

vm_log "reset $vm (base image kept)"
