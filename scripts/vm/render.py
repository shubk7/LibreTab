#!/usr/bin/env python3
"""Render a VM answer-file template by replacing @NAME@ placeholders.

Usage: render.py TEMPLATE OUTPUT NAME=value [NAME=value ...]

Values are XML-escaped, so passwords and keys can contain &, < or >. The
script fails if any placeholder is left, which catches a missing argument
before a 40-minute Windows install begins.
"""

import re
import sys
import xml.sax.saxutils

PLACEHOLDER = re.compile(r"@([A-Z][A-Z0-9_]*)@")


def main(argv: list[str]) -> int:
    if len(argv) < 4:
        sys.exit(f"usage: {argv[0]} TEMPLATE OUTPUT NAME=value ...")

    template_path, output_path, *pairs = argv[1:]
    values: dict[str, str] = {}
    for pair in pairs:
        name, sep, value = pair.partition("=")
        if not sep or not name:
            sys.exit(f"bad assignment (expected NAME=value): {pair}")
        values[name] = xml.sax.saxutils.escape(value)

    with open(template_path, encoding="utf-8") as handle:
        rendered = handle.read()

    def replace(match: re.Match[str]) -> str:
        name = match.group(1)
        if name not in values:
            sys.exit(f"template placeholder @{name}@ has no value")
        return values[name]

    rendered = PLACEHOLDER.sub(replace, rendered)

    with open(output_path, "w", encoding="utf-8") as handle:
        handle.write(rendered)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
