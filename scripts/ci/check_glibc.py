"""Check the glibc symbol versions used by the Linux release binaries."""
import os
from pathlib import Path
import re
import subprocess
import sys

MAX_GLIBC = (2, 35)


def check_glibc(binary: Path):
    # A missing weak version (e.g. pidfd_spawnp) can warn but still exit successfully.
    info = subprocess.check_output(
        ["readelf", "--wide", "--version-info", binary],
        env={**os.environ, "LC_ALL": "C"},
        text=True,
    )
    versions = re.findall(r"\bName: GLIBC_(\d+(?:\.\d+)+)\b", info)
    if not versions:
        raise ValueError(f"No glibc version requirements found in {binary}")
    highest = max(tuple(map(int, version.split("."))) for version in versions)
    required = ".".join(map(str, highest))
    if highest > MAX_GLIBC:
        limit = ".".join(map(str, MAX_GLIBC))
        raise ValueError(f"{binary} references GLIBC_{required}, above the GLIBC_{limit} baseline")
    print(f"{binary} references up to GLIBC_{required}")


if __name__ == "__main__":
    if not sys.argv[1:]:
        raise SystemExit(f"Usage: {sys.argv[0]} <binary> ...")
    for path in sys.argv[1:]:
        check_glibc(Path(path))
