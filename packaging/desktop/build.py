"""Build the Desktop executable, external grammar library, and bundled web-dist payload."""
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


def build(target, out_dir, web_dist=None):
    windows = "windows" in target
    resolved_web = resolve_web_dist(web_dist)
    env = os.environ.copy()
    # Desktop discovers external web-dist/ at runtime instead of embedding web assets in the binary.
    env.pop("ICE_WEB_DIST", None)
    if windows:
        for compiler in ("CC", "CXX"):
            if env.get(compiler) in {"cl", "cl.exe"}:
                env.pop(compiler)
        # Keep the executable and grammar DLL free of an external MSVC redistributable dependency.
        env["CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS"] = "-Ctarget-feature=+crt-static"
    subprocess.run(
        [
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
        ],
        cwd=ROOT,
        env=env,
        check=True,
    )
    built = ROOT / "target" / target / "desktop-release"
    out_dir.mkdir(parents=True, exist_ok=True)
    for name in (
        ("ice-desktop.exe", "ice_grammars.dll")
        if windows
        else ("ice-desktop", "libice_grammars.so")
    ):
        shutil.copy2(built / name, out_dir / name)
    web_target = out_dir / "web-dist"
    if resolved_web is not None:
        copy_web_dist(resolved_web, web_target)
    else:
        if web_target.exists():
            shutil.rmtree(web_target)
        print(
            "warning: ICE_WEB_DIST / apps/web/dist not found; skipping web-dist/ copy",
            file=sys.stderr,
        )


if __name__ == "__main__":
    target = sys.argv[1] if len(sys.argv) > 1 else os.environ["CARGO_DIST_TARGET"]
    out = Path(sys.argv[2]) if len(sys.argv) > 2 else ROOT / "target/desktop-dist"
    web = Path(sys.argv[3]) if len(sys.argv) > 3 else None
    build(target, out, web)
