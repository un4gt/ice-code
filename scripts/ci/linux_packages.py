"""Build and verify system-managed Linux packages from the AppImage inputs."""

import argparse
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile

from release import BASE_VERSION, NIGHTLY_VERSION
from velopack_desktop import PACK_ID, ROOT, smoke_server, stage_pack_dir
from web_bundle import validate_web_dist


CONFIG = ROOT / "packaging/desktop/linux"
TARGET = "x86_64-unknown-linux-gnu"


def package_version(version, packager):
    if re.fullmatch(BASE_VERSION, version):
        return version, "1"
    if not re.fullmatch(NIGHTLY_VERSION, version):
        raise ValueError(f"Unsupported Linux package version: {version}")
    base, nightly = version.split("-", 1)
    # Arch requires a numeric pkgrel. Its version comparator sorts an attached
    # alpha suffix below the stable version. nFPM's semver mode drops this suffix.
    if packager == "archlinux":
        return base + nightly, "1"
    return base, "0." + nightly


def verify_metadata(package, packager, expected):
    if packager == "deb":
        control = subprocess.check_output(["dpkg-deb", "-f", package], text=True)
        fields = dict(line.split(": ", 1) for line in control.splitlines() if ": " in line)
        valid = (fields["Package"], fields["Version"], fields["Architecture"]) == (
            "ice-code",
            expected,
            "amd64",
        )
    elif packager == "rpm":
        query = "%{NAME} %{VERSION}-%{RELEASE} %{ARCH}"
        metadata = subprocess.check_output(["rpm", "-qp", "--qf", query, package], text=True)
        valid = metadata == f"ice-code {expected} x86_64"
    else:
        metadata = subprocess.check_output(["bsdtar", "-xOf", package, ".PKGINFO"], text=True)
        valid = {"pkgname = ice-code", f"pkgver = {expected}", "arch = x86_64"}.issubset(
            metadata.splitlines()
        )
    if not valid:
        raise ValueError(f"Incorrect package name, version or architecture in {package.name}")


def smoke_package(package, packager, version, expected):
    verify_metadata(package, packager, expected)
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        if packager == "deb":
            subprocess.run(["dpkg-deb", "-x", package, root], check=True)
        else:
            subprocess.run(["bsdtar", "-xf", package, "-C", root], check=True)
        app = root / "usr/lib/ice-code"
        desktop = root / "usr/bin/ice-desktop"
        if not desktop.is_symlink() or desktop.resolve() != app / "ice-desktop":
            raise ValueError(f"Broken Desktop link in {package.name}")
        for path in (
            root / f"usr/share/icons/hicolor/512x512/apps/{PACK_ID}.png",
            app / "LICENSE.t3code",
        ):
            if not path.is_file() or not path.stat().st_size:
                raise ValueError(f"Missing or empty {path.name} in {package.name}")
        validate_web_dist(app / "web-dist")
        entry = root / f"usr/share/applications/{PACK_ID}.desktop"
        subprocess.run(["desktop-file-validate", entry], check=True)
        if subprocess.check_output([desktop, "--version"], text=True).strip() != f"ice-desktop {version}":
            raise ValueError(f"Incorrect Desktop version in {package.name}")
        subprocess.run([desktop, "--check-grammars"], check=True)
        smoke_server(app / "ice", ["serve"], root / "cli-smoke", version)
    print(f"Verified {package.name}", flush=True)


def package(desktop_dir, output, target, version, web_dir):
    if target != TARGET:
        raise ValueError(f"Native packages currently support only {TARGET}")
    output.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory() as tmp:
        work = Path(tmp)
        pack = work / "pack"
        pack.mkdir()
        if not stage_pack_dir(desktop_dir, target, pack, web_dir=web_dir):
            raise ValueError("Native Linux packages require a Web bundle")
        shutil.copyfile(CONFIG / f"{PACK_ID}.desktop", work / f"{PACK_ID}.desktop")
        shutil.copyfile(ROOT / "assets/brand/public/icon-512x512.png", work / f"{PACK_ID}.png")
        for path in work.rglob("*"):
            if path.is_symlink():
                raise ValueError(f"Unexpected symlink in package inputs: {path}")
            executable = path in (pack / "ice-desktop", pack / "ice")
            path.chmod(0o755 if path.is_dir() or executable else 0o644)

        for packager in ("deb", "rpm", "archlinux"):
            number, release = package_version(version, packager)
            dest = work / packager
            dest.mkdir()
            subprocess.run(
                [
                    "nfpm",
                    "package",
                    "--config",
                    CONFIG / "nfpm.yaml",
                    "--packager",
                    packager,
                    "--target",
                    dest,
                ],
                cwd=work,
                env={**os.environ, "PACKAGE_VERSION": number, "PACKAGE_RELEASE": release},
                check=True,
            )
            (artifact,) = dest.iterdir()
            smoke_package(artifact, packager, version, f"{number}-{release}")
            shutil.move(artifact, output / artifact.name)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("desktop_dir", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("target")
    parser.add_argument("version")
    parser.add_argument("--web-dir", type=Path)
    args = parser.parse_args()
    package(args.desktop_dir, args.output, args.target, args.version, args.web_dir)
