"""Generate the standalone Linux server installer and release-wide SHA256SUMS."""
import argparse
import hashlib
from pathlib import Path
import re

REPO_RE = re.compile(r"^[\w.-]+/[\w.-]+$")
TAG_RE = re.compile(r"^v[0-9A-Za-z._-]+$")
IDENT_RE = re.compile(r"^[0-9A-Za-z._-]+$")

SERVER_INSTALLER_TEMPLATE = """#!/usr/bin/env sh
set -eu

REPO="{repo}"
TAG="{tag}"
VERSION="{version}"
TARGET="{target}"
ARCHIVE="ice-server-${{TARGET}}.tar.gz"
INSTALL_DIR="${{ICE_SERVER_INSTALL_DIR:-$HOME/.local/bin}}"
DOWNLOAD_BASE="${{ICE_SERVER_DOWNLOAD_BASE:-https://github.com/${{REPO}}/releases/download/${{TAG}}}}"

fail() {{
    printf 'ice-server installer: %s\\n' "$1" >&2
    exit 1
}}

OS="$(uname -s)"
ARCH="$(uname -m)"
if [ "$OS" != "Linux" ]; then
    fail "unsupported OS: $OS (only Linux x86_64 is supported)"
fi
case "$ARCH" in
    x86_64|amd64) ;;
    *) fail "unsupported architecture: $ARCH (only x86_64 is supported)" ;;
esac

command -v tar >/dev/null 2>&1 || fail "missing required command: tar"

download() {{
    url="$1"
    dest="$2"
    if command -v curl >/dev/null 2>&1; then
        curl -fsSL --retry 3 "$url" -o "$dest"
    elif command -v wget >/dev/null 2>&1; then
        wget -qO "$dest" "$url"
    else
        fail "missing required downloader: install curl or wget"
    fi
}}

sha256_file() {{
    file="$1"
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$file" | awk '{{ print $1 }}'
    elif command -v shasum >/dev/null 2>&1; then
        shasum -a 256 "$file" | awk '{{ print $1 }}'
    else
        fail "missing required checksum tool: install sha256sum or shasum"
    fi
}}

TMP_DIR="$(mktemp -d)"
STAGE_BIN=""
cleanup() {{
    rm -rf "$TMP_DIR"
    if [ -n "$STAGE_BIN" ]; then
        rm -f "$STAGE_BIN"
    fi
}}
trap cleanup EXIT INT TERM

printf 'Downloading ice-server %s (%s)...\\n' "$VERSION" "$TARGET"
download "${{DOWNLOAD_BASE}}/${{ARCHIVE}}" "$TMP_DIR/$ARCHIVE"
download "${{DOWNLOAD_BASE}}/SHA256SUMS" "$TMP_DIR/SHA256SUMS"

EXPECTED_SHA="$(tr -d '\\r' < "$TMP_DIR/SHA256SUMS" | awk -v file="$ARCHIVE" '$2 == file {{ print $1; exit }}')"
if [ -z "$EXPECTED_SHA" ]; then
    fail "missing checksum entry for $ARCHIVE in SHA256SUMS"
fi
ACTUAL_SHA="$(sha256_file "$TMP_DIR/$ARCHIVE")"
if [ "$EXPECTED_SHA" != "$ACTUAL_SHA" ]; then
    fail "SHA-256 checksum mismatch for $ARCHIVE (expected $EXPECTED_SHA, got $ACTUAL_SHA)"
fi

mkdir -p "$TMP_DIR/extract" "$INSTALL_DIR"
tar -xzf "$TMP_DIR/$ARCHIVE" -C "$TMP_DIR/extract"
EXTRACTED_BIN="$TMP_DIR/extract/ice-server-${{TARGET}}/ice-server"
if [ ! -f "$EXTRACTED_BIN" ]; then
    fail "archive $ARCHIVE does not contain ice-server-${{TARGET}}/ice-server"
fi

STAGE_BIN="$INSTALL_DIR/.ice-server.tmp.$$"
cp "$EXTRACTED_BIN" "$STAGE_BIN"
chmod 755 "$STAGE_BIN"
mv -f "$STAGE_BIN" "$INSTALL_DIR/ice-server"
STAGE_BIN=""

printf 'Installed %s\\n' "$INSTALL_DIR/ice-server"
"$INSTALL_DIR/ice-server" --version

case ":$PATH:" in
    *":$INSTALL_DIR:"*) ;;
    *)
        printf '\\nAdd %s to your PATH to run ice-server directly:\\n' "$INSTALL_DIR"
        printf '  export PATH="%s:$PATH"\\n' "$INSTALL_DIR"
        ;;
esac
"""


def write_server_installer(output_path: Path, repo: str, tag: str, version: str, target: str):
    if not REPO_RE.fullmatch(repo):
        raise ValueError(f"Invalid GitHub repository: {repo}")
    if not TAG_RE.fullmatch(tag):
        raise ValueError(f"Invalid release tag: {tag}")
    if not IDENT_RE.fullmatch(version):
        raise ValueError(f"Invalid release version: {version}")
    if not IDENT_RE.fullmatch(target):
        raise ValueError(f"Invalid target triple: {target}")

    script = SERVER_INSTALLER_TEMPLATE.format(
        repo=repo,
        tag=tag,
        version=version,
        target=target,
    )
    output_path.parent.mkdir(parents=True, exist_ok=True)
    with output_path.open("w", encoding="utf8", newline="\n") as handle:
        handle.write(script)
    output_path.chmod(0o755)


def write_checksums(release_dir: Path):
    files = sorted(
        path.name
        for path in release_dir.iterdir()
        if path.is_file() and path.name != "SHA256SUMS"
    )
    if not files:
        raise ValueError(f"No release files found in {release_dir}")

    with (release_dir / "SHA256SUMS").open("w", encoding="utf8", newline="\n") as checksums:
        for name in files:
            asset_path = release_dir / name
            if asset_path.stat().st_size == 0:
                raise ValueError(f"Empty release artifact: {name}")
            with asset_path.open("rb") as asset:
                digest = hashlib.file_digest(asset, "sha256").hexdigest()
            print(f"{digest}  {name}", file=checksums)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    sub = parser.add_subparsers(dest="mode", required=True)

    installer_cmd = sub.add_parser("installer")
    installer_cmd.add_argument("output", type=Path)
    installer_cmd.add_argument("--repo", required=True)
    installer_cmd.add_argument("--tag", required=True)
    installer_cmd.add_argument("--version", required=True)
    installer_cmd.add_argument("--target", required=True)

    sum_cmd = sub.add_parser("checksums")
    sum_cmd.add_argument("release_dir", type=Path)

    args = parser.parse_args()
    if args.mode == "installer":
        write_server_installer(args.output, args.repo, args.tag, args.version, args.target)
    else:
        write_checksums(args.release_dir)
