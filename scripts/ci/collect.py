"""Collect exactly the files described by dist and the two native Desktop builds."""
import hashlib
import json
import shutil
import sys
import tarfile
import zipfile
from pathlib import Path


def collect(manifest, artifacts, output):
    plan = json.loads(manifest.read_text(encoding="utf8"))
    artifacts_by_name = {item["name"]: item for item in plan["artifacts"].values()}
    names = set(artifacts_by_name)
    names.update({
        "ice-desktop-update-x86_64-pc-windows-msvc.tar.gz",
        "ice-desktop-x86_64-pc-windows-msvc.zip",
        "ice-desktop-update-x86_64-unknown-linux-gnu.tar.gz",
        "ice-desktop-x86_64-unknown-linux-gnu.tar.gz",
    })
    shutil.copyfile(manifest, output / "dist-manifest.json")
    for name in sorted(names):
        if Path(name).name != name or not (artifacts / name).stat().st_size:
            raise ValueError(f"Invalid or empty release artifact: {name}")
        shutil.copyfile(artifacts / name, output / name)
    # Ship the matching Linux backend beside the Windows desktop for WSL.
    linux_server = artifacts / "ice-code-server-x86_64-unknown-linux-gnu.tar.xz"
    desktop_zip = output / "ice-desktop-x86_64-pc-windows-msvc.zip"
    with tarfile.open(linux_server) as archive, zipfile.ZipFile(desktop_zip, "a", zipfile.ZIP_DEFLATED) as desktop:
        server, = (m for m in archive if m.isfile() and Path(m.name).name == "ice-server")
        with archive.extractfile(server) as source, desktop.open("wsl/ice-server", "w") as dest:
            shutil.copyfileobj(source, dest)
    # Include Desktop and the update manifest in the release-wide checksum list.
    with (output / "SHA256SUMS").open("w", encoding="utf8", newline="\n") as checksums:
        for name in sorted(names | {"dist-manifest.json"}):
            with (output / name).open("rb") as asset:
                digest = hashlib.file_digest(asset, "sha256").hexdigest()
            entry = artifacts_by_name.get(name, {})
            if entry.get("checksum") and entry.get("checksums", {}).get("sha256") != digest:
                raise ValueError(f"Release manifest checksum does not match {name}")
            print(f"{digest}  {name}", file=checksums)


if __name__ == "__main__":
    collect(*map(Path, sys.argv[1:]))
