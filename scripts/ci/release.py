"""Derive nightly release metadata and stamp manifests in a disposable GitHub Actions checkout."""
import argparse
from datetime import datetime, timezone
import json
import os
from pathlib import Path
import re
import subprocess
import tomllib

BASE = Path(__file__).resolve().parents[2]
BASE_VERSION = r"(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)"
NIGHTLY_VERSION = BASE_VERSION + r"-nightly\.[0-9]{8}\.[1-9][0-9]*\.[1-9][0-9]*"


def nightly_version():
    manifest = tomllib.loads((BASE / "Cargo.toml").read_text(encoding="utf8"))
    base = manifest["workspace"]["package"]["version"]
    if not re.fullmatch(BASE_VERSION, base):
        raise ValueError(f"Invalid workspace base version: {base}")
    date = datetime.now(timezone.utc).strftime("%Y%m%d")
    version = f"{base}-nightly.{date}.{os.environ['GITHUB_RUN_NUMBER']}.{os.environ['GITHUB_RUN_ATTEMPT']}"
    if not re.fullmatch(NIGHTLY_VERSION, version):
        raise ValueError(f"Invalid nightly release version: {version}")
    return version


def nightly_tag(sha):
    if not re.fullmatch("[0-9a-f]{40}", sha):
        raise ValueError("Invalid commit SHA")
    return f"nightly-{sha[:12]}"


def is_published(repo, tag):
    result = subprocess.run(
        ["gh", "api", f"repos/{repo}/releases/tags/{tag}"],
        capture_output=True,
        text=True,
    )
    if result.returncode == 0:
        data = json.loads(result.stdout)
        return not data.get("draft", False)
    try:
        payload = json.loads(result.stdout) if result.stdout.strip() else {}
    except json.JSONDecodeError:
        payload = {}
    if str(payload.get("status")) == "404" or "HTTP 404" in result.stderr:
        return False
    detail = result.stderr.strip() or result.stdout.strip()
    raise RuntimeError(f"Failed to query GitHub release {tag}: {detail}")


def resolve_release():
    repo = os.environ["GITHUB_REPOSITORY"]
    sha = os.environ["GITHUB_SHA"]
    tag = nightly_tag(sha)
    version = nightly_version()
    force = os.environ.get("FORCE_RELEASE", "").strip().lower() == "true"
    published = is_published(repo, tag)
    should_release = force or not published
    if published and not force:
        print(f"Nightly {tag} is already published; skipping build.")
    elif published and force:
        print(f"Nightly {tag} is already published; force=true, rebuilding as v{version}.")
    else:
        print(f"Preparing nightly {tag} (v{version}).")
    return version, tag, sha, should_release


def prepare(version, repository):
    if not re.fullmatch(NIGHTLY_VERSION, version) or not re.fullmatch(r"[\w.-]+/[\w.-]+", repository):
        raise ValueError("Invalid nightly release version or GitHub repository")
    root = BASE / "Cargo.toml"
    original = root.read_text(encoding="utf8")
    workspace = tomllib.loads(original)["workspace"]
    source_version = workspace["package"]["version"]
    # Replace just the workspace version and local package versions in Cargo.lock.
    updated, count = re.subn(r'(\[workspace\.package\]\s+version = ")[^"]+(")',
                             lambda m: m[1] + version + m[2], original)
    if count != 1:
        raise ValueError("Expected one workspace package version")
    root.write_text(updated, encoding="utf8")
    lock = BASE / "Cargo.lock"
    contents = lock.read_text(encoding="utf8")
    for member in workspace["members"]:
        manifest = BASE / member / "Cargo.toml"
        source = manifest.read_text(encoding="utf8")
        package = tomllib.loads(source)["package"]
        name = package["name"]
        url = f'repository = "https://github.com/{repository}"'
        if "repository" in package:
            source, replaced = re.subn(r"(?m)^repository = .*?$", url, source, count=1)
            if replaced != 1:
                raise ValueError(f"Unsupported repository declaration for {name}")
        else:
            source = source.replace("[package]\n", f"[package]\n{url}\n", 1)
        manifest.write_text(source, encoding="utf8")
        prefix = f'[[package]]\nname = "{name}"\nversion = "'
        old = f'{prefix}{source_version}"'
        if contents.count(old) != 1:
            raise ValueError(f"Missing unique lockfile entry for {name}")
        contents = contents.replace(old, f'{prefix}{version}"')
    lock.write_text(contents, encoding="utf8")
    desktop = BASE / "packaging/desktop/dist.toml"
    source = desktop.read_text(encoding="utf8")
    updated, count = re.subn(r'(?m)^version = "[^"]+"$', f'version = "{version}"', source)
    if count != 1:
        raise ValueError("Expected one Desktop distribution version")
    desktop.write_text(updated.replace(tomllib.loads(source)["package"]["repository"],
                                       f"https://github.com/{repository}"), encoding="utf8")


def set_download_tag(manifest_path, tag):
    # dist selects packages by SemVer. Its global installer build reuses the
    # hosting URLs from these native manifests, including the actual Git tag.
    manifest = json.loads(manifest_path.read_text(encoding="utf8"))
    for release in manifest["releases"]:
        github = release["hosting"]["github"]
        base, _ = github["artifact_download_path"].rsplit("/", 1)
        github["artifact_download_path"] = f"{base}/{tag}"
    manifest_path.write_text(json.dumps(manifest), encoding="utf8")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--prepare", metavar="VERSION")
    parser.add_argument("--set-download-tag", metavar="MANIFEST", type=Path)
    args = parser.parse_args()
    if args.prepare:
        prepare(args.prepare, os.environ["GITHUB_REPOSITORY"])
    elif args.set_download_tag:
        set_download_tag(args.set_download_tag, os.environ["TAG"])
    else:
        version, tag, sha, should_release = resolve_release()
        with open(os.environ["GITHUB_OUTPUT"], "a", encoding="utf8") as out:
            print(
                f"version={version}",
                f"tag={tag}",
                f"sha={sha}",
                f"should_release={'true' if should_release else 'false'}",
                sep="\n",
                file=out,
            )
