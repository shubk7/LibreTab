#!/usr/bin/env bash
# Documentation checks that need no extra tools (run from `just lint`).
#
# `just <recipe> -- <args>` passes a literal `--` to the program, because a
# recipe declared with `*args` receives every word after the recipe name. Only
# `just`'s own options may precede the recipe name. The docs said otherwise for
# a while (B-061), so this keeps that mistake from coming back.
set -euo pipefail

cd "$(dirname "$0")/.."

status=0

if hits=$(grep -rnE 'just (daemon|cli|gui|evdi-[a-z-]+) -- ' \
    --include='*.md' --exclude=BUGS.md \
    --exclude-dir=target --exclude-dir=.git --exclude-dir=node_modules \
    --exclude-dir=build --exclude-dir=.gradle .); then
    echo "docs: pass recipe arguments directly, without '--':" >&2
    echo "$hits" >&2
    status=1
fi

exit "$status"
