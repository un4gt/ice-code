"""Build Ice Code release binaries under the desktop-packaging profile."""
import argparse
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile

ROOT = Path(__file__).resolve().parents[2]
PROFILE = "desktop-packaging"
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


def validate_web_dist(source: Path):
    if not (source / "index.html").is_file():
        raise FileNotFoundError(f"Missing index.html in Web frontend directory: {source}")
    for path in source.rglob("*"):
        if not path.is_file():
            continue
        relative = path.relative_to(source)
        if any(part.lower() in FORBIDDEN_WEB_SEGMENTS for part in relative.parts):
            raise ValueError(f"Unexpected runtime dependency in the Web build: {relative.as_posix()}")


def resolve_web_dist(explicit=None, required=False):
    raw = str(explicit).strip() if explicit is not None else os.environ.get("ICE_WEB_DIST", "").strip()
    if raw:
        source = Path(raw)
        validate_web_dist(source)
        return source
    fallback = ROOT / "apps/web/dist"
    if (fallback / "index.html").is_file():
        validate_web_dist(fallback)
        return fallback
    if required or os.environ.get("CI", "").strip().lower() == "true":
        raise FileNotFoundError(
            "Missing built Web frontend; pass --web-dist, set ICE_WEB_DIST, or build apps/web/dist."
        )
    return None


def copy_web_dist(source: Path, dest: Path):
    validate_web_dist(source)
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


def configure_build_env(target, web_dist=None):
    windows = "windows" in target
    env = os.environ.copy()
    if web_dist is None:
        # Desktop and its bundled CLI/WSL server discover external web-dist/ at runtime instead
        # of embedding duplicate web assets inside every executable.
        env.pop("ICE_WEB_DIST", None)
    else:
        env["ICE_WEB_DIST"] = str(web_dist.resolve())
    if windows:
        for compiler in ("CC", "CXX"):
            if env.get(compiler) in {"cl", "cl.exe"}:
                env.pop(compiler)
        # Keep the executables and grammar DLL free of an external MSVC redistributable dependency.
        # Cargo uses the first matching source. Preserve existing flags in that source.
        target_flags = "CARGO_TARGET_" + target.upper().replace("-", "_") + "_RUSTFLAGS"
        key = next((k for k in ("CARGO_ENCODED_RUSTFLAGS", "RUSTFLAGS") if k in env), target_flags)
        separator = "\x1f" if key == "CARGO_ENCODED_RUSTFLAGS" else " "
        flags = env.get(key, "")
        static_crt = "-Ctarget-feature=+crt-static"
        if static_crt not in flags.split(separator):
            env[key] = separator.join(filter(None, (flags, static_crt)))
        if not env.get("CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER"):
            rust_lld = find_rust_lld(target)
            if rust_lld is not None:
                env["CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER"] = str(rust_lld)
        linker = env.get("CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER")
        if linker:
            print(f"Using Windows linker: {linker}", flush=True)
    return env


def build_standalone_server(target, web_dist: Path, output_archive: Path):
    if "windows" in target:
        raise ValueError("Standalone server packaging is only supported for Linux targets")
    validate_web_dist(web_dist)
    env = configure_build_env(target, web_dist=web_dist)
    # Reuse the same desktop-packaging profile and target dir so only ice-code-server rebuilds
    # with embedded web assets while all shared dependencies stay warm.
    subprocess.run(
        [
            "cargo",
            "build",
            "--locked",
            "--profile",
            PROFILE,
            "--target",
            target,
            "--target-dir",
            ROOT / "target",
            "-p",
            "ice-code-server",
            "--bin",
            "ice-server",
        ],
        cwd=ROOT,
        env=env,
        check=True,
    )
    server_bin = ROOT / "target" / target / PROFILE / "ice-server"
    if not server_bin.is_file():
        raise FileNotFoundError(f"Missing built standalone server binary: {server_bin}")
    output_archive.parent.mkdir(parents=True, exist_ok=True)
    prefix = f"ice-server-{target}"
    with tarfile.open(output_archive, "w:gz") as archive:
        for src, name, mode in (
            (server_bin, "ice-server", 0o755),
            (ROOT / "LICENSE.t3code", "LICENSE.t3code", 0o644),
        ):
            info = archive.gettarinfo(src, arcname=f"{prefix}/{name}")
            info.mode = mode
            info.uid = 0
            info.gid = 0
            info.uname = ""
            info.gname = ""
            with src.open("rb") as handle:
                archive.addfile(info, handle)
    print(f"Packaged standalone server archive: {output_archive}", flush=True)


def build(target, out_dir, web_dist=None, include_web=True, standalone_server=None):
    windows = "windows" in target
    resolved_web = (
        resolve_web_dist(web_dist, required=standalone_server is not None)
        if (include_web or standalone_server is not None)
        else None
    )
    env = configure_build_env(target, web_dist=None)
    cargo_command = [
        "cargo",
        "build",
        "--locked",
        "--profile",
        PROFILE,
        "--target",
        target,
        "--target-dir",
        ROOT / "target",
        "-p",
        "ice-desktop",
        "-p",
        "ice-grammars",
        "-p",
        "ice-code-cli",
    ]
    if windows:
        cargo_command.extend(["-p", "ice-setup"])
    else:
        # Build a lean Linux ice-server (without embedded web-dist) for Windows WSL bundling.
        cargo_command.extend(["-p", "ice-code-server"])
    subprocess.run(
        cargo_command,
        cwd=ROOT,
        env=env,
        check=True,
    )
    built = ROOT / "target" / target / PROFILE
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
    if standalone_server is not None:
        build_standalone_server(target, resolved_web, standalone_server)


def parse_args(argv):
    parser = argparse.ArgumentParser(description="Build Ice Code release binaries.")
    parser.add_argument("target", nargs="?", default=os.environ.get("CARGO_BUILD_TARGET"))
    parser.add_argument("out_dir", nargs="?", type=Path, default=ROOT / "target/desktop-dist")
    parser.add_argument("web_dist", nargs="?", type=Path, default=None)
    parser.add_argument(
        "--web-dist",
        dest="web_dist_opt",
        type=Path,
        default=None,
        help="Path to the built Web frontend directory.",
    )
    parser.add_argument(
        "--no-web",
        action="store_true",
        help="Skip copying web-dist/ into out_dir when the caller stages web-dist separately.",
    )
    parser.add_argument(
        "--standalone-server",
        type=Path,
        default=None,
        help="Also build and package a standalone Linux ice-server .tar.gz with embedded Web assets.",
    )
    args = parser.parse_args(argv)
    if not args.target:
        parser.error("target is required (or set CARGO_BUILD_TARGET)")
    return args


if __name__ == "__main__":
    args = parse_args(sys.argv[1:])
    web_dist = args.web_dist_opt if args.web_dist_opt is not None else args.web_dist
    build(
        args.target,
        args.out_dir,
        web_dist,
        include_web=not args.no_web,
        standalone_server=args.standalone_server,
    )
