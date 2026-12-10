"""Package Ice Code Desktop with Velopack and run end-to-end smoke checks."""
import argparse
import gzip
import hashlib
import json
import os
from pathlib import Path
import shutil
import struct
import subprocess
import sys
import tarfile
import tempfile
import zipfile

ROOT = Path(__file__).resolve().parents[2]
PACK_ID = "IceCode"
PACK_TITLE = "Ice Code"
PACK_AUTHORS = "Ice Code"
WINDOWS_AUMID = "IceCode.Desktop"
SPLASH_PROGRESS_COLOR = "#6FEFD3"
SETUP_MAGIC = b"ICESETUP"
SETUP_FORMAT_VERSION = 1
SETUP_TRAILER = struct.Struct("<8sIQQHH32s")
FORBIDDEN_WEB_SEGMENTS = frozenset({
    "node_modules",
    "@anthropic-ai",
    "claude",
    "claude-agent-sdk",
    "node.exe",
    "claude.exe",
    "sidecar.mjs",
})


def validate_web_dist(web_dir):
    if not (web_dir / "index.html").is_file():
        raise ValueError(f"Web bundle is missing index.html: {web_dir}")
    for path in web_dir.rglob("*"):
        if not path.is_file():
            continue
        relative = path.relative_to(web_dir)
        if any(part.lower() in FORBIDDEN_WEB_SEGMENTS for part in relative.parts):
            raise ValueError(f"Unexpected runtime dependency in web-dist: {relative.as_posix()}")


def stage_cli(artifacts, desktop_dir, target, dest_dir):
    windows = "windows" in target
    binary = "ice.exe" if windows else "ice"
    dest = dest_dir / binary
    # Prefer the lean CLI built alongside Desktop (no duplicate embedded web-dist).
    lean_cli = desktop_dir / binary
    if lean_cli.is_file():
        shutil.copy2(lean_cli, dest)
        if not windows:
            dest.chmod(0o755)
        return dest
    if windows:
        archive_path = artifacts / f"ice-code-cli-{target}.zip"
        with zipfile.ZipFile(archive_path) as archive:
            member, = (name for name in archive.namelist() if Path(name).name == binary)
            with archive.open(member) as source, dest.open("wb") as out:
                shutil.copyfileobj(source, out)
    else:
        archive_path = artifacts / f"ice-code-cli-{target}.tar.xz"
        with tarfile.open(archive_path) as archive:
            member, = (m for m in archive if m.isfile() and Path(m.name).name == binary)
            with archive.extractfile(member) as source, dest.open("wb") as out:
                shutil.copyfileobj(source, out)
        dest.chmod(0o755)
    return dest


def extract_wsl_server(artifacts, dest_dir, server_override=None, archive_override=None):
    wsl_dir = dest_dir / "wsl"
    wsl_dir.mkdir(parents=True, exist_ok=True)
    dest = wsl_dir / "ice-server"
    if server_override is not None:
        if not server_override.is_file():
            raise FileNotFoundError(f"Missing lean Linux server for WSL: {server_override}")
        if server_override.suffix == ".gz":
            with gzip.open(server_override, "rb") as source, dest.open("wb") as out:
                shutil.copyfileobj(source, out)
        else:
            shutil.copy2(server_override, dest)
        return dest
    linux_server = archive_override or (artifacts / "ice-code-server-x86_64-unknown-linux-gnu.tar.xz")
    if not linux_server.is_file():
        raise FileNotFoundError(f"Missing Linux server archive for WSL: {linux_server}")
    with tarfile.open(linux_server) as archive:
        member, = (m for m in archive if m.isfile() and Path(m.name).name == "ice-server")
        with archive.extractfile(member) as source, dest.open("wb") as out:
            shutil.copyfileobj(source, out)
    return dest


def extract_web_dist(web_tar, dest_dir):
    web_dir = dest_dir / "web-dist"
    web_dir.mkdir(parents=True, exist_ok=True)
    with tarfile.open(web_tar) as archive:
        archive.extractall(web_dir, filter="data")
    validate_web_dist(web_dir)
    return web_dir


def stage_pack_dir(
    artifacts,
    target,
    pack_dir,
    desktop_dir=None,
    web_tar=None,
    web_dir=None,
    wsl_server=None,
    wsl_server_archive=None,
):
    windows = "windows" in target
    desktop_dir = desktop_dir or (artifacts / f"desktop-{target}")
    desktop_files = (
        ("ice-desktop.exe", "ice_grammars.dll")
        if windows
        else ("ice-desktop", "libice_grammars.so")
    )
    for name in desktop_files:
        src = desktop_dir / name
        if not src.is_file():
            raise FileNotFoundError(f"Missing Desktop build artifact: {src}")
        shutil.copy2(src, pack_dir / name)

    shutil.copy2(ROOT / "LICENSE.t3code", pack_dir / "LICENSE.t3code")
    stage_cli(artifacts, desktop_dir, target, pack_dir)

    staged_web = desktop_dir / "web-dist"
    has_web = False
    if web_dir is not None and (web_dir / "index.html").is_file():
        validate_web_dist(web_dir)
        shutil.copytree(web_dir, pack_dir / "web-dist")
        has_web = True
    elif (staged_web / "index.html").is_file():
        validate_web_dist(staged_web)
        shutil.copytree(staged_web, pack_dir / "web-dist")
        has_web = True
    elif web_tar is not None:
        extract_web_dist(web_tar, pack_dir)
        has_web = True
    if windows:
        extract_wsl_server(
            artifacts,
            pack_dir,
            server_override=wsl_server,
            archive_override=wsl_server_archive,
        )
    return has_web


def run_vpk(pack_dir, output_dir, target, version):
    windows = "windows" in target
    output_dir.mkdir(parents=True, exist_ok=True)
    command = [
        "vpk",
        "pack",
        "--packId",
        PACK_ID,
        "--packVersion",
        version,
        "--packDir",
        str(pack_dir),
        "--mainExe",
        "ice-desktop.exe" if windows else "ice-desktop",
        "--packTitle",
        PACK_TITLE,
        "--packAuthors",
        PACK_AUTHORS,
        "--outputDir",
        str(output_dir),
    ]
    if windows:
        command.extend([
            "--runtime",
            "win-x64",
            "--noPortable",
            "--aumid",
            WINDOWS_AUMID,
            "--icon",
            str(ROOT / "assets/brand/public/favicon.ico"),
            "--splashImage",
            str(ROOT / "assets/brand/splash.png"),
            "--splashProgressColor",
            SPLASH_PROGRESS_COLOR,
        ])
    else:
        command.extend([
            "--runtime",
            "linux-x64",
            "--icon",
            str(ROOT / "assets/brand/public/icon-512x512.png"),
            "--categories",
            "Development;IDE",
        ])
    subprocess.run(command, cwd=ROOT, check=True)
    # Remove vpk internal manifests and legacy Squirrel RELEASES indexes so only
    # the minimal files needed for install and Velopack self-update are published.
    for path in list(output_dir.iterdir()):
        if not path.is_file():
            continue
        if (
            path.name == "RELEASES"
            or path.name.startswith("RELEASES-")
            or (path.name.startswith("assets.") and path.name.endswith(".json"))
        ):
            path.unlink()


def wrap_windows_setup(setup_path, bootstrapper_path, version):
    """Wrap Velopack's one-click Setup.exe in the Ice Code directory-picker bootstrapper."""
    if not bootstrapper_path.is_file():
        raise FileNotFoundError(f"Missing Windows setup bootstrapper: {bootstrapper_path}")
    version_bytes = version.encode("utf8")
    if len(version_bytes) > 256:
        raise ValueError(f"Version string exceeds setup metadata limit: {version}")

    stub = bootstrapper_path.read_bytes()
    payload = setup_path.read_bytes()
    if not payload:
        raise ValueError(f"Velopack Setup.exe is empty: {setup_path}")
    digest = hashlib.sha256(payload).digest()
    trailer = SETUP_TRAILER.pack(
        SETUP_MAGIC,
        SETUP_FORMAT_VERSION,
        len(stub),
        len(payload),
        len(version_bytes),
        0,
        digest,
    )

    tmp_path = setup_path.with_suffix(".exe.tmp")
    with tmp_path.open("wb") as out:
        out.write(stub)
        out.write(payload)
        out.write(version_bytes)
        out.write(trailer)
    os.replace(tmp_path, setup_path)


def verify_feed(feed_path, expected_nupkg, version):
    feed = json.loads(feed_path.read_text(encoding="utf8"))
    assets = feed.get("Assets", [])
    matched = [
        item for item in assets
        if item.get("FileName") == expected_nupkg and item.get("Version") == version
    ]
    if not matched:
        raise ValueError(f"{feed_path.name} does not list {expected_nupkg} at version {version}")


def extract_nupkg_app_dir(nupkg_path, work_dir):
    with zipfile.ZipFile(nupkg_path) as archive:
        exe_members = [
            name for name in archive.namelist()
            if name.endswith("/ice-desktop.exe") or name == "ice-desktop.exe"
        ]
        if len(exe_members) != 1:
            raise ValueError(f"Expected one ice-desktop.exe in {nupkg_path.name}, found {exe_members}")
        prefix = exe_members[0].rsplit("ice-desktop.exe", 1)[0]
        for info in archive.infolist():
            if info.is_dir() or not info.filename.startswith(prefix):
                continue
            rel = Path(info.filename[len(prefix):])
            if rel.is_absolute() or ".." in rel.parts:
                raise ValueError(f"Unsafe nupkg member path: {info.filename}")
            dest = work_dir / rel
            dest.parent.mkdir(parents=True, exist_ok=True)
            with archive.open(info) as source, dest.open("wb") as out:
                shutil.copyfileobj(source, out)
    return work_dir


def smoke_windows(output_dir, version, expect_web):
    nupkg = f"{PACK_ID}-{version}-full.nupkg"
    expected = {f"{PACK_ID}-win-Setup.exe", nupkg, "releases.win.json"}
    for name in sorted(expected):
        path = output_dir / name
        if not path.is_file() or path.stat().st_size == 0:
            raise ValueError(f"Missing or empty Velopack Windows artifact: {name}")
    actual = {p.name for p in output_dir.iterdir() if p.is_file()}
    unexpected = sorted(actual - expected)
    if unexpected:
        raise ValueError(f"Unexpected extra Windows Velopack artifacts: {unexpected}")
    verify_feed(output_dir / "releases.win.json", nupkg, version)

    setup_exe = output_dir / f"{PACK_ID}-win-Setup.exe"
    verified = subprocess.check_output(
        [setup_exe, "--verify-payload"],
        text=True,
    ).strip()
    if not verified.startswith(f"ice-setup {version} "):
        raise ValueError(f"Unexpected Windows setup payload verification output: {verified!r}")

    with tempfile.TemporaryDirectory() as tmp:
        app_dir = extract_nupkg_app_dir(output_dir / nupkg, Path(tmp))
        exe = app_dir / "ice-desktop.exe"
        cli = app_dir / "ice.exe"
        library = app_dir / "ice_grammars.dll"
        wsl_server = app_dir / "wsl/ice-server"
        for required in (exe, cli, library, wsl_server):
            if not required.is_file():
                raise ValueError(f"Windows package is missing {required.relative_to(app_dir)}")
        if expect_web and not (app_dir / "web-dist/index.html").is_file():
            raise ValueError("Windows package is missing web-dist/index.html")
        if subprocess.check_output([exe, "--version"], cwd=app_dir, text=True).strip() != f"ice-desktop {version}":
            raise ValueError("Incorrect packaged Desktop version")
        if subprocess.check_output([cli, "--version"], cwd=app_dir, text=True).strip() != f"ice {version}":
            raise ValueError("Incorrect packaged CLI version")
        subprocess.run([exe, "--check-grammars"], cwd=app_dir, check=True)
        library.unlink()
        missing = subprocess.run([exe, "--check-grammars"], cwd=app_dir, capture_output=True)
        if missing.returncode == 0 or b"grammar" not in missing.stderr:
            raise ValueError("Desktop did not detect the missing external grammar library")
    print(f"Verified Windows Velopack installer and nupkg payload for {version}.")


def smoke_linux(output_dir, version, expect_web):
    nupkg = f"{PACK_ID}-{version}-linux-full.nupkg"
    appimage = output_dir / f"{PACK_ID}.AppImage"
    expected = {f"{PACK_ID}.AppImage", nupkg, "releases.linux.json"}
    for name in sorted(expected):
        path = output_dir / name
        if not path.is_file() or path.stat().st_size == 0:
            raise ValueError(f"Missing or empty Velopack Linux artifact: {name}")
    actual = {p.name for p in output_dir.iterdir() if p.is_file()}
    unexpected = sorted(actual - expected)
    if unexpected:
        raise ValueError(f"Unexpected extra Linux Velopack artifacts: {unexpected}")
    verify_feed(output_dir / "releases.linux.json", nupkg, version)
    appimage.chmod(0o755)

    env = {**os.environ, "APPIMAGE_EXTRACT_AND_RUN": "1"}
    if subprocess.check_output([appimage.resolve(), "--version"], env=env, text=True).strip() != f"ice-desktop {version}":
        raise ValueError("Incorrect AppImage Desktop version")
    subprocess.run([appimage.resolve(), "--check-grammars"], env=env, check=True)

    with tempfile.TemporaryDirectory() as tmp:
        work = Path(tmp)
        subprocess.run([appimage.resolve(), "--appimage-extract"], cwd=work, check=True, stdout=subprocess.DEVNULL)
        bin_dir = work / "squashfs-root/usr/bin"
        exe = bin_dir / "ice-desktop"
        cli = bin_dir / "ice"
        library = bin_dir / "libice_grammars.so"
        if not cli.is_file():
            raise ValueError("AppImage is missing usr/bin/ice")
        if expect_web and not (bin_dir / "web-dist/index.html").is_file():
            raise ValueError("AppImage is missing usr/bin/web-dist/index.html")
        if subprocess.check_output([cli, "--version"], cwd=work, text=True).strip() != f"ice {version}":
            raise ValueError("Incorrect AppImage CLI version")
        library.unlink()
        missing = subprocess.run([exe, "--check-grammars"], cwd=work, capture_output=True)
        if missing.returncode == 0 or b"grammar" not in missing.stderr:
            raise ValueError("Desktop did not detect the missing external grammar library")
    print(f"Verified Linux Velopack AppImage payload for {version}.")


def package(
    artifacts,
    output_dir,
    target,
    version,
    desktop_dir=None,
    web_tar=None,
    web_dir=None,
    wsl_server=None,
    wsl_server_archive=None,
):
    resolved_desktop = desktop_dir or (artifacts / f"desktop-{target}")
    with tempfile.TemporaryDirectory() as tmp:
        pack_dir = Path(tmp) / "pack"
        pack_dir.mkdir()
        has_web = stage_pack_dir(
            artifacts,
            target,
            pack_dir,
            desktop_dir=resolved_desktop,
            web_tar=web_tar,
            web_dir=web_dir,
            wsl_server=wsl_server,
            wsl_server_archive=wsl_server_archive,
        )
        run_vpk(pack_dir, output_dir, target, version)
    if "windows" in target:
        bootstrapper = resolved_desktop / "ice-setup.exe"
        wrap_windows_setup(output_dir / f"{PACK_ID}-win-Setup.exe", bootstrapper, version)
        smoke_windows(output_dir, version, expect_web=has_web)
    else:
        smoke_linux(output_dir, version, expect_web=has_web)


def parse_args(argv):
    parser = argparse.ArgumentParser(description="Package Ice Code Desktop with Velopack.")
    parser.add_argument("artifacts", type=Path, help="Directory holding cargo-dist archives.")
    parser.add_argument("output_dir", type=Path, help="Destination directory for Velopack outputs.")
    parser.add_argument("target", help="Rust target triple.")
    parser.add_argument("version", help="Release version string.")
    parser.add_argument("web_tar", nargs="?", type=Path, default=None, help="Optional web.tar.gz bundle.")
    parser.add_argument("--desktop-dir", type=Path, default=None, help="Directory with built Desktop binaries.")
    parser.add_argument("--web-dir", type=Path, default=None, help="Unpacked web-dist directory.")
    parser.add_argument(
        "--wsl-server",
        type=Path,
        default=None,
        help="Path to lean Linux ice-server binary (or .gz) for bundling wsl/ice-server on Windows.",
    )
    parser.add_argument(
        "--wsl-server-archive",
        type=Path,
        default=None,
        help="Path to Linux ice-code-server .tar.xz archive for bundling wsl/ice-server on Windows.",
    )
    return parser.parse_args(argv)


if __name__ == "__main__":
    args = parse_args(sys.argv[1:])
    package(
        args.artifacts,
        args.output_dir,
        args.target,
        args.version,
        desktop_dir=args.desktop_dir,
        web_tar=args.web_tar,
        web_dir=args.web_dir,
        wsl_server=args.wsl_server,
        wsl_server_archive=args.wsl_server_archive,
    )
