"""Build the Desktop installer payload with its own Cargo release profile."""
import os
from pathlib import Path
import shutil
import subprocess

ROOT = Path(__file__).resolve().parents[2]
target = os.environ["CARGO_DIST_TARGET"]
windows = "windows" in target
env = os.environ.copy()
# Web assets are a CLI/Server payload; Desktop renders its own UI.
env.pop("ICE_WEB_DIST", None)
if windows:
    for compiler in ("CC", "CXX"):
        if env.get(compiler) in {"cl", "cl.exe"}:
            env.pop(compiler)
    # The installer copies the native grammar library and executable. Neither
    # should depend on an MSVC redistributable being present on a clean system.
    env["CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS"] = "-Ctarget-feature=+crt-static"
subprocess.run(["cargo", "build", "--locked", "--profile", "desktop-release", "--target",
                target, "--target-dir", ROOT / "target", "-p", "ice-desktop"], cwd=ROOT, env=env, check=True)
built = ROOT / "target" / target / "desktop-release"
out = ROOT / "target/desktop-dist"
out.mkdir(parents=True, exist_ok=True)
for name in (("ice-desktop.exe", "ice_grammars.dll") if windows else ("ice-desktop", "libice_grammars.so")):
    shutil.copy2(built / name, out / name)
