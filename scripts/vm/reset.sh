#!/usr/bin/env bash
# Stop every throwaway run of a VM and discard its overlays. The base image is
# untouched. With --dev, also stop the persistent dev VM and delete its disk.
#
# Usage: reset.sh <vm> [--dev]
set -euo pipefail

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
# shellcheck source=lib.sh
. "$here/lib.sh"

vm=${1:-}
[ -n "$vm" ] || vm_die "usage: reset.sh <vm> [--dev]"
dev=${2:-}

load_env
require_tools virsh

dev_domain=libretab-$vm-dev
prefix=libretab-$vm-
for domain in $(virsh_cmd list --all --name 2>/dev/null | grep "^$prefix" || true); do
    # The dev VM is persistent: a plain reset stops throwaway runs only.
    [ "$domain" = "$dev_domain" ] && continue
    vm_log "stopping and undefining $domain"
    virsh_cmd destroy "$domain" >/dev/null 2>&1 || true
    virsh_cmd undefine "$domain" --nvram --tpm >/dev/null 2>&1 ||
        virsh_cmd undefine "$domain" --nvram >/dev/null 2>&1 ||
        virsh_cmd undefine "$domain" >/dev/null 2>&1 || true
done

# Overlays, but never the base image.
shopt -s nullglob
for file in "$OVERLAY_DIR/$vm-"*.qcow2; do
    rm -f "$file"
done
shopt -u nullglob

if [ "$dev" = "--dev" ]; then
    if virsh_cmd domstate "$dev_domain" >/dev/null 2>&1; then
        vm_log "stopping and undefining $dev_domain"
        virsh_cmd destroy "$dev_domain" >/dev/null 2>&1 || true
        virsh_cmd undefine "$dev_domain" --nvram --tpm >/dev/null 2>&1 ||
            virsh_cmd undefine "$dev_domain" --nvram >/dev/null 2>&1 ||
            virsh_cmd undefine "$dev_domain" >/dev/null 2>&1 || true
    fi
    rm -f "$DEV_DIR/$vm.qcow2" "$DEV_DIR/$vm.ip"
    vm_log "deleted the $vm dev disk"
fi

vm_log "reset $vm (base image kept)"
