#!/usr/bin/env python3
"""Build a GNU-format ar archive (deb container) without dpkg-deb."""
import sys

def ar_member(name: str, data: bytes) -> bytes:
    # GNU ar header: name(16) mtime(12) uid(6) gid(6) mode(8) size(10) fmag(2)
    header = (
        name.ljust(16).encode()
        + b"0".ljust(12).encode()
        + b"0".ljust(6).encode()
        + b"0".ljust(6).encode()
        + b"100644".ljust(8).encode()
        + str(len(data)).encode().ljust(10).encode()
        + b"`\n"
    )
    assert len(header) == 60
    padded = data + (b"\n" if len(data) % 2 else b"")
    return header + data + (b"\n" if len(data) % 2 else b"")

def main():
    out, *members = sys.argv[1:]
    with open(out, "wb") as f:
        f.write(b"!<arch>\n")
        for path in members:
            with open(path, "rb") as src:
                data = src.read()
            f.write(ar_member(path.split("/")[-1], data))
    print(f"wrote {out}")

if __name__ == "__main__":
    main()