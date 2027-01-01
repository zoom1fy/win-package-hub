#!/usr/bin/env python3
"""Extract the Release section for VERSION from CHANGELOG.md.

Used by .github/workflows/release.yml to build GitHub Release notes. Writes an
empty file when the section is missing so the workflow can fall back to
``gh release create --generate-notes``.
"""

from __future__ import annotations

import argparse
import re
import sys
from pathlib import Path


def extract_section(changelog: str, version: str) -> str:
    version = version.lstrip("v")
    heading = re.compile(rf"^## \[{re.escape(version)}\](?:\s+-\s+.*)?\s*$", re.MULTILINE)
    match = heading.search(changelog)
    if not match:
        return ""
    rest = changelog[match.end() :]
    next_heading = re.search(r"^## \[", rest, re.MULTILINE)
    section = rest[: next_heading.start()] if next_heading else rest
    section = section.strip()
    if not section:
        return ""
    return f"## win-package-hub v{version}\n\n{section}\n"


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--version", required=True, help="Version (with or without leading v)")
    parser.add_argument("--changelog", default="CHANGELOG.md", help="Path to CHANGELOG.md")
    parser.add_argument("--output", required=True, help="Where to write the extracted notes (may be empty)")
    args = parser.parse_args(argv)

    changelog_path = Path(args.changelog)
    text = changelog_path.read_text(encoding="utf-8") if changelog_path.exists() else ""
    notes = extract_section(text, args.version)
    output = Path(args.output)
    output.parent.mkdir(parents=True, exist_ok=True)
    output.write_text(notes, encoding="utf-8", newline="")
    if notes:
        print(f"Extracted release notes for v{args.version.lstrip('v')} ({len(notes)} chars) to {output}")
    else:
        print(f"No changelog section for v{args.version.lstrip('v')}; {output} left empty (fallback to generated notes)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
