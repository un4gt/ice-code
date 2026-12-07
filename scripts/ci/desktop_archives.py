"""Package the exact Desktop executable, external grammar library, and web-dist assets."""
from pathlib import Path
import shutil
import sys
import tarfile
import tempfile
import zipfile


def extract_cli(output, target, work):
    windows = "windows" in target
    binary = "ice.exe" if windows else "ice"
    dest = work / binary
    if windows:
        cli_archive = output / f"ice-code-cli-{target}.zip"
        if not cli_archive.is_file():
            return None
        with zipfile.ZipFile(cli_archive) as archive:
            member, = (name for name in archive.namelist() if Path(name).name == binary)
            with archive.open(member) as source, dest.open("wb") as target_file:
                shutil.copyfileobj(source, target_file)
    else:
        cli_archive = output / f"ice-code-cli-{target}.tar.xz"
        if not cli_archive.is_file():
            return None
        with tarfile.open(cli_archive) as archive:
            member, = (m for m in archive if m.isfile() and Path(m.name).name == binary)
            with archive.extractfile(member) as source, dest.open("wb") as target_file:
                shutil.copyfileobj(source, target_file)
        dest.chmod(0o755)
    return dest


def collect_web_dist(built: Path):
    web_dir = built / "web-dist"
    if not (web_dir / "index.html").is_file():
        raise FileNotFoundError(f"Missing built web-dist/index.html in {built}")
    entries = []
    for path in sorted(p for p in web_dir.rglob("*") if p.is_file()):
        arcname = f"web-dist/{path.relative_to(web_dir).as_posix()}"
        entries.append((path, arcname))
    return entries


def package(output, target, built=Path("target/desktop-dist")):
    windows = "windows" in target
    files = [built / name for name in (("ice-desktop.exe", "ice_grammars.dll") if windows else
                                      ("ice-desktop", "libice_grammars.so"))]
    web_entries = collect_web_dist(built)
    with tarfile.open(output / f"ice-desktop-update-{target}.tar.gz", "w:gz") as archive:
        for file in files:
            archive.add(file, arcname=file.name)
        for path, arcname in web_entries:
            archive.add(path, arcname=arcname)
    with tempfile.TemporaryDirectory() as tmp:
        portable_files = [*files, Path("LICENSE.t3code")]
        cli = extract_cli(output, target, Path(tmp))
        if cli is not None:
            portable_files.append(cli)
        if windows:
            with zipfile.ZipFile(output / f"ice-desktop-{target}.zip", "w", zipfile.ZIP_DEFLATED) as archive:
                for file in portable_files:
                    archive.write(file, arcname=file.name)
                for path, arcname in web_entries:
                    archive.write(path, arcname=arcname)
        else:
            with tarfile.open(output / f"ice-desktop-{target}.tar.gz", "w:gz") as archive:
                for file in portable_files:
                    archive.add(file, arcname=file.name)
                for path, arcname in web_entries:
                    archive.add(path, arcname=arcname)


if __name__ == "__main__":
    built = Path(sys.argv[3]) if len(sys.argv) > 3 else Path("target/desktop-dist")
    package(Path(sys.argv[1]), sys.argv[2], built)
