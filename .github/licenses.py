#!/usr/bin/env python3
"""Prints the licenses of everything in the binary for a target.

    .github/licenses.py x86_64-unknown-linux-musl > THIRD-PARTY.txt

Most of them ask for their text to come with every copy. Each text is printed
once, below the names of all that use it.
"""

import json
import pathlib
import subprocess
import sys


def cargo(*arguments):
    return subprocess.run(["cargo", *arguments], check=True, capture_output=True, encoding="utf-8").stdout


# Windows would use an encoding that lacks some of the names, and other line ends.
sys.stdout.reconfigure(encoding="utf-8", newline="\n")
target = sys.argv[1]
tree = cargo("tree", "--locked", "-p", "hotfoil", "-e", "normal", "--target", target, "--prefix", "none", "-f", "{p}")
used = {tuple(line.split()[:2]) for line in tree.splitlines()}
packages = json.loads(cargo("metadata", "--locked", "--format-version", "1"))["packages"]
texts, without = {}, []
for package in sorted(packages, key=lambda package: (package["name"], package["version"])):
    name = f"{package['name']} {package['version']}"
    if (package["name"], "v" + package["version"]) not in used or package["source"] is None:
        continue
    folder = pathlib.Path(package["manifest_path"]).parent
    files = [path for path in sorted(folder.iterdir()) if path.is_file()
             and path.name.upper().startswith(("LICENSE", "LICENCE", "COPYING", "NOTICE", "COPYRIGHT", "UNLICENSE"))]
    if not files:
        without.append(f"{name}: {package['license']}, {package['repository']}")
    for path in files:
        text = path.read_text(encoding="utf-8", errors="replace").replace("\r\n", "\n").strip()
        texts.setdefault(text, []).append(name)
if not texts:
    sys.exit("error: found no licenses")

print("HotFoil contains the software below, under these licenses.")
if without:
    print("\nThese come without a copy of their license:\n\n" + "\n".join(without))
for text, names in texts.items():
    print("\n" + "=" * 78 + "\n" + ", ".join(dict.fromkeys(names)) + "\n" + "=" * 78 + "\n\n" + text)
