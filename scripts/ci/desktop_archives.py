"""Package the exact executable and external grammar library built by dist."""
from pathlib import Path
import sys
import tarfile
import zipfile


def package(output, target):
    built = Path("target/desktop-dist")
    windows = "windows" in target
    files = [built / name for name in (("ice-desktop.exe", "ice_grammars.dll") if windows else
                                      ("ice-desktop", "libice_grammars.so"))]
    with tarfile.open(output / f"ice-desktop-update-{target}.tar.gz", "w:gz") as archive:
        for file in files:
            archive.add(file, arcname=file.name)
    files.append(Path("LICENSE.t3code"))
    if windows:
        with zipfile.ZipFile(output / f"ice-desktop-{target}.zip", "w", zipfile.ZIP_DEFLATED) as archive:
            for file in files:
                archive.write(file, arcname=file.name)
    else:
        with tarfile.open(output / f"ice-desktop-{target}.tar.gz", "w:gz") as archive:
            for file in files:
                archive.add(file, arcname=file.name)


if __name__ == "__main__":
    package(Path(sys.argv[1]), sys.argv[2])
