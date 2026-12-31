#!/usr/bin/env python3
"""Glibc baseline check (docs/architecture.md: "CI 用 readelf --version-info
检查每个发布产物的符号版本").

Scans each release binary for GLIBC_x.y version references (an over-approx-
imation of readelf's verneed output that works on any stock Python 3, CI
included) and fails when the newest required version exceeds the baseline,
currently 2.35 because official binaries are built against the Ubuntu 22.04
glibc.

Usage: check-glibc.py <baseline> <binary> [<binary>...]
"""
import re
import sys

def required_glibc(path: str) -> set[str]:
    data = open(path, "rb").read()
    if not data.startswith(b"\x7fELF"):
        raise SystemExit(f"{path}: not an ELF file")
    return {m.decode() for m in re.findall(rb"GLIBC_[0-9]+\.[0-9]+", data)}

def version_key(v: str) -> tuple[int, int]:
    major, minor = v.removeprefix("GLIBC_").split(".")
    return (int(major), int(minor))

def main() -> int:
    if len(sys.argv) < 3:
        print(__doc__)
        return 2
    baseline = tuple(int(x) for x in sys.argv[1].split("."))
    failures = []
    for path in sys.argv[2:]:
        versions = required_glibc(path)
        worst = max(versions, key=version_key, default=None)
        if worst and version_key(worst) > baseline:
            failures.append(f"{path}: requires {worst} > baseline {sys.argv[1]}")
        else:
            print(f"{path}: max glibc {worst or 'none'} <= {sys.argv[1]}")
    if failures:
        print("\n".join(failures))
        return 1
    print("glibc baseline ok")
    return 0

if __name__ == "__main__":
    sys.exit(main())
