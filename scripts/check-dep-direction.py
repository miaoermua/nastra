#!/usr/bin/env python3
"""Crate dependency-direction check (docs/modules.md: "CI 检查 crate 依赖方向").

Rules enforced:
- modules/* may depend only on module-sdk, protocol and external crates —
  never on core, platform, web, agent or cli, and never on each other.
- core must not know module crates ("核心代码中不出现具体模块的名字").
- web/agent/cli never depend on module crates (they talk over HTTP).
- protocol depends on nothing internal.

Exits non-zero listing every violation.
"""
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
CRATES = ROOT / "crates"

# The allowed internal-dependency graph: crate -> set of internal crates it
# may depend on. Anything internal not listed is a violation.
ALLOWED = {
    "protocol": set(),
    # core re-exports the SDK's manifest types for its consumers; the SDK
    # itself only knows serde, so this stays a leaf-to-leaf edge.
    "core": {"protocol", "module-sdk"},
    "platform": {"core", "protocol"},
    # agent reads journald and system facts through platform's readers
    # (docs/modules.md): the P2 watcher/worker migration moved the
    # read-only observation helpers there.
    "agent": {"protocol", "platform"},
    "web": {"core", "platform", "protocol", "agent"},
    # The CLI opens the database directly only for `nastra admin` recovery
    # commands (docs/cli.md); everything else goes through the API.
    "cli": {"protocol", "core"},
    "files-helper": set(),
    # module-sdk does not exist yet (docs/architecture.md); when it appears
    # modules may depend on it and it on protocol only.
    "module-sdk": {"protocol"},
}
MODULE_ALLOWED = {"module-sdk", "protocol"}


def internal_deps(path: Path) -> list[str]:
    """Internal crate names referenced from a Cargo.toml.

    Parsed with regex instead of a TOML library so the check runs on any
    stock Python 3 (CI images included). Path deps are internal; nastra-*
    names are internal even when version-only.
    """
    text = (path / "Cargo.toml").read_text(encoding="utf-8")
    names: list[str] = []
    for m in re.finditer(r'^([\w-]+)\s*=\s*\{[^}]*path\s*=', text, re.M):
        names.append(m.group(1))
    for m in re.finditer(r'^(nastra-[\w-]+)\s*=', text, re.M):
        if m.group(1) not in names:
            names.append(m.group(1))
    return names


def main() -> int:
    crates = {}
    for toml_path in CRATES.rglob("Cargo.toml"):
        pkg = re.search(r'^name\s*=\s*"([\w-]+)"', toml_path.read_text(encoding="utf-8"), re.M)
        if pkg:
            crates[pkg.group(1)] = toml_path.parent

    violations: list[str] = []

    # Registry names carry the nastra- prefix; graph keys do not.
    short = lambda n: n.removeprefix("nastra-")
    known_modules = {n for n in crates if "crates/modules" in str(crates[n])}

    for name, dir_path in crates.items():
        is_module = name in known_modules
        for dep in internal_deps(dir_path):
            dep_short = short(dep)
            if dep_short == short(name):
                continue  # self-reference (lib/bin)
            if is_module:
                if dep_short not in MODULE_ALLOWED:
                    violations.append(
                        f"module crate {name} must not depend on {dep} "
                        f"(allowed: {sorted(MODULE_ALLOWED)})"
                    )
                continue
            allowed = ALLOWED.get(short(name), set())
            if dep_short not in allowed:
                violations.append(
                    f"{name} -> {dep} violates the dependency direction "
                    f"(allowed: {sorted(allowed)})"
                )

    # Core source must never name a module crate.
    core_src = crates.get("core", CRATES / "core") / "src"
    for rs in core_src.rglob("*.rs"):
        text = rs.read_text(encoding="utf-8", errors="replace")
        for m in re.finditer(r"nastra[-_]module[-_][a-z0-9-]*", text):
            name = m.group(0)
            # nastra-module-sdk is the shared SDK (docs/architecture.md), not
            # a concrete module crate; core re-exports its manifest types.
            if name == "nastra-module-sdk" or name == "nastra_module_sdk":
                continue
            violations.append(
                f"core source names a module crate ({name}) in {rs.relative_to(ROOT)}"
            )

    if violations:
        print("dependency direction violations:")
        for v in violations:
            print(f"  - {v}")
        return 1
    print(f"dependency direction ok ({len(crates)} crates checked)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
