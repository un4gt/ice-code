"""Build the Desktop executable, external grammar library, lean CLI, and optional web-dist payload."""
import argparse
import os
from pathlib import Path
import shutil
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[2]
FORBIDDEN_WEB_SEGMENTS = frozenset(
    {
        "node_modules",
        "@anthropic-ai",
        "claude",
        "claude-agent-sdk",
        "node.exe",
        "claude.exe",
        "sidecar.mjs",
    }
)


def resolve_web_dist(explicit=None):
    raw = str(explicit).strip() if explicit is not None else os.environ.get("ICE_WEB_DIST", "").strip()
    if raw:
        source = Path(raw)
        if not (source / "index.html").is_file():
            raise FileNotFoundError(f"Missing index.html in ICE_WEB_DIST: {source}")
        return source
    fallback = ROOT / "apps/web/dist"
    if (fallback / "index.html").is_file():
        return fallback
    if os.environ.get("CI", "").strip().lower() == "true":
        raise FileNotFoundError(
            "Missing built Web frontend for Desktop package; set ICE_WEB_DIST or build apps/web/dist."
        )
    return None


def copy_web_dist(source: Path, dest: Path):
    if not (source / "index.html").is_file():
        raise FileNotFoundError(f"Missing index.html in Web frontend directory: {source}")
    for path in source.rglob("*"):
        if not path.is_file():
            continue
        relative = path.relative_to(source)
        if any(part.lower() in FORBIDDEN_WEB_SEGMENTS for part in relative.parts):
            raise ValueError(f"Unexpected runtime dependency in the Web build: {relative.as_posix()}")
    if dest.exists():
        shutil.rmtree(dest)
    shutil.copytree(source, dest)


def find_rust_lld(target):
    if "windows" not in target:
        return None
    try:
        sysroot = subprocess.check_output(
            ["rustc", "--print", "sysroot"], text=True
        ).strip()
    except (OSError, subprocess.CalledProcessError):
        return None
    candidate = Path(sysroot) / "lib" / "rustlib" / target / "bin" / "rust-lld.exe"
    return candidate if candidate.is_file() else None


def build(target, out_dir, web_dist=None, include_web=True):
    windows = "windows" in target
    resolved_web = resolve_web_dist(web_dist) if include_web else None
    env = os.environ.copy()
    # Desktop and its bundled CLI/WSL server discover external web-dist/ at runtime instead
    # of embedding duplicate web assets inside every executable.
    env.pop("ICE_WEB_DIST", None)
    if windows:
        for compiler in ("CC", "CXX"):
            if env.get(compiler) in {"cl", "cl.exe"}:
                env.pop(compiler)
        # Keep the executables and grammar DLL free of an external MSVC redistributable dependency.
        env["CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS"] = "-Ctarget-feature=+crt-static"
        if not env.get("CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER"):
            rust_lld = find_rust_lld(target)
            if rust_lld is not None:
                env["CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER"] = str(rust_lld)
    cargo_command = [
        "cargo",
        "build",
        "--locked",
        "--profile",
        "desktop-release",
        "--target",
        target,
        "--target-dir",
        ROOT / "target",
        "-p",
        "ice-desktop",
        "-p",
        "ice-code-cli",
    ]
    if windows:
        cargo_command.extend(["-p", "ice-setup"])
    else:
        # Build a lean Linux ice-server (without duplicate embedded web-dist) for Windows WSL bundling.
        cargo_command.extend(["-p", "ice-code-server"])
    subprocess.run(
        cargo_command,
        cwd=ROOT,
        env=env,
        check=True,
    )
    built = ROOT / "target" / target / "desktop-release"
    out_dir.mkdir(parents=True, exist_ok=True)
    for name in (
        ("ice-desktop.exe", "ice_grammars.dll", "ice.exe", "ice-setup.exe")
        if windows
        else ("ice-desktop", "libice_grammars.so", "ice", "ice-server")
    ):
        shutil.copy2(built / name, out_dir / name)
    web_target = out_dir / "web-dist"
    if include_web:
        if resolved_web is not None:
            copy_web_dist(resolved_web, web_target)
        else:
            if web_target.exists():
                shutil.rmtree(web_target)
            print(
                "warning: ICE_WEB_DIST / apps/web/dist not found; skipping web-dist/ copy",
                file=sys.stderr,
            )
    elif web_target.exists():
        shutil.rmtree(web_target)


def parse_args(argv):
    parser = argparse.ArgumentParser(description="Build Ice Code Desktop binaries.")
    parser.add_argument("target", nargs="?", default=os.environ.get("CARGO_DIST_TARGET"))
    parser.add_argument("out_dir", nargs="?", type=Path, default=ROOT / "target/desktop-dist")
    parser.add_argument("web_dist", nargs="?", type=Path, default=None)
    parser.add_argument(
        "--no-web",
        action="store_true",
        help="Skip copying web-dist/ into out_dir when the caller stages web-dist separately.",
    )
    args = parser.parse_args(argv)
    if not args.target:
        parser.error("target is required (or set CARGO_DIST_TARGET)")
    return args


if __name__ == "__main__":
    args = parse_args(sys.argv[1:])
    build(args.target, args.out_dir, args.web_dist, include_web=not args.no_web)
