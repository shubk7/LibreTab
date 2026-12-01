#!/usr/bin/env bash
# Build and run the evdi probe for spike S1.
#
#   EVDI_DIR=/path/to/evdi ./run.sh /tmp/edid.bin [seconds] [frame.ppm]
#
# EVDI_DIR must contain a built evdi checkout (module/evdi.ko and
# library/libevdi.so). Nothing is installed system-wide: the library is found
# through LD_LIBRARY_PATH.
set -euo pipefail

EVDI_DIR=${EVDI_DIR:-/tmp/opencode/evdi}
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)

if [[ ! -f $EVDI_DIR/library/libevdi.so || ! -f $EVDI_DIR/library/evdi_lib.h ]]; then
    echo "error: $EVDI_DIR does not look like a built evdi checkout" >&2
    echo "       clone https://github.com/DisplayLink/evdi and run 'make module library'" >&2
    exit 1
fi

mkdir -p "$here/out"
cc -std=c11 -O2 -Wall -Wextra -Werror \
    -I"$EVDI_DIR/library" \
    "$here/probe.c" \
    -L"$EVDI_DIR/library" -levdi \
    -o "$here/out/probe"

if [[ $# -lt 1 ]]; then
    echo "usage: $0 <edid.bin> [seconds] [frame.ppm]" >&2
    exit 1
fi

LD_LIBRARY_PATH=$EVDI_DIR/library${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH} \
    exec "$here/out/probe" "$@"
